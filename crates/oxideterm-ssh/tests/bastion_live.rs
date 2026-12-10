// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Drives a bastion connection through the real transport against a live host.
//!
//! The GUI cannot be scripted in every environment, so this exercises the same
//! path the application uses: build the config from the saved connection, open
//! a shell channel, and read what the appliance prints.
//!
//! The appliance allows one session at a time and takes a moment to release a
//! finished one, so these tests must run one at a time with a pause between
//! them:
//!
//! ```text
//! cargo test -p oxideterm-ssh --test bastion_live -- --ignored --test-threads=1
//! ```

use std::time::Duration;

use oxideterm_connections::{
    BastionConnectionMode, BastionTransport, ConnectionStore, bastion_login_string,
};
use oxideterm_ssh::{
    AuthMethod, ConnectionConsumer, ConnectionPoolConfig, SshConfig, SshConnectionRegistry,
    SshTransportClient,
};
use zeroize::Zeroize;

fn store_path() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_default();
    std::path::Path::new(&base)
        .join("OxideTerm")
        .join("connections.json")
}

#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn a_bastion_connection_reaches_the_target_prompt() {
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let connection = store
        .get("8f0489f8-d3bb-4e13-87c1-31f1dba0730a")
        .expect("bastion connection should exist");
    let bastion_id = connection
        .options
        .bastion_profile_id
        .clone()
        .expect("connection should select a bastion");
    let bastion = store
        .get_bastion_profile(&bastion_id)
        .expect("bastion profile should exist");
    let bastion_password = store
        .get_bastion_password(&bastion_id)
        .expect("bastion password should resolve")
        .expect("bastion password should be stored");

    let target_password = store
        .get_saved_auth_password_optional(&connection.auth)
        .expect("target password should resolve")
        .expect("target password should be stored");

    // The appliance builds its login string from the profile's prefix, the
    // charset and the resource id the connection names.
    let login_string = bastion_login_string(
        &bastion.login_prefix,
        bastion.charset,
        &connection.host,
        BastionTransport::Ssh,
        connection.options.bastion_mode,
    );
    println!("login string = {login_string}");

    let config = SshConfig {
        host: bastion.host.clone(),
        port: bastion.port,
        username: login_string,
        auth: AuthMethod::password_secret(bastion_password.clone().into_zeroizing()),
        timeout_secs: 30,
        legacy_ssh_compatibility: true,
        shell_login: Some(oxideterm_ssh::ShellLoginCredentials {
            username: connection.username.clone(),
            appliance_password: bastion_password.into_zeroizing(),
            password: target_password.into_zeroizing(),
        }),
        ..SshConfig::default()
    };

    let client = SshTransportClient::new(config);
    let mut handle = client
        .connect_shell()
        .await
        .expect("the bastion shell channel should open");

    let mut output = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while std::time::Instant::now() < deadline {
        let chunk = handle.output_rx.try_recv();
        match chunk {
            Ok(bytes) => output.push_str(&String::from_utf8_lossy(&bytes)),
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
        // The appliance reaches the target shell once its prompts are answered.
        if output.contains("root@") || output.contains("[root@") {
            break;
        }
    }

    println!("--- bastion output ---\n{output}\n--- end ---");
    assert!(
        output.contains("Login:") || output.contains("Password:"),
        "the appliance should ask for the target account"
    );
    assert!(
        output.contains("Prepare to login to the target device"),
        "the appliance should proceed to the target device"
    );
    assert!(
        output.contains("[root@"),
        "the target shell should be reachable, got: {output}"
    );
}

#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn a_bastion_menu_mode_shows_the_appliance_selection_list() {
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let connection = store
        .get("8f0489f8-d3bb-4e13-87c1-31f1dba0730a")
        .expect("bastion connection should exist");
    let bastion_id = connection
        .options
        .bastion_profile_id
        .clone()
        .expect("connection should select a bastion");
    let bastion = store
        .get_bastion_profile(&bastion_id)
        .expect("bastion profile should exist");
    let bastion_password = store
        .get_bastion_password(&bastion_id)
        .expect("bastion password should resolve")
        .expect("bastion password should be stored");

    // The menu mode sends only the prefix, so the appliance answers with its
    // own selection list instead of asking for an account.
    let login_string = bastion_login_string(
        &bastion.login_prefix,
        bastion.charset,
        &connection.host,
        BastionTransport::Ssh,
        BastionConnectionMode::Menu,
    );
    assert_eq!(login_string, bastion.login_prefix);

    let config = SshConfig {
        host: bastion.host.clone(),
        port: bastion.port,
        username: login_string,
        auth: AuthMethod::password_secret(bastion_password.into_zeroizing()),
        timeout_secs: 30,
        legacy_ssh_compatibility: true,
        // The menu mode arms no responder: the user picks the target.
        shell_login: None,
        ..SshConfig::default()
    };

    let client = SshTransportClient::new(config);
    let mut handle = client
        .connect_shell()
        .await
        .expect("the bastion shell channel should open");

    let mut output = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        match handle.output_rx.try_recv() {
            Ok(bytes) => output.push_str(&String::from_utf8_lossy(&bytes)),
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
        if output.contains("Choice:") {
            break;
        }
    }

    println!("--- menu output ---\n{output}\n--- end ---");
    assert!(
        output.contains("Choice:"),
        "the appliance should show its selection list, got: {output}"
    );
    assert!(
        !output.contains("Login:"),
        "the menu mode must not ask for an account, got: {output}"
    );
}

#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn a_pooled_bastion_connection_reaches_the_target_prompt() {
    // The application opens its terminals through the connection registry, so
    // the pooled path has to work as well as the direct one. A bastion
    // appliance grants a single session per authenticated connection, which
    // makes it the strictest case for the registry's extra channels.
    let store = ConnectionStore::load(store_path()).expect("store should load");
    let connection = store
        .get("8f0489f8-d3bb-4e13-87c1-31f1dba0730a")
        .expect("bastion connection should exist");
    let bastion_id = connection
        .options
        .bastion_profile_id
        .clone()
        .expect("connection should select a bastion");
    let bastion = store
        .get_bastion_profile(&bastion_id)
        .expect("bastion profile should exist");
    let bastion_password = store
        .get_bastion_password(&bastion_id)
        .expect("bastion password should resolve")
        .expect("bastion password should be stored");
    let target_password = store
        .get_saved_auth_password_optional(&connection.auth)
        .expect("target password should resolve")
        .expect("target password should be stored");

    let login_string = bastion_login_string(
        &bastion.login_prefix,
        bastion.charset,
        &connection.host,
        BastionTransport::Ssh,
        connection.options.bastion_mode,
    );

    let config = SshConfig {
        host: bastion.host.clone(),
        port: bastion.port,
        username: login_string,
        auth: AuthMethod::password_secret(bastion_password.clone().into_zeroizing()),
        timeout_secs: 30,
        legacy_ssh_compatibility: bastion.legacy_ssh_compatibility,
        shell_login: Some(oxideterm_ssh::ShellLoginCredentials {
            username: connection.username.clone(),
            appliance_password: bastion_password.into_zeroizing(),
            password: target_password.into_zeroizing(),
        }),
        is_bastion: true,
        ..SshConfig::default()
    };

    let registry = SshConnectionRegistry::new(ConnectionPoolConfig::default());
    let mut handle = SshTransportClient::new(config)
        .connect_shell_with_registry(registry, ConnectionConsumer::Terminal("test".into()))
        .await
        .expect("the pooled bastion shell channel should open");

    let mut output = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    while std::time::Instant::now() < deadline {
        match handle.output_rx.try_recv() {
            Ok(bytes) => output.push_str(&String::from_utf8_lossy(&bytes)),
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
        if output.contains("root@") {
            break;
        }
    }

    println!("--- pooled bastion output ---\n{output}\n--- end ---");
    assert!(
        output.contains("[root@"),
        "the target shell should be reachable through the registry, got: {output}"
    );
}
