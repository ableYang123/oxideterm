use gpui::Context;
use oxideterm_connections::ConnectionStore;
use oxideterm_i18n::I18n;

use super::BastionRequest;
use crate::entity::SettingsWorkspaceEntity;

#[derive(Default)]
pub struct BastionOutcome {
    pub store_changed: bool,
    pub close_select: bool,
    pub clear_ime_selection: bool,
}

impl SettingsWorkspaceEntity {
    pub fn apply_bastion_request(
        &mut self,
        request: BastionRequest,
        store: &mut ConnectionStore,
        i18n: &I18n,
        cx: &mut Context<Self>,
    ) -> BastionOutcome {
        let mut outcome = BastionOutcome::default();
        match request {
            BastionRequest::BeginAdd => {
                self.begin_new_bastion_profile(cx);
                outcome.clear_ime_selection = true;
            }
            BastionRequest::Edit(id) => {
                if let Some(profile) = store.get_bastion_profile(&id).cloned() {
                    self.edit_bastion_profile(&profile, cx);
                    outcome.clear_ime_selection = true;
                }
            }
            BastionRequest::BeginDelete(id) => {
                self.bastion_pending_delete = Some(id);
                cx.notify();
            }
            BastionRequest::ConfirmDelete => {
                if let Some(id) = self.bastion_pending_delete.take() {
                    outcome.store_changed = self.delete_bastion_profile(&id, store, cx);
                }
            }
            BastionRequest::CancelDelete => {
                self.bastion_pending_delete = None;
                cx.notify();
            }
            BastionRequest::CancelEdit => {
                self.reset_bastion_draft(cx);
                outcome.clear_ime_selection = true;
            }
            BastionRequest::Save => {
                outcome.store_changed = self.save_bastion_profile(store, i18n, cx);
                outcome.clear_ime_selection = true;
            }
        }
        outcome
    }

    fn save_bastion_profile(
        &mut self,
        store: &mut ConnectionStore,
        i18n: &I18n,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(request) = self.take_bastion_save_request() else {
            let error = i18n.t("settings_view.bastion.invalid_profile");
            self.finish_bastion_save(Some(error), cx);
            return false;
        };
        match store.upsert_bastion_profile(request) {
            Ok(_) => {
                self.finish_bastion_save(None, cx);
                true
            }
            Err(error) => {
                let message = i18n
                    .t("settings_view.bastion.save_failed")
                    .replace("{{error}}", &error.to_string());
                self.finish_bastion_save(Some(message), cx);
                false
            }
        }
    }

    fn delete_bastion_profile(
        &mut self,
        id: &str,
        store: &mut ConnectionStore,
        cx: &mut Context<Self>,
    ) -> bool {
        match store.delete_bastion_profile(id) {
            Ok(true) => {
                if self.bastion_draft.profile_id.as_deref() == Some(id) {
                    self.reset_bastion_draft(cx);
                } else {
                    self.bastion_error = None;
                    cx.notify();
                }
                true
            }
            Ok(false) => {
                self.bastion_pending_delete = None;
                cx.notify();
                false
            }
            Err(error) => {
                self.bastion_error = Some(error.to_string());
                cx.notify();
                false
            }
        }
    }
}
