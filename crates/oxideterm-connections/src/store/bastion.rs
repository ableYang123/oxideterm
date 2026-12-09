// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

impl ConnectionStore {
    /// Bastion appliances that front other SSH targets.
    pub fn bastion_profiles(&self) -> &[BastionProfile] {
        &self.data.bastion_profiles
    }

    pub fn get_bastion_profile(&self, id: &str) -> Option<&BastionProfile> {
        self.data.bastion_profiles.iter().find(|profile| profile.id == id)
    }

    /// The appliance password, resolved from the OS keychain on demand.
    ///
    /// A runtime-only copy on the profile wins over the keychain, so a caller
    /// that already holds the secret never needs an OS credential round trip.
    pub fn get_bastion_password(&self, id: &str) -> Result<Option<SecretString>> {
        let Some(profile) = self.get_bastion_profile(id) else {
            return Ok(None);
        };
        if let Some(password) = profile.plaintext_password.clone() {
            return Ok(Some(password));
        }
        profile
            .password_keychain_id
            .as_deref()
            .map(|reference| self.keychain.get(reference))
            .transpose()
    }

    /// Arms the appliance with a runtime-only secret.
    ///
    /// The value never reaches the store file or the OS keychain, so a caller
    /// that already holds the secret can supply it without a credential round
    /// trip. The copy is dropped when the store is reloaded from disk.
    pub fn set_bastion_password_secret(
        &mut self,
        id: &str,
        password: SecretString,
    ) -> Result<bool> {
        let Some(profile) = self
            .data
            .bastion_profiles
            .iter_mut()
            .find(|profile| profile.id == id)
        else {
            return Ok(false);
        };
        profile.plaintext_password = Some(password);
        Ok(true)
    }

    pub fn mark_bastion_profile_used(&mut self, id: &str) -> Result<bool> {
        let Some(profile) = self.data.bastion_profiles.iter_mut().find(|p| p.id == id) else {
            return Ok(false);
        };
        let now = Utc::now();
        profile.last_used_at = Some(now);
        profile.updated_at = now;
        self.save()?;
        Ok(true)
    }

    pub fn upsert_bastion_profile(&mut self, request: SaveBastionProfileRequest) -> Result<BastionProfile> {
        let name = request.name.trim().to_owned();
        if name.is_empty() {
            bail!("bastion profile name is required");
        }
        let host = request.host.trim().to_owned();
        if host.is_empty() {
            bail!("bastion host is required");
        }
        let username = request.username.trim().to_owned();
        if username.is_empty() {
            bail!("bastion username is required");
        }
        if request.port == 0 {
            bail!("bastion port is required");
        }
        if request.clear_password && request.password.is_some() {
            bail!("cannot replace and clear the bastion password together");
        }
        if request
            .password
            .as_ref()
            .is_some_and(|password| password.expose_secret().contains(['\r', '\n', '\0']))
        {
            bail!("invalid bastion password characters");
        }

        let id = request.id.unwrap_or_else(|| Uuid::new_v4().to_string());
        let existing = self.get_bastion_profile(&id).cloned();
        let now = Utc::now();
        let old_reference = existing.as_ref().and_then(|old| old.password_keychain_id.clone());
        let mut profile = BastionProfile {
            id: id.clone(),
            name,
            host,
            port: request.port,
            username,
            login_prefix: request
                .login_prefix
                .as_deref()
                .map(str::trim)
                .filter(|prefix| !prefix.is_empty())
                .unwrap_or("BASTION_ACCOUNT")
                .to_string(),
            charset: request.charset.unwrap_or_default(),
            password_keychain_id: if request.clear_password {
                None
            } else {
                old_reference.clone()
            },
            plaintext_password: None,
            group: normalize_optional_group_name(request.group.as_deref())?,
            notes: normalize_optional_text(request.notes),
            icon: normalize_optional_text(request.icon),
            color: normalize_optional_text(request.color),
            icon_background_color: normalize_optional_text(request.icon_background_color),
            legacy_ssh_compatibility: request.legacy_ssh_compatibility,
            created_at: existing.as_ref().map_or(now, |old| old.created_at),
            updated_at: now,
            last_used_at: existing.as_ref().and_then(|old| old.last_used_at),
        };

        // Keep the secret in the OS keychain; the store file keeps only the reference.
        if let Some(password) = request.password {
            let reference = profile
                .password_keychain_id
                .get_or_insert_with(|| format!("bastion-{}", profile.id));
            self.keychain.store(reference, &password)?;
        }

        self.data.bastion_profiles.retain(|p| p.id != profile.id);
        self.data.bastion_profiles.push(profile.clone());
        self.data.bastion_tombstones.retain(|t| t.id != profile.id);
        if let Some(group) = &profile.group {
            self.ensure_group(group.clone())?;
        }
        self.save()?;
        if profile.password_keychain_id != old_reference
            && let Some(reference) = old_reference
        {
            self.delete_or_queue_connection_keychain_entry(reference)?;
        }
        Ok(profile)
    }

    pub fn delete_bastion_profile(&mut self, id: &str) -> Result<bool> {
        let Some(profile) = self.get_bastion_profile(id).cloned() else {
            return Ok(false);
        };
        self.data.bastion_profiles.retain(|p| p.id != id);
        self.data.bastion_tombstones.retain(|t| t.id != id);
        self.data.bastion_tombstones.push(DeletedConnectionTombstone {
            id: id.to_owned(),
            deleted_at: Utc::now(),
        });
        self.save()?;
        if let Some(reference) = profile.password_keychain_id {
            self.delete_or_queue_connection_keychain_entry(reference)?;
        }
        Ok(true)
    }

    /// Applies bastion profiles received from another device.
    ///
    /// The keychain reference is device-local, so an incoming profile keeps the
    /// credential that is already present on this device instead of adopting
    /// the reference recorded elsewhere.
    fn apply_bastion_profiles(
        &mut self,
        profiles: Vec<BastionProfile>,
        tombstones: Vec<DeletedConnectionTombstone>,
        strategy: SavedConnectionsConflictStrategy,
    ) -> Result<()> {        for tombstone in tombstones {
            self.data.bastion_profiles.retain(|p| p.id != tombstone.id);
            self.data
                .bastion_tombstones
                .push(DeletedConnectionTombstone {
                    id: tombstone.id,
                    deleted_at: tombstone.deleted_at,
                });
        }
        for mut incoming in profiles {
            let existing = self.get_bastion_profile(&incoming.id).cloned();
            // The keychain reference is device-local: keep the credential that
            // is already present here instead of adopting the remote reference.
            if incoming.password_keychain_id.is_some()
                && existing.as_ref().is_some_and(|old| old.password_keychain_id.is_some())
                && let Some(local) = existing.as_ref().and_then(|old| old.password_keychain_id.clone())
            {
                incoming.password_keychain_id = Some(local);
            }
            let should_apply = match existing.as_ref() {
                None => true,
                Some(old) => {
                    incoming.updated_at > old.updated_at
                        || strategy == SavedConnectionsConflictStrategy::Replace
                }
            };
            if !should_apply {
                continue;
            }
            if existing.is_none()
                && strategy == SavedConnectionsConflictStrategy::Skip
                && self
                    .data
                    .bastion_profiles
                    .iter()
                    .any(|profile| profile.name == incoming.name)
            {
                continue;
            }
            if let Some(existing) = existing.as_ref()
                && let Some(group) = existing.group.clone()
                && Some(&group) != incoming.group.as_ref()
                && !self.data.groups.contains(&group)
            {
                self.data.groups.push(group);
            }
            let incoming_id = incoming.id.clone();
            self.data.bastion_profiles.retain(|p| p.id != incoming_id);
            self.data.bastion_profiles.push(incoming);
            self.data.bastion_tombstones.retain(|t| t.id != incoming_id);
        }
        Ok(())
    }
}

/// Strips the device-local keychain reference before an export.
pub(crate) fn make_bastion_profile_portable(profile: &BastionProfile) -> BastionProfile {
    let mut portable = profile.clone();
    portable.password_keychain_id = None;
    portable.plaintext_password = None;
    portable
}
