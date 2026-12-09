// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Completes the file-transfer handshake a bastion appliance expects.
//!
//! A bastion appliance does not expose the target's filesystem directly. Its
//! SFTP subsystem serves a virtual tree of the resources it fronts, and the
//! caller has to hand over the target account before the session is rebound to
//! that target:
//!
//! ```text
//! /root/<charset>/[<id>] <address> (<remark>)/SFTP
//!     rename this file for username   -> renamed to the account
//!     rename this file for password   -> renamed to the secret
//!     login/Connect to target device   -> listing this rebinds the session
//! ```
//!
//! After the rebind the session serves the target's real filesystem, so the
//! directory names must be resolved at runtime: they carry the address and a
//! free-form remark, and only the bracketed resource id is predictable.

use std::time::Duration;

use russh_sftp::client::SftpSession as RusshSftpSession;

/// The placeholder the appliance uses for the target account.
const USERNAME_PLACEHOLDER: &str = "rename this file for username";

/// The placeholder the appliance uses for the target secret.
const PASSWORD_PLACEHOLDER: &str = "rename this file for password";

/// The marker directory that rebinds the session to the target.
const LOGIN_MARKER: &str = "login";

/// How long the session may take to switch to the target's filesystem.
const REBIND_TIMEOUT: Duration = Duration::from_secs(20);

/// How often the session is polled while it switches.
const REBIND_POLL_INTERVAL: Duration = Duration::from_millis(200);

/// Why a bastion file-transfer handshake failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BastionSftpError {
    /// The resource does not exist on the appliance.
    ResourceNotFound,
    /// The appliance did not offer the expected login placeholders.
    LoginPlaceholdersMissing,
    /// The appliance did not switch to the target's filesystem.
    RebindFailed,
    /// The appliance rejected the rename that carries the credentials.
    RenameRejected,
}

/// The credentials the appliance asks for over its file-transfer channel.
#[derive(Clone, Eq, PartialEq)]
pub struct BastionSftpLogin {
    /// The resource id the connection names.
    pub resource_id: String,
    /// The character set directory the appliance serves.
    pub charset_directory: String,
    /// The target account.
    pub username: String,
    /// The target secret.
    pub password: zeroize::Zeroizing<String>,
}

impl std::fmt::Debug for BastionSftpLogin {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The secret must never reach a log line or a diagnostic dump.
        formatter
            .debug_struct("BastionSftpLogin")
            .field("resource_id", &self.resource_id)
            .field("charset_directory", &self.charset_directory)
            .field("username", &self.username)
            .field("password", &"[redacted]")
            .finish()
    }
}

/// Completes the handshake and leaves the session on the target's filesystem.
///
/// The secret is written into the appliance's own file name, so it must never
/// reach a log line or a diagnostic dump.
pub async fn complete_bastion_sftp_login(
    session: &RusshSftpSession,
    login: &BastionSftpLogin,
) -> Result<(), BastionSftpError> {
    let target_dir = locate_target_directory(session, &login.resource_id, &login.charset_directory)
        .await
        .ok_or(BastionSftpError::ResourceNotFound)?;

    // The placeholders must be present before they can carry the credentials.
    let names: Vec<String> = read_directory(session, &target_dir)
        .await
        .iter()
        .map(|entry| entry.file_name())
        .collect();
    if !names.iter().any(|name| name == USERNAME_PLACEHOLDER)
        || !names.iter().any(|name| name == PASSWORD_PLACEHOLDER)
    {
        return Err(BastionSftpError::LoginPlaceholdersMissing);
    }

    // Renaming the placeholders hands the credentials to the appliance.
    let username_path = format!("{target_dir}/{USERNAME_PLACEHOLDER}");
    let account_path = format!("{target_dir}/{}", login.username);
    session
        .rename(&username_path, &account_path)
        .await
        .map_err(|_| BastionSftpError::RenameRejected)?;
    let password_path = format!("{target_dir}/{PASSWORD_PLACEHOLDER}");
    let secret_path = format!("{target_dir}/{}", login.password.as_str());
    session
        .rename(&password_path, &secret_path)
        .await
        .map_err(|_| BastionSftpError::RenameRejected)?;

    // Listing the login marker switches the session to the target.
    let login_marker = format!("{target_dir}/{LOGIN_MARKER}");
    if read_directory(session, &login_marker).await.is_empty() {
        return Err(BastionSftpError::LoginPlaceholdersMissing);
    }

    wait_for_rebind(session).await
}

/// Confirms that the session now serves the target's filesystem.
async fn wait_for_rebind(session: &RusshSftpSession) -> Result<(), BastionSftpError> {
    let deadline = tokio::time::Instant::now() + REBIND_TIMEOUT;
    loop {
        // The appliance's own tree is rooted at "/root/<charset>"; the target's
        // home holds the account's dotfiles instead.
        let names: Vec<String> = read_directory(session, "/root")
            .await
            .iter()
            .map(|entry| entry.file_name())
            .collect();
        if names.iter().any(|name| name.starts_with('.')) {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(BastionSftpError::RebindFailed);
        }
        tokio::time::sleep(REBIND_POLL_INTERVAL).await;
    }
}

/// Finds the resource directory the appliance serves for the connection.
///
/// The directory name carries the address and a remark, so only the bracketed
/// resource id can be matched.
async fn locate_target_directory(
    session: &RusshSftpSession,
    resource_id: &str,
    charset_directory: &str,
) -> Option<String> {
    let roots = read_directory(session, "/root").await;
    for encoding in roots {
        let name = encoding.file_name();
        // The appliance serves one tree per character set.
        if !charset_directory.is_empty() && name != charset_directory {
            continue;
        }
        let hosts = read_directory(session, &format!("/root/{name}")).await;
        for host in hosts {
            let host_name = host.file_name();
            if !resource_matches(&host_name, resource_id) {
                continue;
            }
            // The transfer directory is named after the resource directory.
            let candidate = format!("/root/{name}/{host_name}/SFTP");
            if !read_directory(session, &candidate).await.is_empty() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Whether a resource directory name belongs to the requested resource id.
fn resource_matches(directory_name: &str, resource_id: &str) -> bool {
    let resource_id = resource_id.trim();
    if resource_id.is_empty() {
        return false;
    }
    directory_name
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .is_some_and(|(id, _)| id.trim() == resource_id)
}

/// Reads a directory, treating a failure as an empty listing.
async fn read_directory(
    session: &RusshSftpSession,
    path: &str,
) -> Vec<russh_sftp::client::fs::DirEntry> {
    match session.read_dir(path).await {
        Ok(entries) => entries.collect(),
        Err(_) => Vec::new(),
    }
}
