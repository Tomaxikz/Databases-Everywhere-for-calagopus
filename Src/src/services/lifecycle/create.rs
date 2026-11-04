use super::{mutation_outcome_is_ambiguous, validate_image};
use crate::{
    dbev::DbevClient,
    domain::{DatabaseProtocol, DeploymentMode, ResourceLimits},
    persistence::{DatabaseRecord, remote_instance, remote_status},
    services::scheduler::select_node,
};
use rand::distr::SampleString;
use regex::Regex;
use serde::Deserialize;
use shared::{State, models::server::Server, response::DisplayError};
use std::sync::LazyLock;
use utoipa::ToSchema;

static DATABASE_IDENTIFIER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9_-]{0,62}$").unwrap());

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CreateDatabaseInput {
    pub protocol: DatabaseProtocol,
    pub deployment_mode: Option<DeploymentMode>,
    pub display_name: String,
    pub database_name: Option<String>,
    pub username: Option<String>,
    pub image: Option<String>,
    pub limits: Option<ResourceLimits>,
}

pub async fn create_database(
    state: &State,
    server: &Server,
    input: CreateDatabaseInput,
) -> Result<DatabaseRecord, anyhow::Error> {
    ensure_extension_enabled(state).await?;
    validate_create_input(&input)?;

    let deployment_mode = input.deployment_mode.unwrap_or_default();
    let scheduled = select_node(
        state,
        server,
        input.protocol,
        deployment_mode,
        input.image.as_deref(),
        input.limits,
    )
    .await?;
    let uuid = uuid::Uuid::new_v4();
    let compact_uuid = uuid.simple().to_string();
    let database_name = input
        .database_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("c7s_{}", &compact_uuid[..20]));
    let username = input
        .username
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("u_{}", &compact_uuid[..20]));
    validate_identifier("database name", &database_name)?;
    validate_identifier("username", &username)?;
    let password = rand::distr::Alphanumeric.sample_string(&mut rand::rng(), 40);
    let instance_id = uuid.to_string();
    let public_port = i32::from(scheduled.node.gateway_port(input.protocol));
    let tls = scheduled.node.protocol_tls(input.protocol);

    let record = DatabaseRecord::create(
        state,
        uuid,
        server.uuid,
        scheduled.node.uuid,
        input.protocol,
        deployment_mode,
        input.display_name.trim(),
        &database_name,
        &username,
        &password,
        &scheduled.node.public_host,
        public_port,
        tls,
        "creating",
        input.image.as_deref(),
        scheduled.limits,
        serde_json::json!({
            "api_version": scheduled.system.get("api_version"),
            "daemon_version": scheduled.system.get("version"),
            "node_uuid": scheduled.node.daemon_uuid.clone(),
            "panel_creation_pending": true,
        }),
    )
    .await?;

    let prepared = async {
        if deployment_mode == DeploymentMode::Shared {
            let pool = crate::services::pools::ensure_pool_ready(
                state,
                server,
                input.protocol,
                &scheduled.node,
                input.image.as_deref(),
            )
            .await?;
            crate::services::pools::ensure_pool_capacity(
                state,
                &pool,
                Some((&instance_id, scheduled.limits.disk_mib)),
            )
            .await?;
            let runtime_id = pool.mapping.require_runtime()?.to_owned();
            record
                .update_remote_state(state, &serde_json::json!({"pool_id": runtime_id}))
                .await?;
            Ok::<_, anyhow::Error>((
                pool.client,
                format!("/api/pools/{}/instances", urlencoding::encode(&runtime_id)),
                serde_json::json!({
                    "instance_id": instance_id,
                    "database": database_name,
                    "username": username,
                    "password": password,
                    "public_host": scheduled.node.public_host.clone(),
                    "public_port": public_port,
                    "disk_mib": scheduled.limits.disk_mib,
                }),
                Some(runtime_id),
            ))
        } else {
            let client = DbevClient::for_mutation(state, &scheduled.node).await?;
            let mut payload = serde_json::json!({
                "instance_id": instance_id,
                "protocol": input.protocol,
                "deployment_mode": deployment_mode,
                "database": database_name,
                "username": username,
                "password": password,
                "public_host": scheduled.node.public_host.clone(),
                "public_port": public_port,
                "project_id": server.uuid.to_string(),
                "limits": scheduled.limits,
            });
            if let Some(image) = input.image.as_deref() {
                payload["image"] = serde_json::Value::String(image.to_owned());
            }
            Ok((client, "/api/instances".to_owned(), payload, None))
        }
    }
    .await;
    let (client, creation_path, payload, pool_runtime_id) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            if let Err(store_error) = record
                .release_quota_with_error(state, &error.to_string())
                .await
            {
                tracing::error!(database = %record.uuid, error = ?store_error, "failed to release a creation reservation after DBEV contract validation failed");
            }
            return Err(error);
        }
    };
    let accepted = client
        .post_accepted_with_location::<serde_json::Value, _>(&creation_path, &payload)
        .await;
    let accepted = match accepted {
        Ok(accepted) => accepted,
        Err(error) => {
            let ambiguous = mutation_outcome_is_ambiguous(&error);
            let store = if ambiguous {
                record.store_error(state, &error.to_string()).await
            } else {
                record
                    .release_quota_with_error(state, &error.to_string())
                    .await
            };
            if let Err(store_error) = store {
                tracing::error!(database = %record.uuid, error = ?store_error, "failed to persist rejected DatabasesEverywhere creation state");
            }
            return Err(error);
        }
    };

    let accepted_value = accepted.value;
    let status_location = if deployment_mode == DeploymentMode::Shared {
        shared_child_status_location(&accepted_value, &instance_id)
    } else {
        creation_status_location(accepted.location.as_deref(), &accepted_value, &instance_id)
    };
    let response_compatible = if deployment_mode == DeploymentMode::Shared {
        shared_child_response_is_compatible(&accepted_value, &instance_id)
    } else {
        creation_response_is_compatible(&accepted_value, &instance_id)
    };
    if !response_compatible || status_location.is_err() {
        // The POST may have succeeded. Keep identity and quota until an operator
        // reconciles that exact instance; malformed acceptance is not permission to delete it.
        record
            .store_error(
                state,
                "DBEV creation acceptance was invalid; operator reconciliation is required",
            )
            .await?;
        return Err(DisplayError::new(
            "DBEV creation acceptance was invalid; operator reconciliation is required",
        )
        .with_status(axum::http::StatusCode::BAD_GATEWAY)
        .into());
    }

    let mut accepted_object = accepted_value.as_object().cloned().unwrap_or_default();
    accepted_object.insert(
        "status_url".to_owned(),
        serde_json::Value::String(status_location.unwrap()),
    );
    if let Some(pool_id) = pool_runtime_id {
        accepted_object.insert("pool_id".to_owned(), serde_json::Value::String(pool_id));
    }
    let accepted_value = serde_json::Value::Object(accepted_object);
    record.update_remote_state(state, &accepted_value).await?;
    DatabaseRecord::by_server_uuid(state, server.uuid, uuid)
        .await?
        .ok_or_else(|| anyhow::anyhow!("created database record disappeared"))
}

async fn ensure_extension_enabled(state: &State) -> Result<(), anyhow::Error> {
    if !extension_provisioning_enabled(state).await? {
        return Err(
            DisplayError::new("the DatabasesEverywhere extension is disabled")
                .with_status(axum::http::StatusCode::SERVICE_UNAVAILABLE)
                .into(),
        );
    }
    Ok(())
}

pub async fn extension_provisioning_enabled(state: &State) -> Result<bool, anyhow::Error> {
    let settings = state.settings.get().await?;
    let extension = settings.get_extension_settings::<crate::settings::ExtensionSettingsData>(
        "com.tomaxikz.databaseseverywhere",
    )?;
    Ok(extension.enabled)
}

pub(super) fn creation_status_location(
    header: Option<&str>,
    response: &serde_json::Value,
    instance_id: &str,
) -> Result<String, anyhow::Error> {
    let fallback = format!("/api/instances/{instance_id}/status");
    let location = header
        .or_else(|| {
            response
                .get("status_url")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| {
            response
                .pointer("/instance/status_url")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| {
            response
                .pointer("/result/status_url")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| {
            response
                .pointer("/result/instance/status_url")
                .and_then(serde_json::Value::as_str)
        })
        .unwrap_or(&fallback);
    if !location.starts_with("/api/") || location.starts_with("//") {
        return Err(DisplayError::new(
            "DatabasesEverywhere returned an invalid instance creation status location",
        )
        .with_status(axum::http::StatusCode::BAD_GATEWAY)
        .into());
    }
    Ok(location.to_owned())
}

pub(super) fn creation_response_is_compatible(
    response: &serde_json::Value,
    instance_id: &str,
) -> bool {
    let mismatched_instance = remote_instance(response)
        .get("instance_id")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|returned| returned != instance_id);
    let invalid_status =
        remote_status(response).is_some_and(|status| !matches!(status, "creating" | "booting"));
    !mismatched_instance && !invalid_status
}

pub(super) fn shared_child_status_location(
    response: &serde_json::Value,
    instance_id: &str,
) -> Result<String, anyhow::Error> {
    if response
        .get("instance_id")
        .and_then(serde_json::Value::as_str)
        != Some(instance_id)
    {
        return Err(DisplayError::new(
            "DBEV shared-child acceptance returned a mismatched root instance_id",
        )
        .with_status(axum::http::StatusCode::BAD_GATEWAY)
        .into());
    }
    let location = response
        .get("status_url")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            DisplayError::new("DBEV shared-child acceptance is missing the root status_url")
                .with_status(axum::http::StatusCode::BAD_GATEWAY)
        })?;
    if location != format!("/api/instances/{}/status", urlencoding::encode(instance_id)) {
        return Err(DisplayError::new(
            "DBEV shared-child acceptance returned an invalid status_url",
        )
        .with_status(axum::http::StatusCode::BAD_GATEWAY)
        .into());
    }
    Ok(location.to_owned())
}

pub(super) fn shared_child_response_is_compatible(
    response: &serde_json::Value,
    instance_id: &str,
) -> bool {
    response.is_object()
        && response
            .get("instance_id")
            .and_then(serde_json::Value::as_str)
            == Some(instance_id)
        && response
            .get("status_url")
            .and_then(serde_json::Value::as_str)
            .is_some()
        && response.get("data").is_none()
        && response.get("instance").is_none()
        && response.get("pool_limits").is_none()
        && response.get("shared_pool").is_none()
}

fn validate_create_input(input: &CreateDatabaseInput) -> Result<(), anyhow::Error> {
    let display_name = input.display_name.trim();
    if display_name.is_empty() || display_name.chars().count() > 191 {
        return Err(
            DisplayError::new("database display name must contain 1 to 191 characters").into(),
        );
    }
    if let Some(database_name) = input.database_name.as_deref().map(str::trim)
        && !database_name.is_empty()
    {
        validate_identifier("database name", database_name)?;
    }
    if let Some(username) = input.username.as_deref().map(str::trim)
        && !username.is_empty()
    {
        validate_identifier("username", username)?;
    }
    if let Some(image) = input.image.as_deref() {
        validate_image(image)?;
    }
    Ok(())
}

fn validate_identifier(label: &str, value: &str) -> Result<(), anyhow::Error> {
    if !DATABASE_IDENTIFIER.is_match(value) {
        return Err(DisplayError::new(format!(
            "{label} must start with an ASCII letter and contain at most 63 letters, digits, underscores, or dashes"
        ))
        .into());
    }
    const RESERVED: &[&str] = &[
        "postgres",
        "mysql",
        "admin",
        "root",
        "default",
        "dbe_admin",
        "dbe_health",
    ];
    if RESERVED
        .iter()
        .any(|reserved| value.eq_ignore_ascii_case(reserved))
    {
        return Err(DisplayError::new(format!("{label} is reserved")).into());
    }
    Ok(())
}
