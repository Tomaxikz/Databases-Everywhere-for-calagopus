use super::ensure_database_mutable;
use crate::{dbev::DbevClient, persistence::DatabaseRecord};
use serde::Serialize;
use shared::{State, response::DisplayError};
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DeleteDatabaseOutcome {
    pub deferred: bool,
}

pub async fn delete_database(
    state: &State,
    database: &DatabaseRecord,
    reason: &str,
) -> Result<DeleteDatabaseOutcome, anyhow::Error> {
    ensure_database_mutable(database)?;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(DisplayError::new("a deletion reason is required").into());
    }
    let node = crate::persistence::NodeRecord::require(state, database.dbev_node_uuid).await?;
    let client = DbevClient::for_mutation(state, &node).await?;
    let path = format!(
        "/api/instances/{}?confirm=true&reason={}",
        urlencoding::encode(&database.instance_id()),
        urlencoding::encode(reason),
    );

    match client.delete_allow_not_found(&path).await {
        Ok(Some(response)) => {
            if !deletion_response_confirms_purge(&response) {
                return Err(DisplayError::new(
                    "DatabasesEverywhere did not confirm permanent deletion and purge",
                )
                .with_status(axum::http::StatusCode::BAD_GATEWAY)
                .into());
            }
            database.delete_local(state).await?;
            Ok(DeleteDatabaseOutcome { deferred: false })
        }
        Ok(None) => {
            database.delete_local(state).await?;
            Ok(DeleteDatabaseOutcome { deferred: false })
        }
        // Never replay a delete after an ambiguous response.
        Err(error) => Err(error),
    }
}

pub(crate) fn deletion_response_confirms_purge(response: &serde_json::Value) -> bool {
    response.get("deleted").and_then(serde_json::Value::as_bool) == Some(true)
        && response.get("purged").and_then(serde_json::Value::as_bool) == Some(true)
}
