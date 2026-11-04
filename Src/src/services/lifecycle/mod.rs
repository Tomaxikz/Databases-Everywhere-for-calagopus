use crate::{dbev::DbevClient, persistence::DatabaseRecord};
use shared::{
    State,
    response::{DisplayError, extract_readable_error},
};

mod create;
mod delete;
mod image;
mod migration;
mod password;
mod power;
mod reconcile;
#[cfg(test)]
mod tests;

pub use create::{CreateDatabaseInput, create_database, extension_provisioning_enabled};
pub use delete::delete_database;
pub(crate) use delete::deletion_response_confirms_purge;
pub use image::set_database_image;
pub use migration::{
    StartDeploymentMigrationInput, refresh_deployment_migration, start_deployment_migration,
};
pub use password::reset_database_password;
pub use power::set_database_power;
pub use reconcile::reconcile_database;

fn mutation_outcome_is_ambiguous(error: &anyhow::Error) -> bool {
    extract_readable_error(error).is_none_or(|(_, status)| {
        status == axum::http::StatusCode::REQUEST_TIMEOUT || status.is_server_error()
    })
}

fn ensure_database_mutable(database: &DatabaseRecord) -> Result<(), anyhow::Error> {
    if database.migration_active() {
        return Err(DisplayError::new(
            "a dedicated/shared migration is active; wait for it to finish before changing this database",
        )
        .with_status(axum::http::StatusCode::CONFLICT)
        .into());
    }
    if database.status == "deleting" {
        return Err(DisplayError::new("this database is being deleted")
            .with_status(axum::http::StatusCode::CONFLICT)
            .into());
    }
    Ok(())
}

async fn client_for_database(
    state: &State,
    database: &DatabaseRecord,
) -> Result<(crate::persistence::NodeRecord, DbevClient), anyhow::Error> {
    let node = crate::persistence::NodeRecord::require(state, database.dbev_node_uuid).await?;
    let client = DbevClient::for_mutation(state, &node).await?;
    Ok((node, client))
}

fn validate_image(image: &str) -> Result<(), anyhow::Error> {
    let image = image.trim();
    if image.is_empty() || image.len() > 255 || image.chars().any(char::is_whitespace) {
        return Err(DisplayError::new("enter a valid pinned container image reference").into());
    }
    let last_segment = image.rsplit('/').next().unwrap_or(image);
    let pinned = image.contains("@sha256:")
        || last_segment
            .rsplit_once(':')
            .is_some_and(|(_, tag)| !tag.is_empty() && tag != "latest");
    if !pinned {
        return Err(DisplayError::new(
            "container images must use a non-latest tag or sha256 digest",
        )
        .into());
    }
    Ok(())
}

fn validate_password(password: &str) -> Result<(), anyhow::Error> {
    let characters = password.chars().count();
    if !(1..=4096).contains(&characters) {
        return Err(
            DisplayError::new("password must contain between 1 and 4096 characters").into(),
        );
    }
    if password
        .chars()
        .any(|character| matches!(character, '\0' | '\r' | '\n'))
    {
        return Err(DisplayError::new(
            "password cannot contain NUL, carriage return, or line feed characters",
        )
        .into());
    }
    Ok(())
}
