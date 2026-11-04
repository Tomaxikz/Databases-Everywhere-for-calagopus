use crate::{
    dbev::{DbevCapabilities, DbevClient, validate_system_response},
    domain::DatabaseProtocol,
    persistence::NodeRecord,
};
use axum::{
    Extension,
    extract::{Path, Query},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use shared::{
    ApiError, GetState, State,
    models::{
        admin_activity::GetAdminActivityLogger,
        user::{GetPermissionManager, GetUser},
    },
    response::{ApiResponse, ApiResponseResult},
};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

#[derive(Serialize, ToSchema)]
struct Response {
    #[schema(value_type = serde_json::Value)]
    result: serde_json::Value,
}

mod test {
    use super::*;
    use crate::dbev::connection_check::{self, ConnectionCheck, ExpectedIdentity};

    #[utoipa::path(get, path = "/test", responses(
        (status = OK, body = ConnectionCheck),
    ))]
    pub async fn route(
        state: GetState,
        permissions: GetPermissionManager,
        Extension(node): Extension<NodeRecord>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        let client = DbevClient::for_node(&state, &node).await?;
        let check = connection_check::run(
            &client,
            ExpectedIdentity {
                daemon_uuid: &node.daemon_uuid,
                token_id: &node.token_id,
            },
        )
        .await;
        let error = check
            .failure()
            .or_else(|| check.mutation_block_reason.clone());
        node.store_health(
            &state,
            check.system.as_ref(),
            check.resources.as_ref(),
            error.as_deref(),
        )
        .await?;
        ApiResponse::new_serialized(check).ok()
    }
}

mod resources {
    use super::*;

    #[utoipa::path(get, path = "/resources", responses((status = OK, body = inline(Response))))]
    pub async fn route(
        state: GetState,
        permissions: GetPermissionManager,
        Extension(node): Extension<NodeRecord>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        let result = DbevClient::for_node(&state, &node)
            .await?
            .get::<serde_json::Value>("/api/admin/resources")
            .await?;
        ApiResponse::new_serialized(Response { result }).ok()
    }
}

mod instances {
    use super::*;

    #[utoipa::path(get, path = "/instances", responses((status = OK, body = inline(Response))))]
    pub async fn route(
        state: GetState,
        permissions: GetPermissionManager,
        Extension(node): Extension<NodeRecord>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        let result = DbevClient::for_node(&state, &node)
            .await?
            .get::<serde_json::Value>("/api/instances")
            .await?;
        ApiResponse::new_serialized(Response { result }).ok()
    }
}

mod shared_pools {
    use super::*;

    #[utoipa::path(get, path = "/pools", responses((status = OK, body = inline(Response))))]
    pub async fn list(
        state: GetState,
        permissions: GetPermissionManager,
        Extension(node): Extension<NodeRecord>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        let mut result = Vec::new();
        for mapping in crate::persistence::SharedPool::list_for_node(&state, node.uuid).await? {
            let Some(runtime_id) = mapping.runtime_id.as_deref() else {
                continue;
            };
            let owned =
                crate::services::pools::load_owned_pool_on_node(&state, node.uuid, runtime_id)
                    .await?;
            result.push(owned.remote);
        }
        ApiResponse::new_serialized(Response {
            result: serde_json::Value::Array(result),
        })
        .ok()
    }

    #[utoipa::path(get, path = "/pools/{runtime_id}", params(
        ("runtime_id" = String, Path, description = "Physical shared-pool runtime ID"),
    ), responses((status = OK, body = inline(Response))))]
    pub async fn get(
        state: GetState,
        permissions: GetPermissionManager,
        Extension(node): Extension<NodeRecord>,
        Path((_dbev_node, runtime_id)): Path<(String, String)>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        let owned =
            crate::services::pools::load_owned_pool_on_node(&state, node.uuid, &runtime_id).await?;
        ApiResponse::new_serialized(Response {
            result: owned.remote,
        })
        .ok()
    }

    #[utoipa::path(get, path = "/pools/{runtime_id}/instances", params(
        ("runtime_id" = String, Path, description = "Physical shared-pool runtime ID"),
    ), responses((status = OK, body = inline(Response))))]
    pub async fn instances(
        state: GetState,
        permissions: GetPermissionManager,
        Extension(node): Extension<NodeRecord>,
        Path((_dbev_node, runtime_id)): Path<(String, String)>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        let owned =
            crate::services::pools::load_owned_pool_on_node(&state, node.uuid, &runtime_id).await?;
        let result = crate::services::pools::owned_pool_instances(&state, &owned).await?;
        ApiResponse::new_serialized(Response {
            result: serde_json::Value::Array(result),
        })
        .ok()
    }
}

mod monitoring_token {
    use super::*;

    #[derive(Deserialize, ToSchema)]
    pub struct Payload {
        instances: Vec<String>,
    }

    #[derive(Serialize)]
    struct MintPayload<'a> {
        subject: String,
        scopes: &'a [&'static str],
        instances: &'a [String],
        ttl_seconds: u16,
    }

    #[derive(Deserialize)]
    struct MintedToken {
        #[serde(default = "default_token_type")]
        token_type: String,
        #[serde(alias = "jwt")]
        token: String,
        expires_at_unix: i64,
    }

    #[derive(Serialize, ToSchema)]
    struct TokenResponse {
        token_type: String,
        token: String,
        expires_at_unix: i64,
        url: String,
        scopes: Vec<&'static str>,
    }

    fn default_token_type() -> String {
        "Bearer".to_owned()
    }

    #[utoipa::path(post, path = "/monitoring/ws-token", request_body = inline(Payload), responses(
        (status = OK, body = inline(TokenResponse)),
        (status = BAD_REQUEST, body = ApiError),
        (status = BAD_GATEWAY, body = ApiError),
    ))]
    pub async fn route(
        state: GetState,
        permissions: GetPermissionManager,
        user: GetUser,
        Extension(node): Extension<NodeRecord>,
        shared::Payload(data): shared::Payload<Payload>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        if data.instances.is_empty()
            || data.instances.len() > 4096
            || data.instances.iter().any(|instance| {
                instance.is_empty()
                    || instance.len() > 191
                    || instance.chars().any(|character| {
                        !(character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
                    })
            })
        {
            return Err(shared::response::DisplayError::new(
                "monitoring selection must contain 1 to 4096 valid instance IDs",
            )
            .with_status(StatusCode::BAD_REQUEST)
            .into());
        }
        let client = DbevClient::for_node(&state, &node).await?;
        let scopes = &["monitor:read"];
        let minted = client
            .post::<MintedToken, _>(
                "/api/ws-token",
                &MintPayload {
                    subject: format!("panel-admin-{}", user.uuid),
                    scopes,
                    instances: &data.instances,
                    ttl_seconds: 120,
                },
            )
            .await?;
        ApiResponse::new_serialized(TokenResponse {
            token_type: minted.token_type,
            token: minted.token,
            expires_at_unix: minted.expires_at_unix,
            url: client.websocket_url("/ws/monitoring")?,
            scopes: scopes.to_vec(),
        })
        .ok()
    }
}

mod backup_status {
    use super::*;

    #[utoipa::path(get, path = "/backup-status", responses((status = OK, body = inline(Response))))]
    pub async fn route(
        state: GetState,
        permissions: GetPermissionManager,
        Extension(node): Extension<NodeRecord>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        let result = DbevClient::for_node(&state, &node)
            .await?
            .get::<serde_json::Value>("/api/admin/backups/status")
            .await?;
        ApiResponse::new_serialized(Response { result }).ok()
    }
}

mod backup_run {
    use super::*;

    #[utoipa::path(post, path = "/backup-run", responses((status = OK, body = inline(Response))))]
    pub async fn route(
        state: GetState,
        permissions: GetPermissionManager,
        activity_logger: GetAdminActivityLogger,
        Extension(node): Extension<NodeRecord>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        let result = DbevClient::for_mutation(&state, &node)
            .await?
            .post::<serde_json::Value, _>("/api/admin/backups/run", &serde_json::json!({}))
            .await?;
        activity_logger
            .log(
                "databases-everywhere-node:backup-run",
                serde_json::json!({ "uuid": node.uuid }),
            )
            .await;
        ApiResponse::new_serialized(Response { result }).ok()
    }
}

mod config {
    use super::*;

    #[derive(Deserialize, Serialize, ToSchema)]
    struct ConfigPatchResponse {
        applied: bool,
        restart_required: bool,
        config_path: String,
    }

    #[derive(Serialize, ToSchema)]
    struct ConfigResponse {
        result: ConfigPatchResponse,
    }

    #[derive(Deserialize, ToSchema)]
    pub struct Payload {
        #[schema(value_type = serde_json::Value)]
        patch: serde_json::Value,
    }

    #[utoipa::path(patch, path = "/remote-config", request_body = inline(Payload), responses(
        (status = OK, body = inline(ConfigResponse)),
        (status = BAD_REQUEST, body = ApiError),
    ))]
    pub async fn route(
        state: GetState,
        permissions: GetPermissionManager,
        activity_logger: GetAdminActivityLogger,
        Extension(node): Extension<NodeRecord>,
        shared::Payload(data): shared::Payload<Payload>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.update")?;
        if !data.patch.is_object() {
            return Err(ApiResponse::error(
                "configuration patch must be a JSON object",
            ));
        }
        reject_unsafe_live_patch(&data.patch)?;
        let result = DbevClient::for_mutation(&state, &node)
            .await?
            .patch::<ConfigPatchResponse, _>("/api/system/config", &data.patch)
            .await?;
        if !result.applied {
            return Err(ApiResponse::error(
                "The daemon did not confirm that the change was applied. Check the daemon log, then try again.",
            )
            .with_status(StatusCode::BAD_GATEWAY));
        }
        let mut configuration = node.configuration.clone();
        merge_patch(&mut configuration, &data.patch);
        node.update_configuration(&state, configuration).await?;
        if result.restart_required {
            node.mark_restart_required(&state, true).await?;
        }
        let keys = data
            .patch
            .as_object()
            .map(|object| object.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        activity_logger
            .log(
                "databases-everywhere-node:config-patch",
                serde_json::json!({ "uuid": node.uuid, "keys": keys }),
            )
            .await;
        ApiResponse::new_serialized(ConfigResponse { result }).ok()
    }
}

mod scheduler_recommendation {
    use super::*;
    use shared::response::DisplayError;

    const MAX_SIZE_BYTES: u64 = 68_719_476_736;

    #[derive(Debug, Deserialize, ToSchema)]
    pub struct Params {
        protocol: DatabaseProtocol,
        action: String,
        size_bytes: u64,
        target_disk_mib: u64,
        mode: String,
        compressed: bool,
    }

    impl Params {
        fn upstream_query(&self) -> Result<String, anyhow::Error> {
            if !matches!(self.action.as_str(), "import" | "export") {
                return Err(DisplayError::new("scheduler action must be import or export").into());
            }
            if !(1..=MAX_SIZE_BYTES).contains(&self.size_bytes) {
                return Err(DisplayError::new(format!(
                    "scheduler size must be between 1 and {MAX_SIZE_BYTES} bytes"
                ))
                .into());
            }
            if self.target_disk_mib < 1 {
                return Err(
                    DisplayError::new("scheduler target disk must be at least 1 MiB").into(),
                );
            }
            if !matches!(self.mode.as_str(), "merge" | "wipe") {
                return Err(DisplayError::new("scheduler mode must be merge or wipe").into());
            }

            // Normalize combinations the scheduler contract rejects.
            let mode = if self.action == "export" {
                "merge"
            } else {
                self.mode.as_str()
            };
            let compressed = self.compressed
                || matches!(
                    self.protocol,
                    DatabaseProtocol::Mongodb
                        | DatabaseProtocol::Redis
                        | DatabaseProtocol::Valkey
                        | DatabaseProtocol::Qdrant
                );
            Ok(format!(
                "protocol={}&action={}&size_bytes={}&target_disk_mib={}&mode={}&compressed={}",
                self.protocol.as_str(),
                self.action,
                self.size_bytes,
                self.target_disk_mib,
                mode,
                compressed
            ))
        }
    }

    #[utoipa::path(get, path = "/scheduler/recommendation", params(
        ("protocol" = DatabaseProtocol, Query),
        ("action" = String, Query),
        ("size_bytes" = u64, Query),
        ("target_disk_mib" = u64, Query),
        ("mode" = String, Query),
        ("compressed" = bool, Query),
    ), responses(
        (status = OK, body = inline(Response)),
        (status = BAD_REQUEST, body = ApiError),
        (status = NOT_FOUND, body = ApiError),
    ))]
    pub async fn route(
        state: GetState,
        permissions: GetPermissionManager,
        Extension(node): Extension<NodeRecord>,
        Query(params): Query<Params>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        let client = DbevClient::for_node(&state, &node).await?;
        let system = client.system().await?;
        if !DbevCapabilities::from_system(&system).scheduler_recommendations {
            return Err(DisplayError::new(
                "scheduler recommendations require DatabasesEverywhere API 0.12 or newer",
            )
            .with_status(StatusCode::NOT_FOUND)
            .into());
        }
        let result = client
            .get::<serde_json::Value>(&format!(
                "/api/system/import-export-scheduler/recommendation?{}",
                params.upstream_query()?
            ))
            .await?;
        ApiResponse::new_serialized(Response { result }).ok()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn serializes_exact_scheduler_query_and_normalizes_physical_archives() {
            let params = Params {
                protocol: DatabaseProtocol::Mongodb,
                action: "export".to_owned(),
                size_bytes: 1,
                target_disk_mib: 1,
                mode: "wipe".to_owned(),
                compressed: false,
            };
            assert_eq!(
                params.upstream_query().unwrap(),
                "protocol=mongodb&action=export&size_bytes=1&target_disk_mib=1&mode=merge&compressed=true"
            );
        }

        #[test]
        fn rejects_scheduler_query_boundaries() {
            let mut params = Params {
                protocol: DatabaseProtocol::Postgres,
                action: "import".to_owned(),
                size_bytes: 1,
                target_disk_mib: 1,
                mode: "merge".to_owned(),
                compressed: false,
            };
            assert!(params.upstream_query().is_ok());
            params.size_bytes = MAX_SIZE_BYTES + 1;
            assert!(params.upstream_query().is_err());
            params.size_bytes = 1;
            params.target_disk_mib = 0;
            assert!(params.upstream_query().is_err());
        }
    }
}

mod pull_image {
    use super::*;

    #[derive(Deserialize, ToSchema)]
    pub struct Payload {
        protocol: DatabaseProtocol,
        image: Option<String>,
    }

    #[utoipa::path(post, path = "/pull-image", request_body = inline(Payload), responses(
        (status = OK, body = inline(Response)),
        (status = BAD_REQUEST, body = ApiError),
    ))]
    pub async fn route(
        state: GetState,
        permissions: GetPermissionManager,
        activity_logger: GetAdminActivityLogger,
        Extension(node): Extension<NodeRecord>,
        shared::Payload(data): shared::Payload<Payload>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        if data
            .image
            .as_deref()
            .is_some_and(|image| image.trim().is_empty() || image.len() > 255)
        {
            return Err(ApiResponse::error("invalid image reference"));
        }
        let result = DbevClient::for_mutation(&state, &node)
            .await?
            .post::<serde_json::Value, _>(
                "/api/admin/images/pull",
                &serde_json::json!({ "protocol": data.protocol, "image": data.image }),
            )
            .await?;
        activity_logger
            .log(
                "databases-everywhere-node:pull-image",
                serde_json::json!({
                    "uuid": node.uuid,
                    "protocol": data.protocol,
                    "image": data.image,
                }),
            )
            .await;
        ApiResponse::new_serialized(Response { result }).ok()
    }
}

mod restart_confirm {
    use super::*;

    #[utoipa::path(post, path = "/restart-confirm", responses(
        (status = OK, body = inline(Response)),
        (status = CONFLICT, body = ApiError),
    ))]
    pub async fn route(
        state: GetState,
        permissions: GetPermissionManager,
        activity_logger: GetAdminActivityLogger,
        Extension(node): Extension<NodeRecord>,
    ) -> ApiResponseResult {
        permissions.has_admin_permission("databases-everywhere-nodes.operations")?;
        let client = DbevClient::for_node(&state, &node).await?;
        let system = client.system().await?;
        if let Err(error) = validate_system_response(&system) {
            let message = error.to_string();
            node.store_health(&state, Some(&system), None, Some(&message))
                .await?;
            return Err(error.into());
        }
        node.store_health(&state, Some(&system), None, None).await?;
        node.mark_restart_required(&state, false).await?;
        activity_logger
            .log(
                "databases-everywhere-node:restart-confirmed",
                serde_json::json!({ "uuid": node.uuid }),
            )
            .await;
        ApiResponse::new_serialized(Response { result: system }).ok()
    }
}

const FORBIDDEN_LIVE_PATCH_PATHS: &[&[&str]] = &[
    &["remote"],
    &["uuid"],
    &["token_id"],
    &["token"],
    &["jwt_signing_key"],
    &["paths"],
    &["tls", "cert"],
    &["tls", "key"],
    &["api", "ssl", "cert"],
    &["api", "ssl", "key"],
    &["api", "ssl", "client_ca"],
    &["daemon", "socket_path"],
    &["disk", "fuse_quota_binary"],
    &["disk", "fuse_quota_binary_sha256"],
    &["backups", "storage", "s3", "access_key_id"],
    &["backups", "storage", "s3", "secret_access_key"],
    &["backups", "storage", "s3", "session_token"],
    &["backups", "storage", "kopia", "executable"],
    &["backups", "storage", "kopia", "config_file"],
    &["backups", "storage", "kopia", "repository_password"],
];

fn reject_unsafe_live_patch(patch: &serde_json::Value) -> Result<(), anyhow::Error> {
    for path in FORBIDDEN_LIVE_PATCH_PATHS {
        if value_has_path(patch, path) {
            return Err(shared::response::DisplayError::new(format!(
                "Live configuration patches may not modify {}. Save the Calagopus node record and deploy its generated config.yml instead.",
                path.join(".")
            ))
            .with_status(StatusCode::BAD_REQUEST)
            .into());
        }
    }
    Ok(())
}

fn value_has_path(value: &serde_json::Value, path: &[&str]) -> bool {
    let mut current = value;
    for segment in path {
        let Some(next) = current.get(*segment) else {
            return false;
        };
        current = next;
    }
    true
}

fn merge_patch(target: &mut serde_json::Value, patch: &serde_json::Value) {
    let Some(patch) = patch.as_object() else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = serde_json::json!({});
    }
    let target = target
        .as_object_mut()
        .expect("target was converted to an object");
    for (key, value) in patch {
        if value.is_null() {
            target.remove(key);
        } else {
            merge_patch(target.entry(key).or_insert(serde_json::Value::Null), value);
        }
    }
}

pub fn router(state: &State) -> OpenApiRouter<State> {
    OpenApiRouter::new()
        .routes(routes!(test::route))
        .routes(routes!(resources::route))
        .routes(routes!(instances::route))
        .routes(routes!(shared_pools::list))
        .routes(routes!(shared_pools::get))
        .routes(routes!(shared_pools::instances))
        .routes(routes!(monitoring_token::route))
        .routes(routes!(backup_status::route))
        .routes(routes!(backup_run::route))
        .routes(routes!(config::route))
        .routes(routes!(scheduler_recommendation::route))
        .routes(routes!(pull_image::route))
        .routes(routes!(restart_confirm::route))
        .with_state(state.clone())
}

#[cfg(test)]
mod live_patch_tests {
    use super::*;

    #[test]
    fn rejects_identity_secret_and_path_patches_before_proxying() {
        for patch in [
            serde_json::json!({ "remote": "https://example.invalid" }),
            serde_json::json!({ "paths": { "data": "/tmp/data" } }),
            serde_json::json!({ "tls": { "key": "/tmp/key.pem" } }),
            serde_json::json!({ "daemon": { "socket_path": "/run/podman/podman.sock" } }),
            serde_json::json!({ "backups": { "storage": { "s3": { "secret_access_key": "secret" } } } }),
        ] {
            assert!(reject_unsafe_live_patch(&patch).is_err());
        }
        assert!(
            reject_unsafe_live_patch(&serde_json::json!({
                "allocation": { "prevent_cpu_overallocation": true }
            }))
            .is_ok()
        );
    }
}
