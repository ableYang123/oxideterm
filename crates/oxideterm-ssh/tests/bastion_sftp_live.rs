// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Drives the bastion file-transfer handshake against a live appliance.
//!
//! The transport acquires its SFTP session through the connection registry, so
//! this exercises the handshake itself against the same appliance the
//! application talks to.

use std::sync::Arc;
use std::time::Duration;

use oxideterm_connections::{
    BastionCharset, BastionTransport, ConnectionStore, bastion_login_string,
};
use oxideterm_sftp::bastion::{BastionSftpLogin, complete_bastion_sftp_login};
use russh::client::{AuthResult, Handler, KeyboardInteractiveAuthResponse};
use tokio::io::AsyncWriteExt;

struct Probe;

impl Handler for Probe {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

struct ProbeWriter(russh::ChannelStreamWriter<russh::client::Msg>);

impl russh_sftp::client::OwnedSftpWriter for ProbeWriter {
    async fn write_owned(&mut self, data: bytes::Bytes) -> std::io::Result<()> {
        self.0.write_bytes(data).await
    }

    async fn shutdown(&mut self) -> std::io::Result<()> {
        self.0.shutdown().await
    }
}

async fn authenticate(
    channel: &mut russh::client::Handle<Probe>,
    username: &str,
    password: &str,
) -> bool {
    match channel.authenticate_password(username, password).await {
        Ok(AuthResult::Success { .. }) => return true,
        Ok(AuthResult::Failure { .. }) | Err(_) => {}
    }
    let mut response = match channel
        .authenticate_keyboard_interactive_start(username, None::<String>)
        .await
    {
        Ok(response) => response,
        Err(_) => return false,
    };
    loop {
        match response {
            KeyboardInteractiveAuthResponse::Success => return true,
            KeyboardInteractiveAuthResponse::Failure { .. } => return false,
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let replies = prompts
                    .iter()
                    .map(|_| password.to_string())
                    .collect::<Vec<_>>();
                response = match channel
                    .authenticate_keyboard_interactive_respond(replies)
                    .await
                {
                    Ok(response) => response,
                    Err(_) => return false,
                };
            }
        }
    }
}

fn store_path() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_default();
    std::path::Path::new(&base)
        .join("OxideTerm")
        .join("connections.json")
}

#[tokio::test]
#[ignore = "requires a reachable bastion appliance"]
async fn a_bastion_file_transfer_reaches_the_target_filesystem() {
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
        BastionTransport::Sftp,
        connection.options.bastion_mode,
    );
    println!("login string = {login_string}");

    let config = Arc::new(russh::client::Config {
        preferred: russh::Preferred::legacy_compatibility(),
        inactivity_timeout: Some(Duration::from_secs(60)),
        ..Default::default()
    });
    let stream = tokio::net::TcpStream::connect((bastion.host.as_str(), bastion.port))
        .await
        .expect("tcp");
    let session = russh::client::connect_stream(config, stream, Probe);
    let mut channel = session.await.expect("ssh");
    assert!(
        authenticate(
            &mut channel,
            &login_string,
            &appliance_password(&bastion_password)
        )
        .await,
        "the appliance must accept the login string"
    );

    let subsystem = channel.channel_open_session().await.expect("channel");
    subsystem
        .request_subsystem(true, "sftp")
        .await
        .expect("sftp subsystem");
    let (reader, writer) = subsystem.into_stream().into_split();
    let session = russh_sftp::client::SftpSession::new_owned(reader, ProbeWriter(writer))
        .await
        .expect("sftp session");

    // Before the handshake the session serves the appliance's own tree.
    let before: Vec<String> = session
        .read_dir("/root")
        .await
        .expect("appliance tree")
        .map(|entry| entry.file_name())
        .collect();
    println!("appliance tree = {before:?}");

    complete_bastion_sftp_login(
        &session,
        &BastionSftpLogin {
            resource_id: connection.host.clone(),
            charset_directory: BastionCharset::Utf8.directory().to_string(),
            username: connection.username.clone(),
            password: target_password.into_zeroizing(),
        },
    )
    .await
    .expect("the handshake must complete");

    // After the handshake the session serves the target's filesystem.
    let after: Vec<String> = session
        .read_dir("/root")
        .await
        .expect("target tree")
        .map(|entry| entry.file_name())
        .collect();
    println!("target tree = {after:?}");
    assert!(
        after.iter().any(|name| name.starts_with('.')),
        "the session must serve the target's home, got: {after:?}"
    );

    // A real file must be readable and writable.
    let content = session
        .read("/root/.bashrc")
        .await
        .expect("read the target's file");
    assert!(!content.is_empty(), "the target's file must have content");

    let probe = "/root/oxideterm-bastion-sftp-probe.txt";
    let mut file = session.create(probe).await.expect("create");
    file.write_all(b"bastion file transfer")
        .await
        .expect("write");
    file.sync_all().await.expect("sync");
    file.close().await.expect("close");
    let round_trip = session.read(probe).await.expect("read back");
    assert_eq!(round_trip, b"bastion file transfer");
    session.remove_file(probe).await.expect("remove");
}

/// The appliance password as a plain string, for the raw authentication probe.
fn appliance_password(password: &oxideterm_connections::SecretString) -> String {
    password.expose_secret().to_string()
}
