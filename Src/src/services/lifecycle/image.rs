use super::{client_for_database, ensure_database_mutable, validate_image, validate_password};
use crate::{
    dbev::DbevCapabilities,
    domain::{DatabaseProtocol, DeploymentMode},
    persistence::DatabaseRecord,
};
use shared::{
    State,
    response::{DisplayError, extract_readable_error},
};

pub async fn set_database_image(
    state: &State,
    database: &DatabaseRecord,
    image: &str,
    major_upgrade: bool,
    legacy_password: Option<&str>,
) -> Result<serde_json::Value, anyhow::Error> {
    ensure_database_mutable(database)?;
    if database.deployment_mode == DeploymentMode::Shared {
        return Err(DisplayError::new(
            "shared databases use their pool image and cannot be updated individually",
        )
        .with_status(axum::http::StatusCode::CONFLICT)
        .into());
    }
    validate_image(image)?;
    if database.status == "quarantined" {
        return Err(DisplayError::new(
            "this database is quarantined; inspect or reconcile it before replacing its image",
        )
        .with_status(axum::http::StatusCode::CONFLICT)
        .into());
    }
    if major_upgrade
        && matches!(
            database.protocol,
            DatabaseProtocol::Redis | DatabaseProtocol::Valkey | DatabaseProtocol::Qdrant
        )
    {
        return Err(DisplayError::new(
            "major upgrades are not supported for Redis, Valkey, or Qdrant",
        )
        .into());
    }
    let (node, client) = client_for_database(state, database).await?;
    let system = client.system().await?;
    let capabilities = DbevCapabilities::from_system(&system);
    node.store_health(state, Some(&system), None, None).await?;

    let explicitly_supplied = legacy_password.filter(|password| !password.is_empty());
    let password = if capabilities.stored_tenant_credentials {
        explicitly_supplied.map(str::to_owned)
    } else {
        Some(match explicitly_supplied {
            Some(password) => password.to_owned(),
            None => database.decrypted_password(state).await?,
        })
    };
    if let Some(password) = password.as_deref() {
        validate_password(password)?;
    }
    let payload = image_update_payload(image, major_upgrade, password.as_deref());
    let response = client
        .patch::<serde_json::Value, _>(
            &format!(
                "/api/instances/{}/image",
                urlencoding::encode(&database.instance_id())
            ),
            &payload,
        )
        .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            if extract_readable_error(&error)
                .is_some_and(|(_, status)| status == axum::http::StatusCode::INTERNAL_SERVER_ERROR)
                && let Ok(refreshed) = client
                    .get::<serde_json::Value>(&format!(
                        "/api/instances/{}",
                        urlencoding::encode(&database.instance_id())
                    ))
                    .await
                && let Err(refresh_error) = database.update_remote_state(state, &refreshed).await
            {
                tracing::warn!(database = %database.uuid, error = ?refresh_error, "failed to refresh database state after an internal image update failure");
            }
            return Err(error);
        }
    };
    database.update_remote_state(state, &response).await?;
    Ok(response)
}

pub(super) fn image_update_payload(
    image: &str,
    major_upgrade: bool,
    password: Option<&str>,
) -> serde_json::Value {
    let mut payload = serde_json::json!({
        "image": image,
        "major_upgrade": major_upgrade,
    });
    if let Some(password) = password {
        payload["password"] = serde_json::Value::String(password.to_owned());
    }
    payload
}
