use super::{client_for_database, ensure_database_mutable};
use crate::persistence::DatabaseRecord;
use shared::State;

pub async fn reconcile_database(
    state: &State,
    database: &DatabaseRecord,
) -> Result<serde_json::Value, anyhow::Error> {
    ensure_database_mutable(database)?;
    let (_node, client) = client_for_database(state, database).await?;
    let path = format!(
        "/api/instances/{}/reconcile",
        urlencoding::encode(&database.instance_id())
    );
    let response = client
        .post::<serde_json::Value, _>(&path, &serde_json::json!({}))
        .await?;
    database.update_remote_state(state, &response).await?;
    Ok(response)
}
