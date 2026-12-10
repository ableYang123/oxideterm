use crate::{
    SettingsInput,
    components::SettingsControls,
    entity::{BastionSnapshot, SettingsWorkspaceEntity},
    surface::nav::render_icon,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, MouseButton, MouseDownEvent, ScrollHandle, Window, div,
    prelude::*, px, rgb, rgba,
};
use oxideterm_connections::{BastionCharset, BastionProfile, ConnectionStore};
use oxideterm_gpui_ui::{
    button::{
        ButtonOptions, ButtonRadius, ButtonSize, ButtonVariant, ToolbarButtonOptions,
        toolbar_button,
    },
    checkbox::checkbox,
    form_field,
    scroll::ScrollableElement,
    text_input::TextInputContentAlign,
};
use std::{ops::Deref, rc::Rc};

mod actions;
pub use actions::BastionOutcome;

const BASTION_FORM_FIELD_MIN_WIDTH: f32 = 260.0; // Keep paired fields readable before the form wraps to one column.
const BASTION_LIST_MAX_HEIGHT: f32 = 360.0;

#[derive(Clone)]
pub enum BastionRequest {
    BeginAdd,
    Edit(String),
    BeginDelete(String),
    ConfirmDelete,
    CancelDelete,
    CancelEdit,
    Save,
}

pub struct BastionPage<'a> {
    pub controls: SettingsControls<'a>,
    pub state: &'a Entity<SettingsWorkspaceEntity>,
    pub store: &'a ConnectionStore,
    pub scroll: &'a dyn Fn(&str) -> ScrollHandle,
    pub dispatch: Rc<dyn Fn(BastionRequest, &mut App)>,
}

impl<'a> Deref for BastionPage<'a> {
    type Target = SettingsControls<'a>;

    fn deref(&self) -> &Self::Target {
        &self.controls
    }
}

impl BastionPage<'_> {
    pub fn section(
        &self,
        section: oxideterm_settings_model::SettingsSectionId,
        cx: &App,
    ) -> AnyElement {
        use oxideterm_settings_model::SettingsSectionId::*;
        match section {
            ConnectionsBastion => self.bastion(cx),
            _ => div().into_any_element(),
        }
    }

    fn press(
        &self,
        request: BastionRequest,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + use<> {
        let dispatch = self.dispatch.clone();
        move |_, _, cx| {
            dispatch(request.clone(), cx);
            cx.stop_propagation();
        }
    }

    fn select<F>(&self, update: F) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + use<F>
    where
        F: Fn(&mut SettingsWorkspaceEntity, &mut Context<SettingsWorkspaceEntity>) + 'static,
    {
        let state = self.state.downgrade();
        move |_, _, cx| {
            let _ = state.update(cx, |state, cx| update(state, cx));
            cx.stop_propagation();
        }
    }

    fn settings_bastion_button(
        &self,
        label_key: &'static str,
        icon: &'static str,
        danger: bool,
        press: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        toolbar_button(
            self.tokens,
            self.i18n.t(label_key),
            Some(render_icon(icon, 14.0, rgb(self.tokens.ui.text))),
            ToolbarButtonOptions {
                button: ButtonOptions {
                    variant: if danger {
                        ButtonVariant::Destructive
                    } else {
                        ButtonVariant::Outline
                    },
                    size: ButtonSize::Sm,
                    radius: ButtonRadius::Md,
                    ..ButtonOptions::default()
                },
                font_size: Some(self.tokens.metrics.ui_text_sm),
                ..ToolbarButtonOptions::default()
            },
        )
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            press(event, window, cx);
            cx.stop_propagation();
        })
    }

    pub fn bastion(&self, cx: &App) -> AnyElement {
        let theme = self.tokens.ui;
        let (editor_open, pending_delete, snapshot) = {
            let settings = self.state.read(cx);
            (
                settings.bastion_editor_open(),
                settings.bastion_pending_delete.clone(),
                settings.bastion_snapshot(),
            )
        };
        let body = div()
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(self.settings_bastion_profile_list(pending_delete.as_deref(), cx))
            .when(editor_open, |panel| {
                panel.child(self.settings_bastion_form(&snapshot, cx))
            });

        self.settings_card_with_header(
            "settings_view.bastion.title",
            "settings_view.bastion.description",
            Some(render_icon("lucide/server.svg", 16.0, rgb(theme.text_muted)).into_any_element()),
            Some(
                self.settings_bastion_button(
                    "settings_view.bastion.add",
                    "lucide/plus.svg",
                    false,
                    self.press(BastionRequest::BeginAdd),
                )
                .into_any_element(),
            ),
            vec![body.into_any_element()],
        )
    }

    fn settings_bastion_profile_list(&self, pending_delete: Option<&str>, cx: &App) -> AnyElement {
        let theme = self.tokens.ui;
        let profiles = self.store.bastion_profiles();
        if profiles.is_empty() {
            return div()
                .py(px(4.0))
                .text_size(px(self.tokens.metrics.ui_text_xs))
                .text_color(rgb(theme.text_muted))
                .child(self.i18n.t("settings_view.bastion.empty"))
                .into_any_element();
        }

        let scroll = (self.scroll)("settings-bastion-list-scroll");
        let mut list = div().w_full().min_w(px(0.0)).flex().flex_col();
        for (index, profile) in profiles.iter().enumerate() {
            if index != 0 {
                list = list.child(self.card_separator());
            }
            list = list.child(self.settings_bastion_profile_row(profile, pending_delete, cx));
        }
        div()
            .id("settings-bastion-list")
            .relative()
            .w_full()
            .max_h(px(BASTION_LIST_MAX_HEIGHT))
            .child(
                div()
                    .id("settings-bastion-list-scroll")
                    .w_full()
                    .max_h(px(BASTION_LIST_MAX_HEIGHT))
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .chain_vertical_scroll(&scroll)
                    .child(list),
            )
            .vertical_scrollbar(&scroll)
            .into_any_element()
    }

    fn settings_bastion_profile_row(
        &self,
        profile: &BastionProfile,
        pending_delete: Option<&str>,
        _cx: &App,
    ) -> AnyElement {
        let theme = self.tokens.ui;
        let confirming = pending_delete == Some(profile.id.as_str());
        let mut actions = div().flex().flex_wrap().items_center().gap(px(8.0));
        if confirming {
            actions = actions
                .child(self.settings_bastion_button(
                    "settings_view.bastion.cancel",
                    "lucide/x.svg",
                    false,
                    self.press(BastionRequest::CancelDelete),
                ))
                .child(self.settings_bastion_button(
                    "settings_view.bastion.confirm_delete",
                    "lucide/trash-2.svg",
                    true,
                    self.press(BastionRequest::ConfirmDelete),
                ));
        } else {
            actions = actions
                .child(self.settings_bastion_button(
                    "settings_view.bastion.edit",
                    "lucide/pencil.svg",
                    false,
                    self.press(BastionRequest::Edit(profile.id.clone())),
                ))
                .child(self.settings_bastion_button(
                    "settings_view.bastion.delete",
                    "lucide/trash-2.svg",
                    false,
                    self.press(BastionRequest::BeginDelete(profile.id.clone())),
                ));
        }

        let mut row = div()
            .w_full()
            .min_w(px(0.0))
            .py(px(10.0))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .min_w(px(0.0))
                    .flex_1()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(self.tokens.metrics.ui_text_sm))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(theme.text))
                            .child(profile.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(self.tokens.metrics.ui_text_xs))
                            .text_color(rgb(theme.text_muted))
                            .child(format!(
                                "{}@{}:{}",
                                profile.account, profile.host, profile.port
                            )),
                    ),
            );
        if confirming {
            row = row.child(
                div()
                    .text_size(px(self.tokens.metrics.ui_text_xs))
                    .text_color(rgb(theme.warning))
                    .child(
                        self.i18n
                            .t("settings_view.bastion.confirm_delete_hint")
                            .replace("{{name}}", &profile.name),
                    ),
            );
        }
        row.child(actions).into_any_element()
    }

    fn settings_bastion_form(&self, snapshot: &BastionSnapshot, cx: &App) -> AnyElement {
        let theme = self.tokens.ui;
        let editing = snapshot.profile_id.is_some();
        let field_slot = |field: AnyElement| {
            div()
                .min_w(px(0.0))
                .flex_1()
                .flex_basis(px(BASTION_FORM_FIELD_MIN_WIDTH))
                .child(field)
        };
        div()
            .w_full()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .border_t_1()
            .border_color(rgba((theme.border << 8) | 0x80))
            .pt(px(14.0))
            .child(
                div()
                    .text_size(px(self.tokens.metrics.ui_text_sm))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(rgb(theme.text_heading))
                    .child(self.i18n.t(if editing {
                        "settings_view.bastion.edit_title"
                    } else {
                        "settings_view.bastion.add_title"
                    })),
            )
            // The paired fields use flexible slots so wide settings surfaces do
            // not leave an oversized empty panel while narrow ones wrap cleanly.
            .child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .flex()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(field_slot(self.settings_bastion_text_field(
                        "settings_view.bastion.name",
                        SettingsInput::BastionName,
                        &snapshot.name,
                        self.i18n.t("settings_view.bastion.name_placeholder"),
                        false,
                        cx,
                    )))
                    .child(field_slot(self.settings_bastion_text_field(
                        "settings_view.bastion.host",
                        SettingsInput::BastionHost,
                        &snapshot.host,
                        self.i18n.t("settings_view.bastion.host_placeholder"),
                        false,
                        cx,
                    )))
                    .child(field_slot(self.settings_bastion_text_field(
                        "settings_view.bastion.port",
                        SettingsInput::BastionPort,
                        &snapshot.port,
                        self.i18n.t("settings_view.bastion.port_placeholder"),
                        false,
                        cx,
                    )))
                    .child(field_slot(self.settings_bastion_text_field(
                        "settings_view.bastion.account",
                        SettingsInput::BastionAccount,
                        &snapshot.account,
                        self.i18n.t("settings_view.bastion.account_placeholder"),
                        false,
                        cx,
                    )))
                    .child(field_slot(
                        self.settings_bastion_charset_field(snapshot.charset),
                    )),
            )
            .child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .flex()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(field_slot(self.settings_bastion_text_field(
                        "settings_view.bastion.password",
                        SettingsInput::BastionPassword,
                        "",
                        if snapshot.has_stored_password {
                            self.i18n
                                .t("settings_view.bastion.password_keep_placeholder")
                        } else {
                            self.i18n.t("settings_view.bastion.password_placeholder")
                        },
                        true,
                        cx,
                    )))
                    .child(field_slot(self.settings_bastion_text_field(
                        "settings_view.bastion.group",
                        SettingsInput::BastionGroup,
                        &snapshot.group,
                        self.i18n.t("settings_view.bastion.group_placeholder"),
                        false,
                        cx,
                    ))),
            )
            .child(self.settings_bastion_text_field(
                "settings_view.bastion.notes",
                SettingsInput::BastionNotes,
                &snapshot.notes,
                self.i18n.t("settings_view.bastion.notes_placeholder"),
                false,
                cx,
            ))
            .when(snapshot.has_stored_password, |panel| {
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            self.select(SettingsWorkspaceEntity::toggle_bastion_clear_password),
                        )
                        .child(checkbox(
                            &self.tokens,
                            "bastion-clear-password",
                            String::new(),
                            snapshot.clear_password,
                        ))
                        .child(
                            div()
                                .text_size(px(self.tokens.metrics.ui_text_sm))
                                .text_color(rgb(theme.text))
                                .child(self.i18n.t("settings_view.bastion.clear_password")),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        self.select(SettingsWorkspaceEntity::toggle_bastion_legacy_compatibility),
                    )
                    .child(checkbox(
                        &self.tokens,
                        "bastion-legacy-ssh",
                        String::new(),
                        snapshot.legacy_ssh_compatibility,
                    ))
                    .child(
                        div()
                            .text_size(px(self.tokens.metrics.ui_text_sm))
                            .text_color(rgb(theme.text))
                            .child(
                                self.i18n
                                    .t("settings_view.bastion.legacy_ssh_compatibility"),
                            ),
                    ),
            )
            .child(
                self.settings_bastion_hint(
                    self.i18n
                        .t("settings_view.bastion.legacy_ssh_compatibility_hint"),
                ),
            )
            .when_some(snapshot.error.clone(), |panel, error| {
                panel.child(
                    div()
                        .text_size(px(self.tokens.metrics.ui_text_xs))
                        .text_color(rgb(theme.error))
                        .child(error),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.0))
                    .when(editing, |row| {
                        row.child(self.settings_bastion_button(
                            "settings_view.bastion.cancel",
                            "lucide/x.svg",
                            false,
                            self.press(BastionRequest::CancelEdit),
                        ))
                    })
                    .child(self.settings_bastion_button(
                        "settings_view.bastion.save",
                        "lucide/save.svg",
                        false,
                        self.press(BastionRequest::Save),
                    )),
            )
            .into_any_element()
    }

    fn settings_bastion_text_field(
        &self,
        label_key: &'static str,
        input: SettingsInput,
        value: impl AsRef<str>,
        placeholder: String,
        secret: bool,
        cx: &App,
    ) -> AnyElement {
        form_field(
            &self.tokens,
            self.i18n.t(label_key),
            if secret {
                // Entity-owned secret controls borrow their live value in the shared
                // input renderer so frame snapshots never duplicate credentials.
                self.field(
                    input,
                    value.as_ref(),
                    placeholder,
                    None,
                    TextInputContentAlign::Start,
                    true,
                    cx,
                )
            } else {
                self.settings_text_input_control_fill(input, value, placeholder, cx)
            },
        )
    }

    /// The charset segment of the login string.
    ///
    /// The appliance accepts UTF-8 and GBK, so the two options are offered as
    /// one switch instead of a free-text field.
    fn settings_bastion_charset_field(&self, charset: BastionCharset) -> AnyElement {
        let theme = self.tokens.ui;
        let mut choices = div().flex().flex_row().gap(px(6.0));
        for option in [BastionCharset::Utf8, BastionCharset::Gbk] {
            let selected = option == charset;
            choices = choices.child(
                div()
                    .id("settings-bastion-charset")
                    .debug_selector(|| "settings-bastion-charset".to_string())
                    .cursor_pointer()
                    .rounded(px(self.tokens.radii.sm))
                    .border_1()
                    .border_color(rgba(if selected {
                        (theme.accent << 8) | 0xff
                    } else {
                        (theme.border << 8) | 0x99
                    }))
                    .bg(if selected {
                        rgba((theme.accent << 8) | 0x1f)
                    } else {
                        rgba(0)
                    })
                    .px(px(10.0))
                    .py(px(5.0))
                    .text_size(px(self.tokens.metrics.ui_text_sm))
                    .text_color(rgb(if selected {
                        theme.text
                    } else {
                        theme.text_muted
                    }))
                    .child(option.segment())
                    .on_mouse_down(
                        MouseButton::Left,
                        self.select(|state, cx| {
                            state.toggle_bastion_charset(cx);
                        }),
                    ),
            );
        }
        form_field(
            &self.tokens,
            self.i18n.t("settings_view.bastion.charset"),
            choices.into_any_element(),
        )
    }

    fn settings_bastion_hint(&self, text: String) -> AnyElement {
        div()
            .text_size(px(self.tokens.metrics.ui_text_xs))
            .text_color(rgb(self.tokens.ui.text_muted))
            .child(text)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::SettingsWorkspaceEntity;
    use gpui::{AppContext, TestAppContext};
    use oxideterm_i18n::I18n;
    use oxideterm_settings_model::SettingsInput;

    fn temp_store_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "oxideterm-bastion-page-{name}-{}-connections.json",
            std::process::id()
        ))
    }

    #[gpui::test]
    fn a_bastion_saved_from_the_page_reaches_the_store(cx: &mut TestAppContext) {
        let path = temp_store_path("save");
        let _ = std::fs::remove_file(&path);
        let mut store = ConnectionStore::load(&path).unwrap();
        let state = cx.new(SettingsWorkspaceEntity::new);

        state.update(cx, |state, cx| {
            state.apply_bastion_request(BastionRequest::BeginAdd, &mut store, &I18n::default(), cx);
        });
        state.update(cx, |state, cx| {
            assert!(state.bastion_editor_open());
            for (input, text) in [
                (SettingsInput::BastionName, "Bastion"),
                (SettingsInput::BastionHost, "192.0.2.10"),
                (SettingsInput::BastionPort, "22"),
                (SettingsInput::BastionAccount, "BASTION_ACCOUNT"),
            ] {
                state.settings_focused_input = Some(input);
                // The port field starts with its default, so the replacement
                // selects the whole value before it overwrites it.
                let existing = state
                    .settings_entity_input_value(input)
                    .map(|value| value.encode_utf16().count())
                    .unwrap_or(0);
                assert!(
                    state.replace_settings_entity_input(input, Some(0..existing), text, cx),
                    "the draft must accept {text}"
                );
            }
            state.toggle_bastion_legacy_compatibility(cx);
        });

        let changed = state.update(cx, |state, cx| {
            state
                .apply_bastion_request(BastionRequest::Save, &mut store, &I18n::default(), cx)
                .store_changed
        });
        assert!(changed, "the profile must reach the store");

        let profiles = store.bastion_profiles();
        assert_eq!(profiles.len(), 1);
        let profile = &profiles[0];
        assert_eq!(profile.name, "Bastion");
        assert_eq!(profile.host, "192.0.2.10");
        assert_eq!(profile.port, 22);
        assert_eq!(profile.account, "BASTION_ACCOUNT");
        assert!(profile.legacy_ssh_compatibility);
        // The typed secret never reaches the persisted document.
        assert!(profile.password_keychain_id.is_none());

        // The editor closes once the profile is stored.
        state.update(cx, |state, _cx| {
            assert!(!state.bastion_editor_open());
        });

        let _ = std::fs::remove_file(path);
    }

    #[gpui::test]
    fn the_bastion_form_names_one_appliance_account_field(cx: &mut TestAppContext) {
        // The form used to offer both a "username" and a "login prefix" field
        // for the same appliance account. Only the account field remains, and
        // the hint that lists the required fields names it.
        let english = I18n::new(oxideterm_i18n::Locale::En);
        assert_eq!(
            english.t("settings_view.bastion.account"),
            "Appliance account"
        );
        assert_eq!(
            english.t("settings_view.bastion.account_placeholder"),
            "BASTION_ACCOUNT"
        );
        assert_eq!(
            english.t("settings_view.bastion.invalid_profile"),
            "Enter a name, host, port, and appliance account before saving."
        );
        // The password field carries the appliance's own secret.
        assert_eq!(
            english.t("settings_view.bastion.password"),
            "Password for the appliance"
        );

        let chinese = I18n::default();
        assert_eq!(chinese.t("settings_view.bastion.account"), "堡垒机账号");
        assert_eq!(
            chinese.t("settings_view.bastion.password"),
            "堡垒机登录密码"
        );
    }

    #[gpui::test]
    fn an_incomplete_bastion_draft_is_rejected_without_touching_the_store(cx: &mut TestAppContext) {
        let path = temp_store_path("invalid");
        let _ = std::fs::remove_file(&path);
        let mut store = ConnectionStore::load(&path).unwrap();
        let state = cx.new(SettingsWorkspaceEntity::new);

        state.update(cx, |state, cx| {
            state.apply_bastion_request(BastionRequest::BeginAdd, &mut store, &I18n::default(), cx);
            state.settings_focused_input = Some(SettingsInput::BastionName);
            assert!(state.replace_settings_entity_input(
                SettingsInput::BastionName,
                None,
                "Bastion",
                cx
            ));
        });

        let changed = state.update(cx, |state, cx| {
            state
                .apply_bastion_request(BastionRequest::Save, &mut store, &I18n::default(), cx)
                .store_changed
        });
        assert!(!changed, "an incomplete profile must not be stored");
        assert!(store.bastion_profiles().is_empty());
        // The editor stays open so the user can fix the draft.
        state.update(cx, |state, _cx| {
            assert!(state.bastion_editor_open());
            assert!(state.bastion_snapshot().error.is_some());
        });

        let _ = std::fs::remove_file(path);
    }
}
