//! "Add server" (`AddServerDialog`): paste a pairing link, or enter an address by hand.
//! React opens it from Settings → Servers; until the native settings exist, the server
//! menu's "Add server" opens it directly.

use gpui_kit::AnimationExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use pc_client::hosts::{self, ManualHostInput};
use pc_ui::text_button::{Button, Size, Variant};
use pc_ui::{Icon, Typo, TypoExt as _, Ui};

use crate::shell::Shell;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Menu,
    Link,
    Manual,
}

struct HeaderRow {
    id: u64,
    name: Entity<InputState>,
    value: Entity<InputState>,
}

pub struct AddServer {
    step: Step,
    link: Entity<InputState>,
    label: Entity<InputState>,
    url: Entity<InputState>,
    token: Entity<InputState>,
    headers: Vec<HeaderRow>,
    next_header: u64,
    saving: bool,
    error: Option<String>,
}

/// A text field; Enter submits the step it belongs to.
fn field(
    placeholder: &'static str,
    masked: bool,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Entity<InputState> {
    let input = cx.new(|cx| {
        let mut state = InputState::new(window, cx).placeholder(placeholder);
        if masked {
            state.set_masked(true, window, cx);
        }
        state
    });
    cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| {
        if let InputEvent::PressEnter { .. } = e {
            this.submit_add_server(window, cx);
        }
    })
    .detach();
    input
}

impl Shell {
    /// "Add server" in the server menu.
    pub fn open_add_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_server_menu(cx);
        self.add_server = Some(AddServer {
            step: Step::Menu,
            link: field("pichamber://connect?...", false, window, cx),
            label: field("Label (optional)", false, window, cx),
            url: field("https://host:port", false, window, cx),
            token: field(
                "Connection token (optional for trusted local servers)",
                true,
                window,
                cx,
            ),
            headers: Vec::new(),
            next_header: 0,
            saving: false,
            error: None,
        });
        cx.notify();
    }

    pub fn close_add_server(&mut self, cx: &mut Context<Self>) {
        if self.add_server.take().is_some() {
            cx.notify();
        }
    }

    fn add_server_step(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.add_server.as_mut() else {
            return;
        };
        dialog.step = step;
        dialog.error = None;
        // `autoFocus`: the link field, or the address.
        let focus = match step {
            Step::Menu => None,
            Step::Link => Some(dialog.link.clone()),
            Step::Manual => Some(dialog.url.clone()),
        };
        if let Some(input) = focus {
            input.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn add_header_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = field("Header name", false, window, cx);
        let value = field("Header value", true, window, cx);
        let Some(dialog) = self.add_server.as_mut() else {
            return;
        };
        dialog.next_header += 1;
        dialog.headers.push(HeaderRow {
            id: dialog.next_header,
            name,
            value,
        });
        cx.notify();
    }

    /// Enter or the step's primary button.
    pub fn submit_add_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.add_server.as_ref() else {
            return;
        };
        match dialog.step {
            Step::Menu => {}
            Step::Link => self.import_pairing_link(window, cx),
            Step::Manual => self.add_manual_server(cx),
        }
    }

    /// `addManualServer`: save the address (new servers go first), keep the current one.
    fn add_manual_server(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.add_server.as_mut() else {
            return;
        };
        let read = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let url = read(&dialog.url);
        if url.trim().is_empty() || dialog.saving {
            return;
        }
        // `buildRequestHeaders`: named, valued, and never Authorization.
        let headers = dialog
            .headers
            .iter()
            .filter_map(|h| {
                let (name, value) = (read(&h.name), read(&h.value));
                let (name, value) = (name.trim(), value.trim());
                (!name.is_empty()
                    && !value.is_empty()
                    && !name.eq_ignore_ascii_case("authorization"))
                .then(|| (name.to_owned(), value.to_owned()))
            })
            .collect();
        let input = ManualHostInput {
            label: read(&dialog.label),
            url,
            token: read(&dialog.token),
            headers,
        };
        match self.servers.add_host(&input) {
            Ok(()) => {
                self.add_server = None;
                // The menu again, so the new server shows with its status.
                self.toggle_server_menu(cx);
            }
            Err(message) => {
                if let Some(dialog) = self.add_server.as_mut() {
                    dialog.error = Some(message);
                }
            }
        }
        cx.notify();
    }

    /// Paste a pairing link: redeem it for a token on the server it names, then save it.
    fn import_pairing_link(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.add_server.as_mut() else {
            return;
        };
        let link = dialog.link.read(cx).value().trim().to_owned();
        if link.is_empty() || dialog.saving {
            return;
        }
        dialog.saving = true;
        dialog.error = None;
        let task = self.servers.redeem_link(link, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result.and_then(|redeemed| this.servers.import_redeemed(redeemed)) {
                    Ok(()) => {
                        this.add_server = None;
                        this.toggle_server_menu(cx);
                    }
                    Err(message) => {
                        if let Some(dialog) = this.add_server.as_mut() {
                            dialog.saving = false;
                            dialog.error = Some(message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// The dialog over a dimmed window (`DialogContent sm:max-w-lg`).
pub fn render(dialog: &AddServer, cx: &Context<Shell>) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let backdrop = gpui_kit::hsla(0., 0., 0., if p.dark { 0.4 } else { 0.25 });
    let description = match dialog.step {
        Step::Manual => {
            "Add another PiChamber server by address. Use this when the server is already running and you have a connection token."
        }
        Step::Link => "Paste a pairing link from another PiChamber server.",
        Step::Menu => "Import a pairing link from the other server, or add one by address.",
    };
    let header = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .typo(Typo::Markdown)
                .line_height(px(14.))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(p.c("foreground"))
                .child("Add server"),
        )
        .child(
            div()
                .typo(Typo::UiLabel)
                .text_color(p.c("muted-foreground"))
                .child(description),
        );
    let body = match dialog.step {
        Step::Menu => menu_step(dialog, cx),
        Step::Link => link_step(dialog, cx),
        Step::Manual => manual_step(dialog, cx),
    };
    let card = div()
        .id("add-server-dialog")
        .w_full()
        .max_w(px(512.))
        .flex()
        .flex_col()
        .gap_4()
        .p_6()
        .rounded(px(12.))
        .border_1()
        .border_color(p.c("border"))
        .bg(p.c("background"))
        .text_color(p.c("foreground"))
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation()
        })
        .child(header)
        .child(body);
    div()
        .id("add-server-backdrop")
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .bg(backdrop)
        .occlude()
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(|this, _, _, cx| this.close_add_server(cx)),
        )
        .child(card)
        .with_animation(
            "add-server-dialog-enter",
            gpui_kit::Animation::new(pc_ui::popover::ENTER)
                .with_easing(|t| pc_ui::motion::curve::TW_EASE_OUT.ease(t)),
            |d, t| d.opacity(t),
        )
        .into_any_element()
}

/// The `Input` look: `h-8 rounded-lg bg-surface-elevated ring-1 ring-border/60 px-3`.
fn input_frame(input: &Entity<InputState>, mono: bool, cx: &Context<Shell>) -> impl IntoElement {
    let ui = Ui::get(cx);
    let p = &ui.palette;
    div()
        .flex()
        .items_center()
        .w_full()
        .min_w_0()
        .h(px(32.))
        .px(px(12. - 8.))
        .rounded(px(8.))
        .bg(p.c("surface-elevated"))
        .border_1()
        .border_color(p.c("border").opacity(0.6))
        .when(mono, |d| {
            d.font_family(SharedString::from(ui.fonts.mono.clone()))
                .text_size(px(12.))
        })
        .when(!mono, |d| d.typo(Typo::UiLabel))
        .child(Input::new(input).appearance(false).bordered(false).w_full())
}

fn error_line(dialog: &AddServer, cx: &Context<Shell>) -> Option<impl IntoElement> {
    let p = &Ui::get(cx).palette;
    dialog.error.clone().map(|e| {
        div()
            .typo(Typo::Meta)
            .text_color(p.c("status-error"))
            .child(e)
    })
}

/// Back on the left; Cancel and the step's action on the right.
fn footer(
    dialog: &AddServer,
    action: (&'static str, &'static str),
    can_submit: bool,
    cx: &Context<Shell>,
) -> impl IntoElement {
    let busy = dialog.saving;
    div()
        .flex()
        .justify_between()
        .gap_2()
        .child(
            Button::new("add-server-back", "Back")
                .variant(Variant::Ghost)
                .size(Size::Xs)
                .normal_weight()
                .disabled(busy)
                .on_click(
                    cx.listener(|this, _, window, cx| this.add_server_step(Step::Menu, window, cx)),
                ),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new("add-server-cancel", "Cancel")
                        .variant(Variant::Outline)
                        .size(Size::Xs)
                        .normal_weight()
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.close_add_server(cx))),
                )
                .child(
                    Button::new(action.0, action.1)
                        .size(Size::Xs)
                        .normal_weight()
                        .disabled(busy || !can_submit)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.submit_add_server(window, cx)),
                        ),
                ),
        )
}

fn menu_step(dialog: &AddServer, cx: &Context<Shell>) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let busy = dialog.saving;
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            Button::new("add-server-link", "Paste a pairing link")
                .size(Size::Default)
                .full_width()
                .disabled(busy)
                .on_click(
                    cx.listener(|this, _, window, cx| this.add_server_step(Step::Link, window, cx)),
                ),
        )
        .child(
            Button::new("add-server-manual", "Enter address manually")
                .variant(Variant::Outline)
                .size(Size::Default)
                .full_width()
                .disabled(busy)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.add_server_step(Step::Manual, window, cx)
                })),
        )
        .child(
            div()
                .px_1()
                .typo(Typo::Micro)
                .text_color(p.c("muted-foreground"))
                .child(
                    "Manual entry is advanced: the server must already be running and reachable.",
                ),
        )
        .into_any_element()
}

fn link_step(dialog: &AddServer, cx: &Context<Shell>) -> AnyElement {
    let filled = !dialog.link.read(cx).value().trim().is_empty();
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(input_frame(&dialog.link, false, cx))
        .children(error_line(dialog, cx))
        .child(footer(
            dialog,
            ("add-server-import", "Import link"),
            filled,
            cx,
        ))
        .into_any_element()
}

fn manual_step(dialog: &AddServer, cx: &Context<Shell>) -> AnyElement {
    let p = &Ui::get(cx).palette;
    let filled = !dialog.url.read(cx).value().trim().is_empty();
    let headers = dialog.headers.iter().map(|h| {
        let id = h.id;
        div()
            .flex()
            .w_full()
            .gap_2()
            .child(input_frame(&h.name, true, cx))
            .child(input_frame(&h.value, true, cx))
            .child(
                div()
                    .id(SharedString::from(format!("remove-header-{id}")))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.c("status-error-background")))
                    .group(SharedString::from(format!("remove-header-{id}")))
                    .child(
                        Icon::new("close")
                            .size(16.)
                            .color(p.c("muted-foreground"))
                            .group_hover_color(
                                SharedString::from(format!("remove-header-{id}")),
                                p.c("status-error"),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(dialog) = this.add_server.as_mut() {
                            dialog.headers.retain(|h| h.id != id);
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    });
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(input_frame(&dialog.label, false, cx))
        .child(input_frame(&dialog.url, false, cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(input_frame(&dialog.token, false, cx))
                .child(
                    div()
                        .px_1()
                        .typo(Typo::Micro)
                        .text_color(p.c("muted-foreground"))
                        .child("Connection tokens are saved on this device and used only when this app connects to that server."),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .typo(Typo::UiLabel)
                        .child({
                            const TITLE: &str = "Additional headers";
                            const NOTE: &str = "Optional HTTP headers for desktop API requests. Authorization is reserved for the connection token.";
                            // `ml-1.5` between the two: a space plus a little more.
                            let text = format!("{TITLE}\u{2002}{NOTE}");
                            let len = text.len();
                            gpui_kit::StyledText::new(text).with_highlights([
                                (
                                    0..TITLE.len(),
                                    gpui_kit::HighlightStyle {
                                        color: Some(p.c("foreground")),
                                        font_weight: Some(gpui_kit::FontWeight::MEDIUM),
                                        ..Default::default()
                                    },
                                ),
                                (
                                    TITLE.len()..len,
                                    gpui_kit::HighlightStyle {
                                        color: Some(p.c("muted-foreground")),
                                        ..Default::default()
                                    },
                                ),
                            ])
                        }),
                )
                .children(headers)
                .child(
                    div().flex().child(
                        Button::new("add-server-header", "Add header")
                            .icon("add")
                            .icon_size(14.)
                            .variant(Variant::Ghost)
                            .size(Size::Xs)
                            .normal_weight()
                            .disabled(dialog.saving)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_header_row(window, cx)
                            })),
                    ),
                ),
        )
        .children(error_line(dialog, cx))
        .child(footer(dialog, ("add-server-save", "Add server"), filled, cx))
        .into_any_element()
}

impl crate::server_menu::Servers {
    /// Save a hand-entered server; the error text when it can't be.
    pub fn add_host(&mut self, input: &ManualHostInput) -> Result<(), String> {
        self.reload();
        self.config.add_host(input).map_err(|e| e.to_string())?;
        self.write().map_err(|e| {
            log::warn!("saving a server: {e:#}");
            "Failed to save".to_owned()
        })
    }

    /// Redeem a pairing link off the UI thread.
    pub fn redeem_link(
        &self,
        link: String,
        cx: &mut Context<Shell>,
    ) -> gpui_kit::Task<Result<hosts::RedeemedHost, String>> {
        cx.background_spawn(async move {
            let payload = hosts::parse_pairing_link(&link)
                .ok_or_else(|| hosts::PairingError::InvalidLink.to_string())?;
            hosts::redeem_pairing(&payload, None, std::time::Duration::from_secs(10))
                .map_err(|e| e.to_string())
        })
    }

    /// Save a redeemed pairing.
    pub fn import_redeemed(&mut self, redeemed: hosts::RedeemedHost) -> Result<(), String> {
        self.reload();
        self.config.import_paired(redeemed);
        self.write().map_err(|e| {
            log::warn!("saving a paired server: {e:#}");
            "Failed to save".to_owned()
        })
    }
}
