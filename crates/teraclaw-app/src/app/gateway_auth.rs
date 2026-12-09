//! ペアリングと資格情報の操作。OS の許可待ちと同期 HTTP を描画スレッドに載せない。
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui_kit::{
    component::{
        ActiveTheme as _, WindowExt as _,
        input::{Input, InputState},
        v_flex,
    },
    *,
};
use teraclaw_core::SecretString;
use teraclaw_zeroclaw::{
    config::{AuthError, GatewayAuth},
    pairing,
};

use super::{ForgetGatewayToken, PairWithGateway, gateway_source, workspace::Workspace};

impl Workspace {
    pub(super) fn start_gateway_auth(
        &mut self,
        auth: Option<Result<GatewayAuth, teraclaw_core::BackendError>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(auth) = auth else {
            return;
        };
        let auth = match auth {
            Ok(auth) => auth,
            Err(error) => {
                self.install_gateway(gateway_source(Err(AuthError::Config(error))), window, cx);
                return;
            }
        };
        self.auth = Some(auth.clone());
        self.auth_busy = true;
        let load = cx
            .background_executor()
            .spawn(async move { auth.resolve_config() });
        cx.spawn_in(window, async move |entity, cx| {
            let result = load.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                this.auth_busy = false;
                this.install_gateway(gateway_source(result), window, cx);
                if std::env::var("TERACLAW_UI_PAIR_DIALOG").is_ok_and(|s| s == "1") {
                    this.on_pair_gateway(&PairWithGateway, window, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn on_pair_gateway(
        &mut self,
        _: &PairWithGateway,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let Some(auth) = self.auth.clone().filter(|_| !self.auth_busy) else {
            return;
        };
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Pairing code")
                .masked(true)
        });
        let progress = Rc::new(RefCell::new(None::<String>));
        let busy = Rc::new(Cell::new(false));
        let dialog_id = Rc::new(Cell::new(None));
        let dialog_slot = dialog_id.clone();
        let entity = cx.entity().downgrade();
        let focus = input.clone();
        let id = window.open_alert_dialog(cx, move |alert, _, _| {
            let field = input.clone();
            let progress = progress.clone();
            let busy = busy.clone();
            let cancel_busy = busy.clone();
            let auth = auth.clone();
            let entity = entity.clone();
            let dialog_id = dialog_id.clone();
            let display_progress = progress.clone();
            let display_busy = busy.clone();
            let submit_input = input.clone();
            let mut instructions = "Run zeroclaw gateway get-paircode --new in Terminal, then paste the one-time code below.".to_owned();
            if auth.has_override() {
                instructions.push_str(" TERACLAW_ZEROCLAW_TOKEN will take precedence until removed.");
            } else {
                instructions.push_str(" Reconnecting closes open chat connections and discards unsent drafts.");
            }
            alert.title("Pair with Gateway").width(px(435.)).centered()
                .description(instructions).ok_text("Pair").cancel_text("Cancel").show_cancel(true).close_button(false)
                .content(move |content, _, cx| {
                    let message = display_progress.borrow().clone();
                    content.child(v_flex().gap_2()
                        .child(Input::new(&field).aria_label("Pairing code").disabled(display_busy.get()))
                        .children(message.map(|message| div().text_sm().text_color(if display_busy.get() { cx.theme().muted_foreground } else { cx.theme().danger }).child(message))))
                })
                .on_cancel(move |_, _, _| !cancel_busy.get())
                .on_ok(move |_, window, cx| {
                    if busy.get() { return false; }
                    let code = SecretString::new(submit_input.read(cx).value().to_string());
                    let Some(entity) = entity.upgrade() else { return false; };
                    let auth = auth.clone();
                    let progress = progress.clone();
                    let busy = busy.clone();
                    let dialog_id = dialog_id.get();
                    entity.update(cx, |this, cx| {
                        if this.auth_busy { return; }
                        if !auth.has_override() && this.chat.read(cx).pending_approvals() != 0 {
                            *progress.borrow_mut() = Some("Resolve pending chat approvals before reconnecting.".into());
                            window.refresh();
                            return;
                        }
                        this.auth_busy = true;
                        busy.set(true);
                        *progress.borrow_mut() = Some("Pairing…".into());
                        window.refresh();
                        let operation = cx.background_executor().spawn(async move {
                            let token = pairing::pair_and_save(&auth, &code)?;
                            Ok::<_, String>((!auth.has_override()).then(|| auth.connection_config(token).map(Some).map_err(AuthError::Config)))
                        });
                        cx.spawn_in(window, async move |entity, cx| {
                            let result = operation.await;
                            let _ = entity.update_in(cx, |this, window, cx| {
                                this.auth_busy = false;
                                busy.set(false);
                                match result {
                                    Ok(resolved) => {
                                        if let Some(id) = dialog_id { window.close_dialog_by_id(id, cx); }
                                        match resolved {
                                            Some(result) => this.install_gateway(gateway_source(result), window, cx),
                                            None => this.set_notice("Token saved. TERACLAW_ZEROCLAW_TOKEN still takes precedence.".into(), cx),
                                        }
                                    }
                                    Err(error) => {
                                        *progress.borrow_mut() = Some(error);
                                        window.refresh();
                                    }
                                }
                                cx.notify();
                            });
                        }).detach();
                        cx.notify();
                    });
                    false
                })
        });
        dialog_slot.set(Some(id));
        window.defer(cx, move |window, cx| {
            focus.update(cx, |input, cx| input.focus(window, cx))
        });
    }

    pub(super) fn on_forget_gateway(
        &mut self,
        _: &ForgetGatewayToken,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let Some(auth) = self.auth.clone().filter(|_| !self.auth_busy) else {
            return;
        };
        let entity = cx.entity().downgrade();
        let mut description = "Remove the saved token from this computer? This does not revoke this device’s registration on the gateway.".to_owned();
        if auth.has_override() {
            description.push_str(" TERACLAW_ZEROCLAW_TOKEN will remain active.");
        } else {
            description
                .push_str(" Open chats will disconnect and unsent drafts will be discarded.");
        }
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity = entity.clone();
            let auth = auth.clone();
            alert
                .title("Forget Gateway Token?")
                .description(description.clone())
                .ok_text("Forget Token")
                .cancel_text("Cancel")
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let auth = auth.clone();
                    let _ = entity.update(cx, |this, cx| {
                        if this.auth_busy {
                            return;
                        }
                        let uses_saved = !auth.has_override();
                        if uses_saved && this.chat.read(cx).pending_approvals() != 0 {
                            this.set_notice(
                                "Resolve pending chat approvals before disconnecting.".into(),
                                cx,
                            );
                            return;
                        }
                        this.auth_busy = true;
                        this.set_notice("Forgetting the saved token…".into(), cx);
                        let forget = cx
                            .background_executor()
                            .spawn(async move { pairing::forget(&auth) });
                        cx.spawn_in(window, async move |entity, cx| {
                            let result = forget.await;
                            let _ = entity.update_in(cx, |this, window, cx| {
                                this.auth_busy = false;
                                match result {
                                    Ok(()) => {
                                        if uses_saved {
                                            this.install_gateway(
                                                gateway_source(Ok(None)),
                                                window,
                                                cx,
                                            );
                                        }
                                        this.set_notice(
                                            "Saved gateway token forgotten.".into(),
                                            cx,
                                        );
                                    }
                                    Err(error) => this.set_notice(error.to_string(), cx),
                                }
                            });
                        })
                        .detach();
                    });
                    true
                })
        });
    }
}
