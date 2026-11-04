use crate::{
    dbev::DbevClient,
    persistence::{DatabaseRecord, NodeRecord},
};
use axum::http::StatusCode;
use shared::{State, response::DisplayError};

pub fn count_backup_records(value: &serde_json::Value) -> Result<i64, anyhow::Error> {
    let records = value.as_array().ok_or_else(|| {
        DisplayError::new("DatabasesEverywhere returned an invalid backup list")
            .with_status(StatusCode::BAD_GATEWAY)
    })?;
    i64::try_from(records.len()).map_err(Into::into)
}

pub async fn database_backup_usage(
    state: &State,
    database: &DatabaseRecord,
) -> Result<i64, anyhow::Error> {
    let node = NodeRecord::require(state, database.dbev_node_uuid).await?;
    let client = DbevClient::for_node(state, &node).await?;
    let backups = client
        .get::<serde_json::Value>(&format!(
            "/api/instances/{}/backups",
            urlencoding::encode(&database.instance_id())
        ))
        .await?;
    count_backup_records(&backups)
}

#[cfg(test)]
mod tests {
    use super::count_backup_records;

    #[test]
    fn counts_root_backup_arrays_and_rejects_wrappers() {
        assert_eq!(
            count_backup_records(&serde_json::json!([{}, {}])).unwrap(),
            2
        );
        for value in [
            serde_json::json!({ "backups": [{}] }),
            serde_json::json!({ "items": [{}, {}, {}] }),
            serde_json::json!({ "data": [] }),
        ] {
            assert!(count_backup_records(&value).is_err());
        }
    }

    #[test]
    fn rejects_unknown_backup_response_shapes() {
        assert!(count_backup_records(&serde_json::json!({ "status": "ok" })).is_err());
    }
}
