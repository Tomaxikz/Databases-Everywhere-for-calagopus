use super::{client_for_database, ensure_database_mutable};
use crate::{domain::DeploymentMode, persistence::DatabaseRecord};
use shared::{State, response::DisplayError};

pub async fn set_database_power(
    state: &State,
    database: &DatabaseRecord,
    action: &str,
) -> Result<serde_json::Value, anyhow::Error> {
    ensure_database_mutable(database)?;
    validate_database_power_action(database.deployment_mode, action)?;
    if database.status == "quarantined" {
        return Err(DisplayError::new(
            "this database is quarantined; inspect or reconcile it before using normal power actions",
        )
        .with_status(axum::http::StatusCode::CONFLICT)
        .into());
    }
    let (node, client) = client_for_database(state, database).await?;
    let response = client
        .post::<serde_json::Value, _>(
            &format!(
                "/api/instances/{}/power",
                urlencoding::encode(&database.instance_id())
            ),
            &serde_json::json!({ "action": action }),
        )
        .await?;
    database.update_remote_state(state, &response).await?;
    drop(node);
    Ok(response)
}

pub(super) fn validate_database_power_action(
    deployment_mode: DeploymentMode,
    action: &str,
) -> Result<(), anyhow::Error> {
    if !matches!(action, "start" | "stop" | "restart" | "kill") {
        return Err(DisplayError::new("unsupported DatabasesEverywhere power action").into());
    }
    if deployment_mode == DeploymentMode::Shared && !matches!(action, "start" | "stop") {
        return Err(DisplayError::new(
            "shared child controls only enable or disable database access; restart and kill belong to the parent pool",
        )
        .with_status(axum::http::StatusCode::CONFLICT)
        .into());
    }
    Ok(())
}
