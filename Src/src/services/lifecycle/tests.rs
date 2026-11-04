use super::{
    create::{
        creation_response_is_compatible, creation_status_location,
        shared_child_response_is_compatible, shared_child_status_location,
    },
    delete::deletion_response_confirms_purge,
    image::image_update_payload,
    migration::{migration_location, migration_requires_reconciliation},
    mutation_outcome_is_ambiguous,
    password::{contains_plaintext_credential, parse_password_reset_response},
    power::validate_database_power_action,
    validate_password,
};
use crate::domain::DeploymentMode;
use shared::response::DisplayError;

#[test]
fn validates_password_contract_without_normalizing_the_secret() {
    assert!(validate_password(" a valid password ").is_ok());
    assert!(validate_password("").is_err());
    assert!(validate_password("line\nbreak").is_err());
    assert!(validate_password(&"x".repeat(4097)).is_err());
}

#[test]
fn parent_and_child_power_controls_remain_distinct() {
    for action in ["start", "stop"] {
        assert!(validate_database_power_action(DeploymentMode::Shared, action).is_ok());
    }
    for action in ["restart", "kill"] {
        assert!(validate_database_power_action(DeploymentMode::Shared, action).is_err());
        assert!(validate_database_power_action(DeploymentMode::Dedicated, action).is_ok());
    }
}

#[test]
fn rejects_passwords_in_daemon_response_models() {
    assert!(contains_plaintext_credential(&serde_json::json!({
        "instance": { "password": "must-not-be-returned" },
        "restarted": true
    })));
    assert!(!contains_plaintext_credential(&serde_json::json!({
        "instance": { "status": "running" },
        "restarted": true
    })));
}

#[test]
fn quota_is_released_only_after_deletion_and_purge_are_both_confirmed() {
    assert!(deletion_response_confirms_purge(&serde_json::json!({
        "deleted": true,
        "purged": true
    })));
    assert!(!deletion_response_confirms_purge(&serde_json::json!({
        "deleted": true,
        "purged": false
    })));
    assert!(!deletion_response_confirms_purge(&serde_json::json!({
        "status": "deleting"
    })));
}

#[test]
fn accepts_live_and_recreated_password_rotation_responses() {
    for restarted in [false, true] {
        let response = serde_json::json!({
            "instance": { "instance_id": "example", "status": "running" },
            "restarted": restarted
        });
        let (instance, actual) = parse_password_reset_response(&response).unwrap();
        assert_eq!(actual, restarted);
        assert_eq!(
            instance.get("status").and_then(serde_json::Value::as_str),
            Some("running")
        );
    }
}

#[test]
fn modern_image_update_omits_password_and_legacy_update_keeps_it() {
    let modern = image_update_payload("postgres:17.5", false, None);
    assert_eq!(
        modern.get("image").and_then(serde_json::Value::as_str),
        Some("postgres:17.5")
    );
    assert!(!modern.as_object().unwrap().contains_key("password"));

    let legacy = image_update_payload("postgres:17.5", false, Some("legacy-secret"));
    assert_eq!(
        legacy.get("password").and_then(serde_json::Value::as_str),
        Some("legacy-secret")
    );
}

#[test]
fn deployment_migrations_follow_any_safe_daemon_status_location() {
    assert_eq!(
        migration_location(
            Some("/api/deployment-migrations/job-1"),
            &serde_json::Value::Null,
        )
        .unwrap(),
        "/api/deployment-migrations/job-1"
    );
    assert!(
        migration_location(Some("//other-host.example/job-1"), &serde_json::Value::Null).is_err()
    );
    assert_eq!(
        migration_location(
            None,
            &serde_json::json!({
                "result": {
                    "migration": { "status_url": "/api/deployment-migrations/job-2" }
                }
            }),
        )
        .unwrap(),
        "/api/deployment-migrations/job-2"
    );
}

#[test]
fn creation_uses_returned_safe_status_location_with_legacy_fallback() {
    assert_eq!(
        creation_status_location(
            Some("/api/operations/create-1"),
            &serde_json::Value::Null,
            "instance-1",
        )
        .unwrap(),
        "/api/operations/create-1"
    );
    assert_eq!(
        creation_status_location(None, &serde_json::Value::Null, "instance-1").unwrap(),
        "/api/instances/instance-1/status"
    );
    assert_eq!(
        creation_status_location(
            None,
            &serde_json::json!({
                "result": {
                    "instance": { "status_url": "/api/operations/create-2" }
                }
            }),
            "instance-1",
        )
        .unwrap(),
        "/api/operations/create-2"
    );
    assert!(
        creation_status_location(
            Some("https://other.example/api/operations/create-1"),
            &serde_json::Value::Null,
            "instance-1",
        )
        .is_err()
    );
}

#[test]
fn shared_child_creation_requires_direct_root_identity_and_status() {
    let response = serde_json::json!({
        "instance_id": "instance-1",
        "status_url": "/api/instances/instance-1/status"
    });
    assert!(shared_child_response_is_compatible(&response, "instance-1"));
    assert_eq!(
        shared_child_status_location(&response, "instance-1").unwrap(),
        "/api/instances/instance-1/status"
    );
    assert!(!shared_child_response_is_compatible(
        &serde_json::json!({ "data": response }),
        "instance-1"
    ));
    assert!(
        shared_child_status_location(
            &serde_json::json!({
                "instance_id": "instance-2", "status_url": "/api/instances/instance-1/status"
            }),
            "instance-1"
        )
        .is_err()
    );
}

#[test]
fn creation_accepts_sparse_jobs_but_rejects_conflicting_instance_state() {
    assert!(creation_response_is_compatible(
        &serde_json::json!({ "status_url": "/api/operations/create-1" }),
        "instance-1",
    ));
    assert!(creation_response_is_compatible(
        &serde_json::Value::Null,
        "instance-1",
    ));
    assert!(!creation_response_is_compatible(
        &serde_json::json!({
            "instance": { "instance_id": "different", "status": "creating" }
        }),
        "instance-1",
    ));
    assert!(!creation_response_is_compatible(
        &serde_json::json!({
            "instance": { "instance_id": "instance-1", "status": "running" }
        }),
        "instance-1",
    ));
}

#[test]
fn ambiguous_mutation_failures_do_not_release_reserved_quota() {
    for status in [
        axum::http::StatusCode::REQUEST_TIMEOUT,
        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        axum::http::StatusCode::BAD_GATEWAY,
        axum::http::StatusCode::GATEWAY_TIMEOUT,
    ] {
        let error: anyhow::Error = DisplayError::new("ambiguous mutation outcome")
            .with_status(status)
            .into();
        assert!(mutation_outcome_is_ambiguous(&error));
    }

    let rejected: anyhow::Error = DisplayError::new("capacity exhausted")
        .with_status(axum::http::StatusCode::SERVICE_UNAVAILABLE)
        .into();
    assert!(mutation_outcome_is_ambiguous(&rejected));
}

#[test]
fn uncertain_migration_submissions_require_manual_reconciliation() {
    for stage in ["submission_outcome_unknown", "status_location_unavailable"] {
        assert!(migration_requires_reconciliation(&serde_json::json!({
            "status": "submitting",
            "stage": stage,
        })));
    }
    assert!(!migration_requires_reconciliation(&serde_json::json!({
        "status": "running",
        "stage": "copying_data",
    })));
}
