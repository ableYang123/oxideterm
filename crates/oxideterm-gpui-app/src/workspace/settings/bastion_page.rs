use super::*;
use oxideterm_gpui_settings_view::bastion_page::BastionRequest;

impl WorkspaceApp {
    pub(super) fn handle_bastion_request(
        &mut self,
        request: BastionRequest,
        cx: &mut Context<Self>,
    ) {
        let outcome = self.settings_workspace.update(cx, |settings, cx| {
            settings.apply_bastion_request(request, &mut self.connection_store, &self.i18n, cx)
        });
        if outcome.close_select {
            self.close_settings_select();
        }
        if outcome.clear_ime_selection {
            self.clear_ime_selection();
        }
        if outcome.store_changed {
            self.queue_cloud_sync_dirty_refresh(cx);
        }
    }
}
