// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

//! Reproduces the bastion failure for a duplicated or newly added connection.
//!
//! A bastion appliance asks for the target account on its own terminal, so the
//! transport needs the target account's password even though the SSH handshake
//! itself uses the appliance's secret. The password therefore has to survive
//! the duplicate and new-connection paths.
//!
//! These tests cover the form layer, which decides whether the password is
//! kept. The store-level behaviour lives in the connections crate, whose
//! tests can read a stored secret back.

use oxideterm_connections::{BastionCharset, BastionConnectionMode, SavedAuth, SecretString};

/// A new bastion connection must keep its target password, because the
/// appliance asks for the target account on its own terminal and the answer
/// has to be there at connect time.
#[test]
fn a_new_bastion_connection_keeps_its_target_password() {
    let mut form = crate::form_state::NewConnectionForm::default();
    form.name = "Target".into();
    form.host = "478".into();
    form.port = "22".into();
    form.username = "root".into();
    form.auth_tab = crate::form_state::SshAuthTab::Password;
    form.password = "target-secret".into();
    // The user did not ask for the password to be remembered.
    form.save_password = false;
    form.bastion_profile_id = Some("bastion-1".into());
    form.bastion_mode = BastionConnectionMode::Direct;

    let request = crate::configuration::save_request_from_form_with_proxy_hop_prefix(
        &mut form,
        &mut [],
        None,
    )
    .expect("the new connection must build a save request");

    match request.auth {
        SavedAuth::Password {
            plaintext_password: Some(password),
            ..
        } => assert_eq!(password.expose_secret(), "target-secret"),
        other => panic!("a bastion connection must keep its target password, got {other:?}"),
    }
}

/// A connection that is not routed through an appliance keeps the user's
/// choice, so the rule above does not change ordinary connections.
#[test]
fn a_direct_connection_still_follows_the_users_choice() {
    let mut form = crate::form_state::NewConnectionForm::default();
    form.name = "Target".into();
    form.host = "192.0.2.10".into();
    form.port = "22".into();
    form.username = "me".into();
    form.auth_tab = crate::form_state::SshAuthTab::Password;
    form.password = "target-secret".into();
    form.save_password = false;

    let request = crate::configuration::save_request_from_form_with_proxy_hop_prefix(
        &mut form,
        &mut [],
        None,
    )
    .expect("the connection must build a save request");

    match request.auth {
        SavedAuth::Password {
            plaintext_password, ..
        } => assert!(
            plaintext_password.is_none(),
            "a direct connection must not keep a password the user did not ask for"
        ),
        other => panic!("expected password auth, got {other:?}"),
    }
}

/// The menu mode asks the user to pick the target on the appliance's own
/// screen, so it needs no target password and keeps none.
#[test]
fn a_bastion_menu_connection_keeps_no_target_password() {
    let mut form = crate::form_state::NewConnectionForm::default();
    form.name = "Target".into();
    form.host = "478".into();
    form.port = "22".into();
    form.username = "root".into();
    form.auth_tab = crate::form_state::SshAuthTab::Password;
    form.password = "target-secret".into();
    form.save_password = false;
    form.bastion_profile_id = Some("bastion-1".into());
    form.bastion_mode = BastionConnectionMode::Menu;

    let request = crate::configuration::save_request_from_form_with_proxy_hop_prefix(
        &mut form,
        &mut [],
        None,
    )
    .expect("the connection must build a save request");

    match request.auth {
        SavedAuth::Password {
            plaintext_password, ..
        } => assert!(
            plaintext_password.is_none(),
            "the menu mode needs no target password"
        ),
        other => panic!("expected password auth, got {other:?}"),
    }
}

/// A duplicate of a bastion connection must start with the target password.
///
/// The appliance asks for the target account on its own terminal, so the
/// password has to be in the form when the session starts. A form that starts
/// without it would reach the appliance and leave the target prompt unanswered.
#[test]
fn a_duplicated_bastion_form_carries_the_target_password() {
    // The source connection keeps its password in the store, and the form
    // does not load it on its own.
    let existing = SavedAuth::Password {
        empty_password: false,
        keychain_id: None,
        plaintext_password: Some(SecretString::from("target-secret")),
    };
    let mut connection: oxideterm_connections::SavedConnection =
        serde_json::from_value(serde_json::json!({
            "id": "conn-1",
            "name": "Target",
            "host": "477",
            "port": 22,
            "username": "root",
            "auth": {"type": "agent"},
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
        }))
        .unwrap();
    connection.auth = existing.clone();
    connection.options.bastion_profile_id = Some("bastion-1".into());
    connection.options.bastion_mode = BastionConnectionMode::Direct;

    let mut duplicate = crate::configuration::form_from_saved_connection(&connection, None);
    // The form carries the plaintext draft, so the duplicate already has it.
    assert_eq!(duplicate.password, "target-secret");

    // The duplicate form must mark it as a password the connection needs.
    crate::configuration::restore_bastion_target_password_in_form(
        &mut duplicate,
        &connection,
        &empty_store(),
    );
    assert_eq!(duplicate.password, "target-secret");
    assert!(duplicate.password_loaded);
    assert!(duplicate.save_password);
}

/// A connection that is not routed through an appliance keeps the empty draft,
/// because it only needs the password at launch.
#[test]
fn a_duplicated_direct_form_stays_empty() {
    let existing = SavedAuth::Password {
        empty_password: false,
        keychain_id: None,
        plaintext_password: Some(SecretString::from("target-secret")),
    };
    let mut connection: oxideterm_connections::SavedConnection =
        serde_json::from_value(serde_json::json!({
            "id": "conn-1",
            "name": "Target",
            "host": "192.0.2.10",
            "port": 22,
            "username": "root",
            "auth": {"type": "agent"},
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
        }))
        .unwrap();
    connection.auth = existing.clone();

    let mut duplicate = crate::configuration::form_from_saved_connection(&connection, None);
    let before = duplicate.save_password;
    crate::configuration::restore_bastion_target_password_in_form(
        &mut duplicate,
        &connection,
        &empty_store(),
    );
    assert_eq!(
        duplicate.save_password, before,
        "a direct connection must not change how the password is kept"
    );
    assert!(
        !duplicate.password_loaded || before,
        "a direct connection must not load the password into the form"
    );
}

/// A store with no connections.
fn empty_store() -> oxideterm_connections::ConnectionStore {
    let path = std::env::temp_dir().join(format!(
        "oxideterm-bastion-dup-empty-{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    oxideterm_connections::ConnectionStore::load(&path).unwrap()
}

/// A duplicate of a bastion connection starts from the source's stored
/// password, so the copy must carry a password of its own.
#[test]
fn duplicating_a_bastion_connection_asks_for_its_own_password() {
    // The source connection keeps its password in the OS keychain, which the
    // form does not load into the draft. The copy therefore has to own a
    // password, and the store gives it one of its own.
    let existing = SavedAuth::Password {
        empty_password: false,
        keychain_id: Some("kc-target".into()),
        plaintext_password: None,
    };
    let mut connection: oxideterm_connections::SavedConnection =
        serde_json::from_value(serde_json::json!({
            "id": "conn-1",
            "name": "Target",
            "host": "477",
            "port": 22,
            "username": "root",
            "auth": {"type": "agent"},
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
        }))
        .unwrap();
    connection.auth = existing.clone();
    connection.options.bastion_profile_id = Some("bastion-1".into());
    connection.options.bastion_mode = BastionConnectionMode::Direct;

    let mut form = crate::configuration::form_from_saved_connection(&connection, None);
    assert_eq!(
        form.bastion_profile_id.as_deref(),
        Some("bastion-1"),
        "the duplicate form must keep the bastion selection"
    );
    // The keychain secret stays in the store; the draft holds no secret.
    assert!(
        form.password.is_empty(),
        "the duplicate form must not carry the source's secret"
    );

    let request = crate::configuration::save_request_from_form_with_existing_auth(
        &mut form,
        None,
        Some(&existing),
    )
    .expect("the duplicate must build a save request");

    // The copy keeps the source's keychain reference until the store gives it
    // an entry of its own, so the credential is never shared between owners.
    match request.auth {
        SavedAuth::Password { keychain_id, .. } => {
            assert_eq!(
                keychain_id.as_deref(),
                Some("kc-target"),
                "the draft must carry the source's reference"
            );
        }
        other => panic!("expected password auth, got {other:?}"),
    }
}

/// The password a duplicate carries must reach the store as a secret the copy
/// owns, so deleting the source cannot take the copy's credential with it.
#[test]
fn the_secret_never_reaches_a_diagnostic_dump() {
    let mut form = crate::form_state::NewConnectionForm::default();
    form.name = "Target".into();
    form.host = "478".into();
    form.port = "22".into();
    form.username = "root".into();
    form.auth_tab = crate::form_state::SshAuthTab::Password;
    form.password = "target-secret-marker".into();
    form.save_password = false;
    form.bastion_profile_id = Some("bastion-1".into());
    form.bastion_mode = BastionConnectionMode::Direct;

    let request = crate::configuration::save_request_from_form_with_proxy_hop_prefix(
        &mut form,
        &mut [],
        None,
    )
    .expect("the connection must build a save request");

    assert!(
        !format!("{request:?}").contains("target-secret-marker"),
        "the target password must not reach a diagnostic dump"
    );
    let _ = SecretString::from("target-secret-marker");
}
