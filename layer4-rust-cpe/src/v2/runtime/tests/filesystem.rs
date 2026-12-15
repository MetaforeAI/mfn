use super::super::{directory, listener::OwnedListener, token};
use std::os::unix::{
    fs::{symlink, PermissionsExt},
    net::UnixListener,
};

#[test]
fn private_directories_reject_symlink_ancestors_and_public_permissions() {
    let root = crate::v2::tests::directory();
    let outside = crate::v2::tests::directory();
    symlink(outside.path(), root.path().join("redirect")).unwrap();
    assert!(directory::private(&root.path().join("redirect/created")).is_err());
    assert!(!outside.path().join("created").exists());
    let public = root.path().join("public");
    std::fs::create_dir(&public).unwrap();
    std::fs::set_permissions(&public, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(directory::private(&public).is_err());
    assert_eq!(
        std::fs::metadata(public).unwrap().permissions().mode() & 0o777,
        0o755
    );
}

#[test]
fn secrets_require_owned_regular_private_bounded_non_whitespace_content() {
    let root = crate::v2::tests::directory();
    let config = super::config(root.path());
    assert!(token::validate(&config.auth_token_file).is_ok());
    std::fs::set_permissions(
        &config.auth_token_file,
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(token::validate(&config.auth_token_file).is_err());
    std::fs::set_permissions(
        &config.auth_token_file,
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    std::fs::write(&config.auth_token_file, b"weak-secret-do-not-print").unwrap();
    let error = token::validate(&config.auth_token_file)
        .unwrap_err()
        .to_string();
    assert!(!error.contains("weak-secret-do-not-print"));
    std::fs::write(&config.auth_token_file, vec![b'x'; 4097]).unwrap();
    assert!(token::validate(&config.auth_token_file).is_err());
    let alias = root.path().join("alias");
    symlink(&config.auth_token_file, &alias).unwrap();
    assert!(token::validate(&alias).is_err());
}

#[tokio::test]
async fn owned_socket_lock_rejects_live_peers_and_cleans_only_its_inode() {
    let root = crate::v2::tests::directory();
    let path = root.path().join("layer4.sock");
    let owned = OwnedListener::bind(&path).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(OwnedListener::bind(&path).is_err());
    // Simulate another trusted process replacing the path. Cleanup must preserve it.
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, "replacement").unwrap();
    drop(owned);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "replacement");
    assert!(OwnedListener::bind(&path).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "replacement");
}

#[tokio::test]
async fn stale_owned_socket_is_reclaimed_but_noncooperating_live_socket_is_preserved() {
    let root = crate::v2::tests::directory();
    let path = root.path().join("layer4.sock");
    let live = UnixListener::bind(&path).unwrap();
    assert!(OwnedListener::bind(&path).is_err());
    assert!(path.exists());
    drop(live);
    let owned = OwnedListener::bind(&path).unwrap();
    drop(owned);
    assert!(!path.exists());
}

#[tokio::test]
async fn startup_rejects_invalid_secrets_and_legacy_storage_without_publishing_a_socket() {
    let root = crate::v2::tests::directory();
    let config = super::config(root.path());
    std::fs::write(&config.auth_token_file, "bad").unwrap();
    assert!(super::NativeServer::bind(&config).is_err());
    assert!(!config.layer_socket_path(4).unwrap().exists());
    std::fs::write(
        &config.auth_token_file,
        "test-token-not-a-real-secret-0123456789",
    )
    .unwrap();
    let layer = config.layer_data_dir(4).unwrap();
    directory::private(&layer).unwrap();
    let legacy = layer.join("legacy.lmdb");
    std::fs::write(&legacy, "preserve").unwrap();
    assert!(super::NativeServer::bind(&config).is_err());
    assert_eq!(std::fs::read_to_string(legacy).unwrap(), "preserve");
    assert!(!config.layer_socket_path(4).unwrap().exists());
}
