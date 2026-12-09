use oxideterm_connections::{
    BastionCharset, BastionProfile, SaveBastionProfileRequest, SecretString,
};

use super::*;

/// Editable bastion host state with a zeroizing secret owner.
pub struct BastionDraft {
    pub profile_id: Option<String>,
    pub name: String,
    pub host: String,
    pub port: String,
    pub username: String,
    /// Login-string prefix the appliance builds its session string from.
    pub login_prefix: String,
    /// Character set segment of the login string.
    pub charset: BastionCharset,
    pub password: Zeroizing<String>,
    pub group: String,
    pub notes: String,
    pub legacy_ssh_compatibility: bool,
    pub clear_password: bool,
    /// The edited profile already owns an OS keychain entry.
    pub has_stored_password: bool,
}

impl Default for BastionDraft {
    fn default() -> Self {
        Self {
            profile_id: None,
            name: String::new(),
            host: String::new(),
            port: "22".to_string(),
            username: String::new(),
            login_prefix: "BASTION_ACCOUNT".to_string(),
            charset: BastionCharset::Utf8,
            password: Zeroizing::new(String::new()),
            group: String::new(),
            notes: String::new(),
            legacy_ssh_compatibility: false,
            clear_password: false,
            has_stored_password: false,
        }
    }
}

/// Read-only projection of the bastion host editor.
pub struct BastionSnapshot {
    pub profile_id: Option<String>,
    pub name: String,
    pub host: String,
    pub port: String,
    pub username: String,
    pub login_prefix: String,
    pub charset: BastionCharset,
    pub group: String,
    pub notes: String,
    pub legacy_ssh_compatibility: bool,
    pub clear_password: bool,
    pub has_stored_password: bool,
    pub error: Option<String>,
}

impl SettingsWorkspaceEntity {
    pub fn bastion_snapshot(&self) -> BastionSnapshot {
        BastionSnapshot {
            profile_id: self.bastion_draft.profile_id.clone(),
            name: self.bastion_draft.name.clone(),
            host: self.bastion_draft.host.clone(),
            port: self.bastion_draft.port.clone(),
            username: self.bastion_draft.username.clone(),
            login_prefix: self.bastion_draft.login_prefix.clone(),
            charset: self.bastion_draft.charset,
            group: self.bastion_draft.group.clone(),
            notes: self.bastion_draft.notes.clone(),
            legacy_ssh_compatibility: self.bastion_draft.legacy_ssh_compatibility,
            clear_password: self.bastion_draft.clear_password,
            has_stored_password: self.bastion_draft.has_stored_password,
            error: self.bastion_error.clone(),
        }
    }

    pub fn bastion_editor_open(&self) -> bool {
        self.bastion_editor_open
    }

    pub fn begin_new_bastion_profile(&mut self, cx: &mut Context<Self>) {
        self.reset_bastion_draft_state();
        self.bastion_editor_open = true;
        self.settings_focused_input = Some(SettingsInput::BastionName);
        cx.notify();
    }

    pub fn edit_bastion_profile(&mut self, profile: &BastionProfile, cx: &mut Context<Self>) {
        self.reset_bastion_draft_state();
        self.bastion_draft.profile_id = Some(profile.id.clone());
        self.bastion_draft.name = profile.name.clone();
        self.bastion_draft.host = profile.host.clone();
        self.bastion_draft.port = profile.port.to_string();
        self.bastion_draft.username = profile.username.clone();
        self.bastion_draft.login_prefix = profile.login_prefix.clone();
        self.bastion_draft.charset = profile.charset;
        self.bastion_draft.group = profile.group.clone().unwrap_or_default();
        self.bastion_draft.notes = profile.notes.clone().unwrap_or_default();
        self.bastion_draft.legacy_ssh_compatibility = profile.legacy_ssh_compatibility;
        self.bastion_draft.has_stored_password = profile.password_keychain_id.is_some();
        self.bastion_editor_open = true;
        self.settings_focused_input = Some(SettingsInput::BastionName);
        cx.notify();
    }

    pub fn reset_bastion_draft(&mut self, cx: &mut Context<Self>) {
        self.reset_bastion_draft_state();
        cx.notify();
    }

    pub fn toggle_bastion_legacy_compatibility(&mut self, cx: &mut Context<Self>) {
        self.bastion_draft.legacy_ssh_compatibility = !self.bastion_draft.legacy_ssh_compatibility;
        self.bastion_error = None;
        cx.notify();
    }

    pub fn toggle_bastion_charset(&mut self, cx: &mut Context<Self>) {
        self.bastion_draft.charset = match self.bastion_draft.charset {
            BastionCharset::Utf8 => BastionCharset::Gbk,
            BastionCharset::Gbk => BastionCharset::Utf8,
        };
        self.bastion_error = None;
        cx.notify();
    }

    pub fn toggle_bastion_clear_password(&mut self, cx: &mut Context<Self>) {
        self.bastion_draft.clear_password = !self.bastion_draft.clear_password;
        if self.bastion_draft.clear_password {
            // The store rejects a request that replaces and clears the secret at
            // the same time, so the typed buffer is dropped with the toggle.
            self.bastion_draft.password.zeroize();
        }
        self.bastion_error = None;
        cx.notify();
    }

    /// Builds the store request for the current draft.
    ///
    /// The typed secret is moved into the request so a failed save cannot keep
    /// a second credential copy inside the Entity.
    pub fn take_bastion_save_request(&mut self) -> Option<SaveBastionProfileRequest> {
        let name = self.bastion_draft.name.trim().to_string();
        let host = self.bastion_draft.host.trim().to_string();
        let username = self.bastion_draft.username.trim().to_string();
        let port = self.bastion_draft.port.trim().parse::<u16>().unwrap_or(0);
        if name.is_empty() || host.is_empty() || username.is_empty() || port == 0 {
            return None;
        }
        let clear_password = self.bastion_draft.clear_password;
        let password = if clear_password {
            None
        } else if self.bastion_draft.password.is_empty() {
            None
        } else {
            let secret = std::mem::replace(
                &mut self.bastion_draft.password,
                zeroize::Zeroizing::new(String::new()),
            );
            Some(SecretString::from(secret))
        };
        let group = optional_trimmed_bastion_value(&self.bastion_draft.group);
        let notes = optional_trimmed_bastion_value(&self.bastion_draft.notes);
        self.settings_focused_input = None;
        Some(SaveBastionProfileRequest {
            id: self.bastion_draft.profile_id.clone(),
            name,
            host,
            port,
            username,
            password,
            clear_password,
            group,
            notes,
            icon: None,
            color: None,
            icon_background_color: None,
            legacy_ssh_compatibility: self.bastion_draft.legacy_ssh_compatibility,
            login_prefix: Some(self.bastion_draft.login_prefix.clone()),
            charset: Some(self.bastion_draft.charset),
        })
    }

    pub fn finish_bastion_save(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        if let Some(error) = error {
            self.bastion_error = Some(error);
        } else {
            self.reset_bastion_draft_state();
        }
        cx.notify();
    }

    fn reset_bastion_draft_state(&mut self) {
        self.bastion_draft = BastionDraft::default();
        self.bastion_error = None;
        self.bastion_editor_open = false;
        if self.settings_focused_input.is_some_and(is_bastion_input) {
            self.settings_focused_input = None;
        }
    }
}

pub fn is_bastion_input(input: SettingsInput) -> bool {
    matches!(
        input,
        SettingsInput::BastionName
            | SettingsInput::BastionHost
            | SettingsInput::BastionPort
            | SettingsInput::BastionUsername
            | SettingsInput::BastionLoginPrefix
            | SettingsInput::BastionCharset
            | SettingsInput::BastionPassword
            | SettingsInput::BastionGroup
            | SettingsInput::BastionNotes
    )
}

fn optional_trimmed_bastion_value(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}
