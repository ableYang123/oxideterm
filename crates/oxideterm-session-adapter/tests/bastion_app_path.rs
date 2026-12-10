// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Drives the bastion through the application's own configuration builder and
//! the pooled transport, against a live appliance.
//!
//! This is the path the graphical application takes: the saved connection
//! yields the config, the registry owns the transport, and the terminal opens
//! on it.
//!
//! The appliance allows one interactive session at a time and keeps the
//! previous one for a while after it ends. A connection that starts too soon
//! gets a session that prints the prompts but never answers them, so a test
//! cannot tell a refused session from a working one by its output alone.
//! Each test therefore opens its session, and waits for the appliance to
//! answer the prompts before it checks anything.
//!
//! The tests share the appliance, so they must run one at a time:
//!
//! ```text
//! cargo test -p oxideterm-session-adapter --test bastion_app_path -- \
//!     --ignored --test-threads=1
//! ```

use std::time::Duration;

use oxideterm_connections::ConnectionStore;
use oxideterm_session_adapter::ssh_config_from_saved_connection;
use oxideterm_settings::PersistedSettings;
use oxideterm_ssh::{
    ConnectionConsumer, ConnectionPoolConfig, SshConfig, SshConnectionRegistry, SshTransportClient,
};

/// How long one attempt waits for the appliance to answer.
const PROBE_TIMEOUT: Duration = Duration::from_secs(40);

fn store_path() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_default();
    std::path::Path::new(&base)
        .join("OxideTerm")
        .join("connections.json")
}

fn bastion_config(store: &ConnectionStore) -> SshConfig {
    let connection = store
        .get("8f0489f8-d3bb-4e13-87c1-31f1dba0730a")
        .expect("bastion connection should exist");
    // The application builds its transport from the saved connection.
    ssh_config_from_saved_connection(store, &PersistedSettings::default(), connection)
        .expect("the saved connection should yield a config")
}

/// Reads the terminal output until it contains the marker.
macro_rules! read_until {
    ($handle:expr, $marker:expr) => {{
        let mut output = String::new();
        let deadline = std::time::Instant::now() + PROBE_TIMEOUT;
        while std::time::Instant::now() < deadline {
            match $handle.output_rx.try_recv() {
                Ok(chunk) => output.push_str(&String::from_utf8_lossy(&chunk)),
                Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
            }
            if output.contains($marker) {
                break;
            }
        }
        output
    }};
}

#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn the_applications_own_bastion_path_reaches_the_target() {
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let config = bastion_config(&store);

    let registry = SshConnectionRegistry::new(ConnectionPoolConfig::default());
    let mut handle = SshTransportClient::new(config)
        .connect_shell_with_registry(registry, ConnectionConsumer::Terminal("test".into()))
        .await
        .expect("the pooled bastion shell channel should open");

    // The appliance answers the prompts only once it accepts the session, so
    // the reply decides whether the session works.
    let output = read_until!(handle, "root@");

    println!("--- application path output ---\n{output}\n--- end ---");
    assert!(
        output.contains("[root@"),
        "the target shell should be reachable, got: {output}"
    );
    assert!(
        !output.contains("Authentication failed"),
        "the appliance must not reject the session, got: {output}"
    );
}

/// The second saved bastion connection must reach the target the same way the
/// first one does.
///
/// Both front the appliance, so both answer the appliance's terminal prompt
/// with the target password and both end up in a target shell.
#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn the_second_bastion_connection_reaches_the_target() {
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let connection = store
        .get("02edc65f-7508-42c3-b282-faf4534c527c")
        .expect("the second bastion connection should exist");

    let config =
        ssh_config_from_saved_connection(&store, &PersistedSettings::default(), connection)
            .expect("the saved connection should yield a config");

    let shell_login = config
        .shell_login
        .as_ref()
        .expect("the bastion terminal responder must be armed");
    assert_eq!(shell_login.username, "root");

    let registry = SshConnectionRegistry::new(ConnectionPoolConfig::default());
    let mut handle = SshTransportClient::new(config)
        .connect_shell_with_registry(registry, ConnectionConsumer::Terminal("test".into()))
        .await
        .expect("the pooled bastion shell channel should open");
    let output = read_until!(handle, "root@");

    println!("--- second connection output ---\n{output}\n--- end ---");
    assert!(
        output.contains("[root@"),
        "the target shell should be reachable, got: {output}"
    );
}

/// The third saved bastion connection must reach the target the same way the
/// first one does.
///
/// It was the connection a duplicate produced, and it is the one that used to
/// stop at the target's password prompt with nothing to answer it.
#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn the_third_bastion_connection_reaches_the_target() {
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let connection = store
        .get("dd08a7cd-aea4-44e5-9926-65b79b0c45e8")
        .expect("the third bastion connection should exist");

    let config =
        ssh_config_from_saved_connection(&store, &PersistedSettings::default(), connection)
            .expect("the saved connection should yield a config");

    let shell_login = config
        .shell_login
        .as_ref()
        .expect("the bastion terminal responder must be armed");
    assert_eq!(shell_login.username, "root");

    let registry = SshConnectionRegistry::new(ConnectionPoolConfig::default());
    let mut handle = SshTransportClient::new(config)
        .connect_shell_with_registry(registry, ConnectionConsumer::Terminal("test".into()))
        .await
        .expect("the pooled bastion shell channel should open");
    let output = read_until!(handle, "root@");

    println!("--- third connection output ---\n{output}\n--- end ---");
    assert!(
        output.contains("[root@"),
        "the target shell should be reachable, got: {output}"
    );
}

/// A connection whose password was never persisted cannot answer the
/// appliance's terminal prompt.
///
/// Such a connection used to reach the appliance anyway and earn its own
/// rejection text, which reads like a broken feature rather than a missing
/// credential. The transport must stop before the appliance is dialled.
#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn a_bastion_without_a_target_password_never_reaches_the_appliance() {
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let connection = store
        .get("8f0489f8-d3bb-4e13-87c1-31f1dba0730a")
        .expect("the bastion connection should exist");

    // The same connection without the target password. It has nothing to
    // answer the appliance's terminal prompt with.
    let mut without_password = connection.clone();
    without_password.auth = oxideterm_connections::SavedAuth::Password {
        empty_password: false,
        keychain_id: None,
        plaintext_password: None,
    };

    let config =
        ssh_config_from_saved_connection(&store, &PersistedSettings::default(), &without_password);
    assert!(
        config.is_none(),
        "a bastion connection without a target password must not reach the appliance"
    );
}

#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn the_applications_own_bastion_path_transfers_files() {
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let config = bastion_config(&store);

    let registry = SshConnectionRegistry::new(ConnectionPoolConfig::default());
    let handle = SshTransportClient::new(config)
        .connect_node_with_registry(registry, ConnectionConsumer::NodeRouter("test".into()))
        .await
        .expect("the registry node should connect");

    // The file manager asks the registry for the shared transfer session.
    let session = handle
        .acquire_sftp()
        .await
        .expect("the SFTP session should open");
    let session = session.lock().await;
    let listing = session
        .list_dir("/root", None)
        .await
        .expect("the target's home directory should be listable");
    println!("target home entries = {}", listing.len());
    assert!(
        listing.iter().any(|entry| entry.name.starts_with('.')),
        "the session must serve the target's home, got: {listing:?}"
    );
}

#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn a_bastion_transfers_files_while_the_terminal_holds_the_session() {
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let config = bastion_config(&store);

    let registry = SshConnectionRegistry::new(ConnectionPoolConfig::default());

    // The terminal takes the appliance's only session.
    let mut terminal = SshTransportClient::new(config.clone())
        .connect_shell_with_registry(
            registry.clone(),
            ConnectionConsumer::Terminal("test".into()),
        )
        .await
        .expect("the pooled bastion shell channel should open");
    let terminal_output = read_until!(terminal, "root@");
    assert!(
        terminal_output.contains("[root@"),
        "the target shell should be reachable, got: {terminal_output}"
    );

    // The file manager gets a connection of its own.
    let lease = SshTransportClient::new(config)
        .connect_dedicated_consumer_with_registry(
            registry,
            ConnectionConsumer::Sftp("test:files".into()),
            None,
        )
        .await
        .expect("the dedicated file connection should open");
    let session = lease
        .handle()
        .acquire_transfer_sftp()
        .await
        .expect("the file session should open");
    let listing = session
        .list_dir("/root", None)
        .await
        .expect("the target's home directory should be listable");
    println!("target home entries = {}", listing.len());
    assert!(
        listing.iter().any(|entry| entry.name.starts_with('.')),
        "the session must serve the target's home, got: {listing:?}"
    );
}
