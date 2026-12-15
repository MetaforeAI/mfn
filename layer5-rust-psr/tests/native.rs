mod support;
use mfn_binary_protocol::v2::{Response, Status};
use serde_json::{json, Value};
use std::os::unix::{
    fs::{MetadataExt, PermissionsExt},
    process::CommandExt,
};
use support::{exchange, square_complete, square_observe, wide_observe, Environment};

const OBSERVE: &str = "internal.shape.observe";
const COMPLETE: &str = "internal.shape.complete";

#[test]
fn operational_readiness_follows_real_pause_and_resume() {
    let environment = Environment::new();
    let child = environment.start();
    for (operation, ready) in [
        ("admin.resume_writes", true),
        ("admin.pause_writes", false),
        ("admin.resume_writes", true),
    ] {
        call(&environment, operation, None, json!({}), Status::Ok);
        let result = call(&environment, "health.get", None, json!({}), Status::Ok)
            .result
            .unwrap();
        assert_eq!(result["ready"], ready);
        assert_eq!(result["snapshot_scheduler_running"], true);
        assert_eq!(result["internal_capabilities"], json!([COMPLETE, OBSERVE]));
        let served = result["capabilities"].as_array().unwrap();
        assert!(served
            .iter()
            .all(|op| !op.as_str().unwrap().starts_with("pattern.")));
    }
    assert!(child.stop(libc::SIGTERM).success());
}

fn call(
    env: &Environment,
    operation: &str,
    pool: Option<&str>,
    payload: Value,
    expected: Status,
) -> Response {
    let response = exchange(&env.socket, operation, pool, payload);
    assert_eq!(
        response.status, expected,
        "operation {operation}: {response:?}"
    );
    response
}

fn complete_square(env: &Environment) -> Value {
    call(env, COMPLETE, Some("native"), square_complete(), Status::Ok)
        .result
        .unwrap()
}

fn learn_square(env: &Environment) {
    let pool = json!({"capacity": 4});
    call(env, "pool.put", Some("native"), pool, Status::Committed);
    for _ in 0..3 {
        call(
            env,
            OBSERVE,
            Some("native"),
            square_observe(),
            Status::Committed,
        );
    }
}

fn create_snapshot(env: &Environment, signal: i32) {
    let child = env.start();
    learn_square(env);
    assert_eq!(
        std::fs::symlink_metadata(&env.socket).unwrap().mode() & 0o777,
        0o600
    );
    call(env, "admin.snapshot", None, json!({}), Status::Ok);
    assert!(child.stop(signal).success());
    assert!(!env.socket.exists());
}

fn recover_and_delete(env: &Environment, signal: i32) {
    let child = env.start();
    let answer = complete_square(env);
    assert_eq!(answer["patterns"], 1, "{answer}");
    assert_eq!(answer["observations"], 3, "{answer}");
    assert_eq!(answer["completions"][0]["candidate"], 0, "{answer}");
    assert_eq!(answer["completions"][0]["kind"], "square", "{answer}");
    assert_eq!(answer["completions"][0]["support"], 3, "{answer}");
    call(
        env,
        "pool.delete",
        Some("native"),
        json!({}),
        Status::Committed,
    );
    call(env, "admin.snapshot", None, json!({}), Status::Ok);
    assert!(child.stop(signal).success());
}

#[test]
fn actual_owned_binary_drains_both_signals_recovers_shapes_and_empty_snapshot() {
    let env = Environment::new();
    for signal in [libc::SIGTERM, libc::SIGINT] {
        create_snapshot(&env, signal);
        recover_and_delete(&env, signal);
    }
    let child = env.start();
    let result = call(&env, "stats.get", None, json!({}), Status::Ok)
        .result
        .unwrap();
    assert_eq!(result["shapes"], 0);
    assert_eq!(result["pools"], 0);
    assert!(child.stop(libc::SIGTERM).success());
}

#[test]
fn committed_tail_and_stale_owned_socket_recover_after_actual_crash() {
    let env = Environment::new();
    let child = env.start();
    learn_square(&env);
    assert!(!child.stop(libc::SIGKILL).success());
    assert!(env.socket.exists());
    recover_and_delete(&env, libc::SIGTERM);
}

#[test]
fn retired_operations_and_unknown_fields_are_refused() {
    let env = Environment::new();
    let child = env.start();
    call(
        &env,
        "pool.put",
        Some("native"),
        json!({"capacity": 4}),
        Status::Committed,
    );
    for operation in [
        "pattern.get",
        "pattern.search",
        "pattern.delete",
        "internal.pattern.reinforce",
    ] {
        let response = call(&env, operation, Some("native"), json!({}), Status::Error);
        assert_eq!(
            response.error.unwrap().code,
            "invalid_request",
            "{operation}"
        );
    }
    for (field, val) in [
        ("memory_id", json!("41")),
        ("nodes", json!([{"code": [1]}])),
        ("embedding", json!([0.5])),
    ] {
        let mut obs = square_observe();
        obs[field] = val;
        let response = call(&env, OBSERVE, Some("native"), obs, Status::Error);
        assert_eq!(response.error.unwrap().code, "invalid_request", "{field}");
    }
    for extends in [json!(null), json!(0), json!(4), json!(9)] {
        let mut obs = square_observe();
        obs["extends"] = extends.clone();
        if extends.is_null() {
            obs.as_object_mut().unwrap().remove("extends");
        }
        let response = call(&env, OBSERVE, Some("native"), obs, Status::Error);
        assert_eq!(response.error.unwrap().code, "invalid_request", "{extends}");
    }
    let mut given = square_complete();
    given["embedding"] = json!([0.5]);
    call(&env, COMPLETE, Some("native"), given, Status::Error);
    let stats = call(&env, "stats.get", None, json!({}), Status::Ok);
    assert_eq!(stats.result.unwrap()["observations"], 0);
    assert!(child.stop(libc::SIGTERM).success());
}

fn failing_command(env: &Environment) -> std::process::Command {
    let mut command = env.command();
    // SAFETY: child-only pre-exec uses async-signal-safe libc calls, no parent state.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            let limit = libc::rlimit {
                rlim_cur: 8192,
                rlim_max: 8192,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
}

#[test]
fn writer_failure_cannot_claim_commit_or_clean_shutdown_and_preserves_committed_pool() {
    let env = Environment::new();
    let child = env.start_command(failing_command(&env));
    call(
        &env,
        "pool.put",
        Some("fault"),
        json!({"capacity": 2}),
        Status::Committed,
    );
    let failed = (0..64)
        .map(|_| exchange(&env.socket, OBSERVE, Some("fault"), wide_observe()))
        .find(|response| response.status == Status::Error)
        .expect("the file size limit fails a write");
    assert!(!failed.receipts.is_empty());
    assert!(failed
        .receipts
        .iter()
        .all(|receipt| receipt.state != mfn_core::v2::ReceiptState::Committed));
    assert!(!child.stop(libc::SIGTERM).success());
    let child = env.start();
    call(&env, "pool.get", Some("fault"), json!({}), Status::Ok);
    assert!(child.stop(libc::SIGINT).success());
}

#[test]
fn insecure_secret_and_existing_non_socket_are_preserved_and_rejected() {
    let environment = Environment::new();
    let token = environment.root.path().join("token");
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!environment.command().status().unwrap().success());
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::create_dir_all(environment.socket.parent().unwrap()).unwrap();
    std::fs::set_permissions(
        environment.socket.parent().unwrap(),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    std::fs::write(&environment.socket, b"unrelated user file").unwrap();
    assert!(!environment.command().status().unwrap().success());
    assert_eq!(
        std::fs::read(&environment.socket).unwrap(),
        b"unrelated user file"
    );
}
