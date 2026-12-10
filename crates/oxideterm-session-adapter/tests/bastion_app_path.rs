// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Drives the bastion through the application's own configuration builder and
//! the pooled transport, against a live appliance.
//!
//! This is the path the graphical application takes: the saved connection
//! yields the config, the registry owns the transport, and the terminal opens
//! on it.
//!
//! The appliance allows one session at a time and takes a moment to release a
//! finished one, so these tests must run one at a time with a pause between
//! them:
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
    ConnectionConsumer, ConnectionPoolConfig, SshConnectionRegistry, SshTransportClient,
};

fn store_path() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_default();
    std::path::Path::new(&base)
        .join("OxideTerm")
        .join("connections.json")
}

#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn the_applications_own_bastion_path_reaches_the_target() {
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let connection = store
        .get("8f0489f8-d3bb-4e13-87c1-31f1dba0730a")
        .expect("bastion connection should exist");

    // The application builds its transport from the saved connection.
    let config =
        ssh_config_from_saved_connection(&store, &PersistedSettings::default(), connection)
            .expect("the saved connection should yield a config");

    let registry = SshConnectionRegistry::new(ConnectionPoolConfig::default());
    let mut handle = SshTransportClient::new(config)
        .connect_shell_with_registry(registry, ConnectionConsumer::Terminal("test".into()))
        .await
        .expect("the pooled bastion shell channel should open");

    let mut output = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while std::time::Instant::now() < deadline {
        match handle.output_rx.try_recv() {
            Ok(chunk) => output.push_str(&String::from_utf8_lossy(&chunk)),
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
        if output.contains("root@") {
            break;
        }
    }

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

#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn the_applications_own_bastion_path_transfers_files() {
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let connection = store
        .get("8f0489f8-d3bb-4e13-87c1-31f1dba0730a")
        .expect("bastion connection should exist");

    let config =
        ssh_config_from_saved_connection(&store, &PersistedSettings::default(), connection)
            .expect("the saved connection should yield a config");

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
    // The appliance grants a single session per authenticated connection, so
    // the file channel needs a connection of its own once the terminal is up.
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let connection = store
        .get("8f0489f8-d3bb-4e13-87c1-31f1dba0730a")
        .expect("bastion connection should exist");

    let config =
        ssh_config_from_saved_connection(&store, &PersistedSettings::default(), connection)
            .expect("the saved connection should yield a config");

    let registry = SshConnectionRegistry::new(ConnectionPoolConfig::default());

    // The terminal takes the appliance's only session.
    let mut terminal = SshTransportClient::new(config.clone())
        .connect_shell_with_registry(
            registry.clone(),
            ConnectionConsumer::Terminal("test".into()),
        )
        .await
        .expect("the pooled bastion shell channel should open");
    let mut terminal_output = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while std::time::Instant::now() < deadline {
        match terminal.output_rx.try_recv() {
            Ok(chunk) => terminal_output.push_str(&String::from_utf8_lossy(&chunk)),
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
        if terminal_output.contains("root@") {
            break;
        }
    }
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
