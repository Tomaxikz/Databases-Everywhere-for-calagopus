use super::{ensure_database_mutable, mutation_outcome_is_ambiguous};
use crate::{
    dbev::{DbevCapabilities, DbevClient},
    domain::{DeploymentMode, NodeDeploymentPolicy},
    persistence::{DatabaseRecord, migration_status, remote_instance, remote_runtime_id},
};
use serde::{Deserialize, Serialize};
use shared::{State, response::DisplayError};
use utoipa::ToSchema;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct StartDeploymentMigrationInput {
    pub target_mode: DeploymentMode,
    pub pool_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DeploymentMigrationOutcome {
    pub migration: serde_json::Value,
    pub location: Option<String>,
}

pub async fn start_deployment_migration(
    state: &State,
    database: &DatabaseRecord,
    input: StartDeploymentMigrationInput,
) -> Result<DeploymentMigrationOutcome, anyhow::Error> {
    ensure_database_mutable(database)?;
    if input.target_mode == database.deployment_mode {
        return Err(
            DisplayError::new("the database already uses the requested placement")
                .with_status(axum::http::StatusCode::CONFLICT)
                .into(),
        );
    }

    let node = crate::persistence::NodeRecord::require(state, database.dbev_node_uuid).await?;
    if node.deployment_policy != NodeDeploymentPolicy::Hybrid {
        return Err(DisplayError::new(
            "dedicated/shared migrations are available only while this node uses hybrid policy",
        )
        .with_status(axum::http::StatusCode::CONFLICT)
        .into());
    }
    let (client, system) = DbevClient::for_mutation_with_system(state, &node).await?;
    if !DbevCapabilities::from_system(&system)
        .supports_deployment(database.protocol, input.target_mode)
    {
        return Err(DisplayError::new(format!(
            "{} does not support {} placement on this DatabasesEverywhere node",
            database.protocol.label(),
            input.target_mode.as_str(),
        ))
        .with_status(axum::http::StatusCode::CONFLICT)
        .into());
    }

    let mut request = serde_json::json!({ "target_mode": input.target_mode });
    let destination_pool_id = if input.target_mode == DeploymentMode::Shared {
        if !DbevCapabilities::from_system(&system).supports_private_shared(database.protocol) {
            return Err(DisplayError::new(crate::dbev::private_shared_block_reason(
                &system,
                database.protocol,
                &node.api_url,
            ))
            .with_status(axum::http::StatusCode::CONFLICT)
            .into());
        }
        let pool_id = input
            .pool_id
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                DisplayError::new(
                    "dedicated-to-shared migration requires an existing destination pool_id",
                )
                .with_status(axum::http::StatusCode::BAD_REQUEST)
            })?;
        let pool =
            crate::services::pools::load_owned_pool(state, database.server_uuid, pool_id).await?;
        if pool.mapping.node_uuid != database.dbev_node_uuid
            || pool.mapping.protocol != database.protocol
        {
            return Err(DisplayError::new(
                "the destination pool must use this database's authorized node and engine",
            )
            .with_status(axum::http::StatusCode::FORBIDDEN)
            .into());
        }
        crate::services::pools::ensure_pool_capacity(
            state,
            &pool,
            Some((&database.instance_id(), database.disk_mib)),
        )
        .await?;
        request["pool_id"] = serde_json::Value::String(pool_id.to_owned());
        Some(pool_id.to_owned())
    } else {
        if input.pool_id.is_some() {
            return Err(
                DisplayError::new("pool_id is only valid for a shared migration target")
                    .with_status(axum::http::StatusCode::BAD_REQUEST)
                    .into(),
            );
        }
        None
    };
    let placeholder = serde_json::json!({
        "status": "submitting",
        "stage": "reserving_quota",
        "target_mode": input.target_mode,
        "pool_id": destination_pool_id,
    });
    database
        .reserve_migration_target(state, input.target_mode, &placeholder)
        .await?;

    let path = format!(
        "/api/instances/{}/deployment-migrations",
        urlencoding::encode(&database.instance_id())
    );
    let accepted = client
        .post_accepted_with_location::<serde_json::Value, _>(&path, &request)
        .await;
    let accepted = match accepted {
        Ok(accepted) => accepted,
        Err(error) => {
            let ambiguous = mutation_outcome_is_ambiguous(&error);
            let migration = serde_json::json!({
                "status": if ambiguous { "submitting" } else { "failed" },
                "stage": if ambiguous { "submission_outcome_unknown" } else { "submission" },
                "target_mode": input.target_mode,
                "pool_id": destination_pool_id,
                "diagnostic": {
                    "message": if ambiguous {
                        "The migration request outcome is unknown. The target quota remains reserved and database mutations remain locked until an administrator reconciles the operation."
                    } else {
                        "DatabasesEverywhere rejected the migration request before accepting it."
                    }
                },
            });
            if ambiguous {
                database
                    .store_deployment_migration(state, &migration)
                    .await?;
            } else {
                database
                    .finish_deployment_migration(state, &migration)
                    .await?;
            }
            return Err(error);
        }
    };

    let location = match migration_location(accepted.location.as_deref(), &accepted.value) {
        Ok(location) => location,
        Err(error) => {
            database
                .store_deployment_migration(
                    state,
                    &serde_json::json!({
                        "status": "submitting",
                        "stage": "status_location_unavailable",
                        "target_mode": input.target_mode,
                        "diagnostic": {
                            "message": "DBEV accepted the placement migration but did not return a safe status location. Administrator reconciliation is required."
                        }
                    }),
                )
                .await?;
            return Err(error);
        }
    };
    let migration = migration_record(
        accepted.value,
        input.target_mode,
        &location,
        destination_pool_id.as_deref(),
    );
    let migration = persist_deployment_migration(state, database, &client, migration).await?;
    Ok(DeploymentMigrationOutcome {
        migration,
        location: Some(location),
    })
}

pub async fn refresh_deployment_migration(
    state: &State,
    database: &DatabaseRecord,
) -> Result<DeploymentMigrationOutcome, anyhow::Error> {
    let stored = database.deployment_migration.as_ref().ok_or_else(|| {
        DisplayError::new("this database has no deployment migration record")
            .with_status(axum::http::StatusCode::NOT_FOUND)
    })?;
    if !database.migration_active() {
        return Ok(DeploymentMigrationOutcome {
            migration: stored.clone(),
            location: migration_location_from_record(stored),
        });
    }
    let Some(location) = migration_location_from_record(stored) else {
        if migration_requires_reconciliation(stored) {
            return Ok(DeploymentMigrationOutcome {
                migration: stored.clone(),
                location: None,
            });
        }
        return Err(DisplayError::new(
            "the active deployment migration has no safe status location; administrator reconciliation is required",
        )
        .with_status(axum::http::StatusCode::CONFLICT)
        .into());
    };
    let node = crate::persistence::NodeRecord::require(state, database.dbev_node_uuid).await?;
    let client = DbevClient::for_node(state, &node).await?;
    let remote = client.get::<serde_json::Value>(&location).await?;
    let target = database.migration_target_mode.unwrap_or_else(|| {
        if database.deployment_mode == DeploymentMode::Dedicated {
            DeploymentMode::Shared
        } else {
            DeploymentMode::Dedicated
        }
    });
    let migration = migration_record(
        remote,
        target,
        &location,
        stored.get("pool_id").and_then(serde_json::Value::as_str),
    );
    let migration = persist_deployment_migration(state, database, &client, migration).await?;
    Ok(DeploymentMigrationOutcome {
        migration,
        location: Some(location),
    })
}

pub(super) fn migration_location(
    header: Option<&str>,
    response: &serde_json::Value,
) -> Result<String, anyhow::Error> {
    let location = header
        .or_else(|| {
            response
                .get("status_url")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| response.get("location").and_then(serde_json::Value::as_str))
        .or_else(|| {
            response
                .pointer("/migration/status_url")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| {
            response
                .pointer("/result/status_url")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| {
            response
                .pointer("/result/migration/status_url")
                .and_then(serde_json::Value::as_str)
        })
        .ok_or_else(|| {
            DisplayError::new("DatabasesEverywhere did not return a migration status location")
                .with_status(axum::http::StatusCode::BAD_GATEWAY)
        })?;
    if !location.starts_with("/api/") || location.starts_with("//") {
        return Err(DisplayError::new(
            "DatabasesEverywhere returned an invalid migration status location",
        )
        .with_status(axum::http::StatusCode::BAD_GATEWAY)
        .into());
    }
    Ok(location.to_owned())
}

fn migration_record(
    response: serde_json::Value,
    target: DeploymentMode,
    location: &str,
    pool_id: Option<&str>,
) -> serde_json::Value {
    let mut object = response.as_object().cloned().unwrap_or_default();
    object
        .entry("target_mode".to_owned())
        .or_insert_with(|| serde_json::json!(target));
    object.insert(
        "status_url".to_owned(),
        serde_json::Value::String(location.to_owned()),
    );
    if let Some(pool_id) = pool_id {
        object.insert(
            "pool_id".to_owned(),
            serde_json::Value::String(pool_id.to_owned()),
        );
    }
    serde_json::Value::Object(object)
}

fn migration_location_from_record(migration: &serde_json::Value) -> Option<String> {
    migration
        .get("status_url")
        .and_then(serde_json::Value::as_str)
        .filter(|location| location.starts_with("/api/") && !location.starts_with("//"))
        .map(str::to_owned)
}

fn migration_terminal(migration: &serde_json::Value) -> bool {
    matches!(
        migration_status(migration),
        Some("completed" | "failed" | "cancelled" | "manual_intervention")
    )
}

pub(super) fn migration_requires_reconciliation(migration: &serde_json::Value) -> bool {
    matches!(
        migration.get("stage").and_then(serde_json::Value::as_str),
        Some("submission_outcome_unknown" | "status_location_unavailable")
    )
}

async fn persist_deployment_migration(
    state: &State,
    database: &DatabaseRecord,
    client: &DbevClient,
    mut migration: serde_json::Value,
) -> Result<serde_json::Value, anyhow::Error> {
    if migration_status(&migration) == Some("completed") && remote_runtime_id(&migration).is_none()
    {
        let instance = client
            .get::<serde_json::Value>(&format!(
                "/api/instances/{}",
                urlencoding::encode(&database.instance_id())
            ))
            .await?;
        let instance = remote_instance(&instance).clone();
        migration
            .as_object_mut()
            .ok_or_else(|| {
                DisplayError::new(
                    "DatabasesEverywhere returned an invalid deployment migration response",
                )
                .with_status(axum::http::StatusCode::BAD_GATEWAY)
            })?
            .insert("instance".to_owned(), instance);
    }

    if migration_terminal(&migration) {
        database
            .finish_deployment_migration(state, &migration)
            .await?;
    } else {
        database
            .store_deployment_migration(state, &migration)
            .await?;
    }
    Ok(migration)
}
