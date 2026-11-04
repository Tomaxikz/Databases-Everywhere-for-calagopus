use super::{client_for_database, ensure_database_mutable, validate_password};
use crate::persistence::{DatabaseRecord, remote_instance};
use serde::Serialize;
use shared::{State, response::DisplayError};
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ResetPasswordOutcome {
    pub restarted: bool,
}

pub async fn reset_database_password(
    state: &State,
    database: &DatabaseRecord,
    password: &str,
) -> Result<ResetPasswordOutcome, anyhow::Error> {
    ensure_database_mutable(database)?;
    validate_password(password)?;
    let (_node, client) = client_for_database(state, database).await?;
    let instance_path = format!(
        "/api/instances/{}",
        urlencoding::encode(&database.instance_id())
    );
    let current = client.get::<serde_json::Value>(&instance_path).await?;
    database.update_remote_state(state, &current).await?;
    if remote_instance(&current)
        .get("status")
        .and_then(serde_json::Value::as_str)
        != Some("running")
    {
        return Err(DisplayError::new(
            "the database must be running before its credential can be reset",
        )
        .with_status(axum::http::StatusCode::CONFLICT)
        .into());
    }

    let path = format!("{instance_path}/password");
    let response = client
        .patch::<serde_json::Value, _>(&path, &serde_json::json!({ "password": password }))
        .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            if let Ok(refreshed) = client.get::<serde_json::Value>(&instance_path).await
                && let Err(refresh_error) = database.update_remote_state(state, &refreshed).await
            {
                tracing::warn!(database = %database.uuid, error = ?refresh_error, "failed to refresh database state after a rejected credential reset");
            }
            return Err(error);
        }
    };
    if contains_plaintext_credential(&response) {
        return Err(anyhow::Error::new(
            DisplayError::new("DatabasesEverywhere returned an unsafe password reset response")
                .with_status(axum::http::StatusCode::BAD_GATEWAY),
        ));
    }

    let (instance, restarted) = parse_password_reset_response(&response)?;
    database.update_remote_state(state, instance).await?;
    database.update_password(state, password).await?;
    Ok(ResetPasswordOutcome { restarted })
}

pub(super) fn parse_password_reset_response(
    response: &serde_json::Value,
) -> Result<(&serde_json::Value, bool), anyhow::Error> {
    let restarted = response
        .get("restarted")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(invalid_password_reset_response)?;
    let instance = response
        .get("instance")
        .filter(|instance| instance.is_object())
        .ok_or_else(invalid_password_reset_response)?;
    Ok((instance, restarted))
}

fn invalid_password_reset_response() -> anyhow::Error {
    anyhow::Error::new(
        DisplayError::new("DatabasesEverywhere returned an invalid password reset response")
            .with_status(axum::http::StatusCode::BAD_GATEWAY),
    )
}

pub(super) fn contains_plaintext_credential(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(object) => object.iter().any(|(key, value)| {
            matches!(key.to_ascii_lowercase().as_str(), "password" | "api_key")
                || contains_plaintext_credential(value)
        }),
        serde_json::Value::Array(values) => values.iter().any(contains_plaintext_credential),
        _ => false,
    }
}
