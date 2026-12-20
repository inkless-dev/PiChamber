//! "Unlock PiChamber" (`SessionAuthGate` / `AuthLockCard`): a password-protected server asks
//! for its password before the window connects. Shown when a switch or the start-up probe
//! reports `auth`, and when a connected server starts answering 401 (an expired or revoked
//! token). Signing in gets a client token (`POST /auth/session`), saved on the host like
//! Electron does, and connects.

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Window, div, px,
};
use pc_client::hosts::{self, LoginOutcome};
use pc_ui::text_button::{Button, Size};
use pc_ui::{Icon, Typo, TypoExt as _, Ui};

use crate::server_menu::Endpoint;
use crate::shell::Shell;

const LOGIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

pub struct SignIn {
    /// The saved host it is for (`env` for a `--server` address).
    pub host_id: String,
    label: String,
    endpoint: Endpoint,
    /// Made at the first render, which has the window.
    password: Option<Entity<InputState>>,
    trust: bool,
    submitting: bool,
    error: Option<&'static str>,
    /// Seconds to wait after too many attempts.
    rate_limited: Option<u64>,
}

impl Shell {
    /// Ask for `host_id`'s password; the window drops its connection meanwhile.
    pub fn open_sign_in(
        &mut self,
        host_id: &str,
        label: &str,
        endpoint: Endpoint,
        cx: &mut Context<Self>,
    ) {
        self.servers.current = host_id.to_owned();
        self.servers.open = false;
        self.live = None;
        self.model = crate::model::ShellModel::default();
        self.sign_in = Some(SignIn {
            host_id: host_id.to_owned(),
            label: hosts::redact_sensitive_url(label.trim().trim_end_matches('/')),
            endpoint,
            password: None,
            trust: true,
            submitting: false,
            error: None,
            rate_limited: None,
        });
        cx.notify();
    }

    /// The current server started refusing this window's token.
    pub(crate) fn check_auth_rejected(&mut self, cx: &mut Context<Self>) {
        let Some(live) = self.live.as_ref() else {
            return;
        };
        if !live.http().auth_rejected() || self.servers.is_local() || self.sign_in.is_some() {
            return;
        }
        let id = self.servers.current.clone();
        let label = self.servers.current_label();
        let endpoint = Endpoint {
            base: live.http().base_url().to_owned(),
            token: None,
            headers: live.http().request_headers().clone(),
        };
        log::info!("{label} refused the saved credentials; asking for the password");
        self.open_sign_in(&id, &label, endpoint, cx);
    }

    fn submit_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.sign_in.as_mut() else {
            return;
        };
        let Some(input) = &s.password else {
            return;
        };
        let password = input.read(cx).value().to_string();
        if password.is_empty() || s.submitting {
            return;
        }
        s.submitting = true;
        s.error = None;
        let base = s.endpoint.base.clone();
        let headers = s.endpoint.headers.clone();
        let trust = s.trust;
        let dedupe = format!("desktop-native:{}", s.host_id);
        let task = cx.background_spawn(async move {
            hosts::password_login(&base, &headers, &password, trust, &dedupe, LOGIN_TIMEOUT)
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| this.sign_in_answered(outcome, cx));
        })
        .detach();
        cx.notify();
    }

    fn sign_in_answered(&mut self, outcome: LoginOutcome, cx: &mut Context<Self>) {
        let Some(s) = self.sign_in.as_mut() else {
            return;
        };
        s.submitting = false;
        match outcome {
            LoginOutcome::Token(token) => {
                let Some(s) = self.sign_in.take() else {
                    return;
                };
                if let Err(e) = self.servers.save_client_token(&s.host_id, token.clone()) {
                    log::warn!("saving the sign-in for {}: {e:#}", s.label);
                }
                let mut endpoint = s.endpoint;
                endpoint.token = Some(token);
                self.model.selected_session = None;
                self.pending_session = None;
                self.connect_endpoint(&endpoint);
            }
            LoginOutcome::WrongPassword => s.error = Some("Incorrect password. Try again."),
            LoginOutcome::RateLimited(secs) => s.rate_limited = Some(secs),
            LoginOutcome::Unexpected(status) => {
                log::warn!("sign-in to {}: server answered {status}", s.label);
                s.error = Some("Unexpected response from server.");
            }
            LoginOutcome::Network(e) => {
                log::warn!("sign-in to {}: {e}", s.label);
                s.error = Some("Network error. Check connection and retry.");
            }
        }
        cx.notify();
    }

    /// The screen in place of the chat, or `None` when no sign-in is pending.
    pub(crate) fn render_sign_in(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let s = self.sign_in.as_mut()?;
        if s.password.is_none() {
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder("Password");
                state.set_masked(true, window, cx);
                state
            });
            cx.subscribe_in(&input, window, |this, _, e: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = e {
                    this.submit_sign_in(cx);
                }
            })
            .detach();
            input.read(cx).focus_handle(cx).focus(window, cx);
            s.password = Some(input);
        }
        let s = self.sign_in.as_ref()?;
        let p = Ui::get(cx).palette.clone();
        let title = |text: &'static str| {
            div()
                .mt(px(24.))
                .text_size(px(20.))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(p.c("foreground"))
                .child(text)
        };
        let text = |t: String| {
            div()
                .mt(px(6.))
                .typo(Typo::UiLabel)
                .text_color(p.c("muted-foreground"))
                .child(t)
        };
        // `AuthHeader`: the logo, then the title and its line, left-aligned.
        let column = div().w_full().max_w(px(352.)).flex().flex_col().child(
            div().ml(px(-4.)).child(
                Icon::new("pichamber-logo")
                    .size(36.)
                    .color(p.c("foreground")),
            ),
        );
        let column = if let Some(secs) = s.rate_limited {
            let minutes = secs.div_ceil(60);
            let wait = if minutes <= 1 {
                "Wait a minute, then try again.".to_owned()
            } else {
                format!("Wait {minutes} minutes, then try again.")
            };
            column
                .child(title("Too many attempts"))
                .child(text(wait))
                .child(
                    div().mt(px(20.)).child(
                        Button::new("sign-in-retry", "Try again")
                            .size(Size::Default)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(s) = this.sign_in.as_mut() {
                                    s.rate_limited = None;
                                    cx.notify();
                                }
                            })),
                    ),
                )
        } else {
            let filled = s
                .password
                .as_ref()
                .is_some_and(|i| !i.read(cx).value().is_empty());
            let description = if s.label.is_empty() {
                "Enter the password for this server.".to_owned()
            } else {
                format!("Enter the password for {}.", s.label)
            };
            let field = div()
                .mt(px(24.))
                .w_full()
                .flex()
                .items_center()
                .gap_1()
                .h(px(44.))
                .pl(px(8.))
                .pr(px(4.))
                .rounded(px(12.))
                .bg(p.c("surface-elevated"))
                .border_1()
                .border_color(p.c("border").opacity(0.6))
                .shadow_sm()
                .typo(Typo::UiLabel)
                .children(s.password.as_ref().map(|input| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(input).appearance(false).bordered(false).w_full())
                }))
                .child(
                    Button::new(
                        "sign-in-unlock",
                        if s.submitting { "Unlocking" } else { "Unlock" },
                    )
                    .disabled(!filled || s.submitting)
                    .on_click(cx.listener(|this, _, _, cx| this.submit_sign_in(cx))),
                );
            let trust = s.trust;
            column
                .child(title("Unlock PiChamber"))
                .child(text(description))
                .child(field)
                .children(s.error.map(|e| {
                    div()
                        .mt(px(8.))
                        .w_full()
                        .typo(Typo::Meta)
                        .text_color(p.c("status-error"))
                        .child(e)
                }))
                .child(
                    div()
                        .id("sign-in-trust")
                        .mt(px(16.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .typo(Typo::Meta)
                        .text_color(p.c("muted-foreground"))
                        .child(checkbox(trust, &p))
                        .child("Stay unlocked on this device for 7 days")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = this.sign_in.as_mut() {
                                s.trust = !s.trust;
                                cx.notify();
                            }
                        })),
                )
        };
        Some(
            div()
                .id("sign-in")
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .items_center()
                .justify_center()
                .px(px(20.))
                .py(px(48.))
                .child(column)
                .into_any_element(),
        )
    }
}

fn checkbox(checked: bool, p: &pc_ui::Palette) -> gpui_kit::Div {
    let d = div()
        .flex()
        .flex_none()
        .size(px(16.))
        .items_center()
        .justify_center()
        .rounded(px(4.));
    if checked {
        d.bg(p.c("primary-base")).child(
            Icon::new("check")
                .size(12.)
                .color(p.c("primary-foreground")),
        )
    } else {
        d.border_1().border_color(p.c("interactive-border-hover"))
    }
}
