// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Drives a bastion connection through the real transport against a live host.
//!
//! The GUI cannot be scripted in every environment, so this exercises the same
//! path the application uses: build the config from the saved connection, open
//! a shell channel, and read what the appliance prints.
//!
//! The appliance allows one session at a time and keeps the previous one for
//! a while after it ends. A session that starts too soon gets a session that
//! prints the prompts but never answers them, so a test cannot tell a refused
//! session from a working one by its output alone. The tests therefore reopen
//! the session until the appliance answers, and they must run one at a time:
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

/// Reads the terminal output until it contains the marker.
///
/// The appliance answers the prompts only once it accepts the session, so a
/// session that the appliance refuses prints the prompts but never answers
/// them. The reply, not the prompt, decides whether the session works.
macro_rules! read_until {
    ($handle:expr, $marker:expr) => {{
        let mut output = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(40);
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

/// How many attempts to make before giving up.
const ATTEMPTS: usize = 6;

/// How long to wait between attempts.
const RETRY_DELAY: Duration = Duration::from_secs(15);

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

    // The appliance builds its login string from the profile's account, the
    // charset and the resource id the connection names.
    let login_string = bastion_login_string(
        &bastion.account,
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

    // The appliance reaches the target shell once its prompts are answered.
    // A session the appliance refuses prints the prompts but never answers
    // them, so the session is reopened until it does.
    let mut output = String::new();
    for attempt in 1..=ATTEMPTS {
        let client = SshTransportClient::new(config.clone());
        let mut handle = client
            .connect_shell()
            .await
            .expect("the bastion shell channel should open");
        output = read_until!(handle, "root@");
        if output.contains("[root@") {
            break;
        }
        drop(handle);
        println!("the appliance did not answer yet (attempt {attempt} of {ATTEMPTS})");
        tokio::time::sleep(RETRY_DELAY).await;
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

    // The menu mode sends only the account, so the appliance answers with its
    // own selection list instead of asking for an account.
    let login_string = bastion_login_string(
        &bastion.account,
        bastion.charset,
        &connection.host,
        BastionTransport::Ssh,
        BastionConnectionMode::Menu,
    );
    assert_eq!(login_string, bastion.account);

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

    let output = read_until!(handle, "Choice:");

    println!("--- menu output ---\n{output}\n--- end ---");
    assert!(
        output.contains("Choice:"),
        "the appliance should show its selection list, got: {output}"
    );
    assert!(
        !output.contains("Login:"),
        "the menu mode must not ask for an account, got: {output}"
    );
    // The menu session is still open at the prompt, so it holds the
    // appliance's only slot until the transport is released.
    drop(handle);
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
        &bastion.account,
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
    // The appliance refuses a session that starts before it released the
    // previous one, so the session is reopened until it answers.
    let mut output = String::new();
    for attempt in 1..=ATTEMPTS {
        let mut handle = SshTransportClient::new(config.clone())
            .connect_shell_with_registry(
                registry.clone(),
                ConnectionConsumer::Terminal("test".into()),
            )
            .await
            .expect("the pooled bastion shell channel should open");
        output = read_until!(handle, "root@");
        if output.contains("[root@") {
            break;
        }
        drop(handle);
        println!("the appliance did not answer yet (attempt {attempt} of {ATTEMPTS})");
        tokio::time::sleep(RETRY_DELAY).await;
    }

    println!("--- pooled bastion output ---\n{output}\n--- end ---");
    assert!(
        output.contains("[root@"),
        "the target shell should be reachable through the registry, got: {output}"
    );
}
