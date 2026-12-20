//! The header's server button and its menu (`DesktopServicesMenu` with the embedded
//! `DesktopHostSwitcherDialog`): which PiChamber server this window talks to, the saved
//! servers with their probe status, switching, and the default for the next start.
//!
//! Servers are Electron's `desktopHosts` (`pc_client::hosts`, the same file), so the two apps
//! share them. Switching rebuilds the connection from scratch (`Shell::connect`): nothing from
//! the old endpoint (stores, caches keyed by it, auth) carries over.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Bounds, Context, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, anchored,
    deferred, div, point, px,
};
use pc_client::Secret;
use pc_client::hosts::{
    self, DesktopHost, HostsConfig, LOCAL_HOST_ID, ListContext, ProbeSnapshot, ProbeStatus,
    ServerListItem, SettingsPaths, StatusTone,
};
use pc_ui::tooltip::Tip as _;
use pc_ui::{Icon, Typo, TypoExt as _, Ui};

use crate::shell::Shell;
use crate::toast::ToastKind;

/// `desktop_host_probe`'s timeout.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// The menu's width (`w-[min(27rem,calc(100vw-2rem))]`).
const MENU_WIDTH: f32 = 432.;

/// Where this window's API lives.
#[derive(Clone)]
pub struct Endpoint {
    pub base: String,
    pub token: Option<Secret>,
    pub headers: BTreeMap<String, String>,
}

/// Server identity for the header icon (`serverPlatformIcon`).
#[derive(Clone, Copy, PartialEq)]
pub struct PlatformIcon {
    pub name: &'static str,
    /// The OS brand colour, or the text colour when `None`.
    pub color: Option<u32>,
}

impl Default for PlatformIcon {
    fn default() -> Self {
        Self {
            name: "server",
            color: None,
        }
    }
}

/// `serverPlatformIcon` from `/api/version`'s metadata.
pub fn platform_icon(metadata: Option<&serde_json::Value>) -> PlatformIcon {
    let field = |k: &str| metadata.and_then(|m| m.get(k)).and_then(|v| v.as_str());
    let icon = |name, color| PlatformIcon { name, color };
    if field("deploymentKind") == Some("docker") {
        return icon("docker", Some(0x2496ED));
    }
    match field("serverPlatform") {
        Some("win32") => icon("windows", Some(0x0078D4)),
        Some("linux") => match field("serverDistribution") {
            Some("ubuntu") => icon("ubuntu-fill", Some(0xE95420)),
            Some("arch") => icon("arch-linux", Some(0x1793D1)),
            Some("nixos") => icon("nixos", Some(0x5277C3)),
            Some("fedora") => icon("fedora", Some(0x51A2DA)),
            Some("debian") => icon("debian", Some(0xA81D33)),
            Some("centos") => icon("centos-fill", Some(0x932279)),
            _ => icon("terminal-box", None),
        },
        Some("darwin") => icon("apple", None),
        _ => PlatformIcon::default(),
    }
}

/// `formatCompactHeaderLabel`.
pub fn compact_label(value: &str) -> String {
    let trimmed = value.trim();
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    if words.len() >= 2 {
        let second: String = words[1].chars().take(3).collect();
        let short = format!("{} {second}", words[0]).trim().to_owned();
        if words.len() > 2 || short.len() < trimmed.len() {
            return format!("{short}...");
        }
        return short;
    }
    if trimmed.chars().count() > 12 {
        let head: String = trimmed.chars().take(9).collect();
        return format!("{}...", head.trim_end());
    }
    trimmed.to_owned()
}

/// The window's server state.
pub struct Servers {
    /// Saved servers live next to the app's other settings; `None` without a data directory.
    paths: Option<SettingsPaths>,
    pub config: HostsConfig,
    /// The host this window talks to (`local`, a saved id, or `env` for `--server`).
    pub current: String,
    /// The `--server` address, when the app was started with one.
    pub cli: Option<String>,
    /// The bundled server's address and token, once it runs.
    pub local: Option<Endpoint>,
    pub icon: PlatformIcon,
    /// The connection `icon` was fetched for.
    icon_for: Option<String>,
    pub open: bool,
    pub anchor: Rc<Cell<Bounds<Pixels>>>,
    probes: HashMap<String, ProbeSnapshot>,
    in_flight: usize,
    /// Bumped per probe round so a late answer from an older round is dropped.
    round: u64,
    switching: Option<String>,
    /// The row whose actions menu is open, and where.
    row_menu: Option<(String, Point<Pixels>)>,
}

impl Servers {
    pub fn new(paths: Option<SettingsPaths>) -> Self {
        let config = paths.as_ref().map(hosts::read_hosts).unwrap_or_default();
        Self {
            paths,
            config,
            current: LOCAL_HOST_ID.to_owned(),
            cli: None,
            local: None,
            icon: PlatformIcon::default(),
            icon_for: None,
            open: false,
            anchor: Rc::default(),
            probes: HashMap::new(),
            in_flight: 0,
            round: 0,
            switching: None,
            row_menu: None,
        }
    }

    pub fn is_local(&self) -> bool {
        self.current == LOCAL_HOST_ID
    }

    /// The header's name for the current server (`currentInstanceLabel`).
    pub fn current_label(&self) -> String {
        if self.is_local() {
            return "Local".into();
        }
        match self.config.find(&self.current) {
            Some(host) => {
                let label = hosts::redact_sensitive_url(host.label.trim());
                if label.is_empty() {
                    "Instance".into()
                } else {
                    label
                }
            }
            None => self
                .cli
                .as_deref()
                .map_or_else(|| "Instance".into(), hosts::redact_sensitive_url),
        }
    }

    fn default_label(&self) -> String {
        let id = self.config.effective_default_id();
        if id == LOCAL_HOST_ID {
            return "Local".into();
        }
        self.config
            .find(id)
            .map_or_else(|| "Local".into(), |h| hosts::redact_sensitive_url(&h.label))
    }

    fn items(&self) -> Vec<ServerListItem> {
        let origin = self.local.as_ref().map(|l| format!("{}/", l.base));
        hosts::server_list_items(
            &self.config,
            &ListContext {
                local_origin: origin.as_deref(),
                current_host_id: &self.current,
                probes: &self.probes,
                probing: self.in_flight > 0,
            },
        )
    }

    /// How to reach a host: the local server's endpoint, or the saved address.
    fn endpoint_of(&self, id: &str) -> Option<Endpoint> {
        if id == LOCAL_HOST_ID {
            return self.local.clone();
        }
        let host = self.config.find(id)?;
        Some(Endpoint {
            base: host.direct_url()?.trim_end_matches('/').to_owned(),
            token: host.client_token.clone(),
            headers: host.request_headers.clone(),
        })
    }

    /// Re-read the saved servers (another window or Electron may have changed them).
    pub fn reload(&mut self) {
        if let Some(paths) = &self.paths {
            self.config = hosts::read_hosts(paths);
        }
    }

    /// Keep a sign-in's token on its saved host (a `--server` address has none to keep).
    pub fn save_client_token(&mut self, id: &str, token: Secret) -> anyhow::Result<()> {
        self.reload();
        if self.config.set_client_token(id, token) {
            self.save()?;
        }
        Ok(())
    }

    pub fn write(&self) -> anyhow::Result<()> {
        self.save()
    }

    fn save(&self) -> anyhow::Result<()> {
        match &self.paths {
            Some(paths) => hosts::write_hosts(paths, &self.config),
            None => anyhow::bail!("no data directory"),
        }
    }
}

/// One probe of `id` at `endpoint` (blocking; run off the UI thread).
fn probe(endpoint: &Endpoint, host: Option<&DesktopHost>) -> hosts::ProbeResult {
    hosts::probe_host(
        &endpoint.base,
        endpoint.token.as_ref(),
        &endpoint.headers,
        host.and_then(DesktopHost::expected_server_id),
        PROBE_TIMEOUT,
    )
    .unwrap_or(hosts::ProbeResult {
        status: ProbeStatus::Unreachable,
        latency_ms: 0,
        reported_server_id: None,
    })
}

impl Shell {
    /// The header button opened or closed the menu.
    pub fn toggle_server_menu(&mut self, cx: &mut Context<Self>) {
        let servers = &mut self.servers;
        servers.open = !servers.open;
        servers.row_menu = None;
        if servers.open {
            // Load on open, then probe everything (`servers.load()`, `probeAll`).
            if let Some(paths) = &servers.paths {
                servers.config = hosts::read_hosts(paths);
            }
            self.probe_all(cx);
        }
        cx.notify();
    }

    pub fn close_server_menu(&mut self, cx: &mut Context<Self>) {
        if self.servers.open {
            self.servers.open = false;
            self.servers.row_menu = None;
            cx.notify();
        }
    }

    /// Probe every server at once; rows keep their last result until the new one lands.
    fn probe_all(&mut self, cx: &mut Context<Self>) {
        let servers = &mut self.servers;
        servers.round += 1;
        let round = servers.round;
        let ids: Vec<String> = std::iter::once(LOCAL_HOST_ID.to_owned())
            .chain(servers.config.hosts.iter().map(|h| h.id.clone()))
            .collect();
        for id in ids {
            let Some(endpoint) = servers.endpoint_of(&id) else {
                continue;
            };
            let host = servers.config.find(&id).cloned();
            servers.in_flight += 1;
            let task = cx.background_spawn(async move { probe(&endpoint, host.as_ref()) });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    let servers = &mut this.servers;
                    if servers.round != round {
                        return;
                    }
                    servers.in_flight = servers.in_flight.saturating_sub(1);
                    servers.probes.insert(id, ProbeSnapshot::from(&result));
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// `switchToHost`: act on a good cached probe, else probe first; an unreachable
    /// server stays unswitched with a toast.
    pub fn switch_server(&mut self, id: &str, cx: &mut Context<Self>) {
        let servers = &mut self.servers;
        if servers.current == id || servers.switching.is_some() {
            return;
        }
        servers.row_menu = None;
        if id == LOCAL_HOST_ID && servers.local.is_none() {
            // Started with `--server`: bring the bundled server up, then switch to it.
            match crate::local_server::config() {
                Ok(config) => {
                    self.servers.current = LOCAL_HOST_ID.to_owned();
                    self.servers.open = false;
                    self.live = None;
                    self.start_local(config, None, cx);
                }
                Err(e) => self.toast(ToastKind::Error, &format!("{e:#}"), None, cx),
            }
            return;
        }
        let Some(endpoint) = servers.endpoint_of(id) else {
            return;
        };
        if servers
            .probes
            .get(id)
            .is_some_and(|p| p.status == ProbeStatus::Ok)
        {
            return self.use_server(id, endpoint, cx);
        }
        let host = servers.config.find(id).cloned();
        let label = host
            .as_ref()
            .map_or_else(|| "Local".into(), |h| h.label.clone());
        servers.switching = Some(id.to_owned());
        let id = id.to_owned();
        let probe_endpoint = endpoint.clone();
        let task = cx.background_spawn(async move { probe(&probe_endpoint, host.as_ref()) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.servers.switching = None;
                this.servers
                    .probes
                    .insert(id.clone(), ProbeSnapshot::from(&result));
                if result.status == ProbeStatus::Auth {
                    this.open_sign_in(&id, &label, endpoint, cx);
                } else if result.status.is_blocked() {
                    let title = format!(
                        "Server \"{}\" is unreachable",
                        hosts::redact_sensitive_url(&label)
                    );
                    this.toast(ToastKind::Error, &title, None, cx);
                } else {
                    this.use_server(&id, endpoint, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Connect this window to `id` (the switch itself).
    fn use_server(&mut self, id: &str, endpoint: Endpoint, cx: &mut Context<Self>) {
        self.servers.current = id.to_owned();
        self.servers.open = false;
        self.servers.row_menu = None;
        // A new server has its own sessions: nothing stays selected.
        self.model.selected_session = None;
        self.pending_session = None;
        self.connect_endpoint(&endpoint);
        cx.notify();
    }

    /// The star: make `id` the server the next start connects to.
    pub fn set_default_server(&mut self, id: &str, cx: &mut Context<Self>) {
        let servers = &mut self.servers;
        if let Some(paths) = &servers.paths {
            servers.config = hosts::read_hosts(paths);
        }
        if servers.config.set_default(id).is_err() {
            return;
        }
        if let Err(e) = servers.save() {
            log::warn!("saving the default server: {e:#}");
            self.toast(
                ToastKind::Error,
                "Could not save the default server",
                None,
                cx,
            );
        }
        cx.notify();
    }

    /// At start (no `--server`): connect to the saved default server when it answers, as
    /// Electron's boot does (2 s probe, one 10 s retry); otherwise stay on the local one.
    pub fn boot_default_server(&mut self, cx: &mut Context<Self>) {
        let hosts::BootTarget::Remote(host) = hosts::boot_target(&self.servers.config, None) else {
            return;
        };
        let Some(endpoint) = self.servers.endpoint_of(&host.id) else {
            return;
        };
        // Claim the window for the remote so the local server's start doesn't take it.
        self.servers.current = host.id.clone();
        let probe_host = host.clone();
        let task = cx.background_spawn(async move { hosts::probe_boot_host(&probe_host) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.servers.current != host.id {
                    return;
                }
                let reachable = result
                    .as_ref()
                    .is_ok_and(|r| r.status != ProbeStatus::Unreachable);
                if let Ok(r) = &result {
                    this.servers
                        .probes
                        .insert(host.id.clone(), ProbeSnapshot::from(r));
                    // Trust on first use: pin the identity it reported.
                    if this.servers.config.learn_server_id(&host.id, r)
                        && let Err(e) = this.servers.save()
                    {
                        log::warn!("pinning the default server: {e:#}");
                    }
                }
                if result.as_ref().is_ok_and(|r| r.status == ProbeStatus::Auth) {
                    this.open_sign_in(&host.id, &host.label, endpoint, cx);
                } else if reachable {
                    this.connect_endpoint(&endpoint);
                } else {
                    this.servers.current = LOCAL_HOST_ID.to_owned();
                    if let Some(local) = this.servers.local.clone() {
                        this.connect_endpoint(&local);
                    }
                    let title = format!(
                        "Server \"{}\" is unreachable",
                        hosts::redact_sensitive_url(&host.label)
                    );
                    this.toast(
                        ToastKind::Warning,
                        &title,
                        Some("Using this computer instead."),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Fetch `/api/version` for the header's platform icon (`refreshCurrentInstanceLabel`),
    /// once per connection.
    pub fn refresh_server_icon(&mut self, cx: &mut Context<Self>) {
        let Some(http) = self.live.as_ref().map(|l| l.http().clone()) else {
            return;
        };
        let base = http.base_url().to_owned();
        if self.servers.icon_for.as_deref() == Some(base.as_str()) {
            return;
        }
        self.servers.icon_for = Some(base.clone());
        let task = cx.background_spawn(async move {
            http.json::<(), serde_json::Value>(
                pc_client::Method::Get,
                "/api/version",
                &[],
                None,
                pc_client::CallOptions::default(),
            )
            .ok()
        });
        cx.spawn(async move |this, cx| {
            let metadata = task.await;
            let _ = this.update(cx, |this, cx| {
                // Only for the connection that asked.
                if this.live.as_ref().map(|l| l.http().base_url()) == Some(base.as_str()) {
                    this.servers.icon = platform_icon(metadata.as_ref());
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// The header button: platform icon and the compact server name.
pub fn button(servers: &Servers, cx: &Context<Shell>) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let icon = servers.icon;
    let color = icon
        .color
        .map_or(p.c("foreground"), |c| gpui_kit::rgb(c).into());
    let label = servers.current_label();
    let open = servers.open;
    div()
        .id("server-info")
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(32.))
        .max_w(px(224.))
        .px(px(10.))
        .rounded(px(pc_ui::tokens::radius::MD))
        .cursor_pointer()
        .when(open, |d| d.bg(p.c("interactive-hover")))
        .hover({
            let c = p.c("interactive-hover");
            move |s| s.bg(c)
        })
        .child(crate::model_controls::anchor_probe(&servers.anchor))
        .child(Icon::new(icon.name).size(18.).color(color))
        .child(
            div()
                .typo(Typo::UiLabel)
                .medium()
                .truncate()
                .text_color(p.c("foreground"))
                .child(compact_label(&label)),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|this, _, _, cx| this.toggle_server_menu(cx)))
        .tip(
            format!("Current instance: {label}"),
            pc_ui::tooltip::Placement::new(pc_ui::tooltip::Side::Bottom, 4.),
        )
}

/// The open menu, drawn over the window.
pub fn popover(servers: &Servers, cx: &Context<Shell>) -> Option<AnyElement> {
    if !servers.open {
        return None;
    }
    let p = &Ui::get(cx).palette;
    let b = servers.anchor.get();
    let scrim = deferred(
        div()
            .id("server-menu-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_server_menu(cx)),
            ),
    )
    .with_priority(1);
    let menu = pc_ui::popover::surface(p, None)
        .id("server-menu")
        .w(px(MENU_WIDTH))
        .flex()
        .flex_col()
        .gap_2()
        .overflow_hidden()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(summary(servers, cx))
        .child(list(servers, cx))
        .child(add_row(cx));
    let popover = deferred(
        anchored()
            .position(point(b.right(), b.bottom() + px(4.)))
            .anchor(gpui_kit::Anchor::TopRight)
            .snap_to_window_with_margin(px(8.))
            .child(pc_ui::popover::appear("server-menu-popup", menu)),
    )
    .with_priority(2);
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(scrim)
            .child(popover)
            .children(row_menu(servers, cx))
            .into_any_element(),
    )
}

/// `Current Local • Default Studio` and the refresh button.
fn summary(servers: &Servers, cx: &Context<Shell>) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let busy = servers.in_flight > 0;
    let pair = |key: &'static str, value: String| {
        [
            div()
                .flex_none()
                .medium()
                .text_color(p.c("foreground"))
                .child(key)
                .into_any_element(),
            div()
                .max_w(px(144.))
                .truncate()
                .text_color(p.c("muted-foreground"))
                .child(value)
                .into_any_element(),
        ]
    };
    div()
        .flex_none()
        .border_b_1()
        .border_color(p.c("interactive-border"))
        .px(px(12.))
        .py(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_baseline()
                        .gap(px(6.))
                        .typo(Typo::UiLabel)
                        .children(pair("Current", servers.current_label()))
                        .child(div().text_color(p.c("subtle-foreground")).child("\u{2022}"))
                        .children(pair("Default", servers.default_label())),
                )
                .child(
                    div()
                        .id("servers-refresh")
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(28.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(p.c("interactive-hover")))
                        .child(if busy {
                            pc_ui::WorkingMark::new(p.c("muted-foreground"))
                                .small()
                                .box_size(16.)
                                .into_any_element()
                        } else {
                            Icon::new("refresh")
                                .size(16.)
                                .color(p.c("muted-foreground"))
                                .into_any_element()
                        })
                        .when(!busy, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                this.probe_all(cx);
                                cx.notify();
                            }))
                        }),
                ),
        )
}

fn tone_color(tone: StatusTone, p: &pc_ui::palette::Palette) -> gpui_kit::Hsla {
    match tone {
        StatusTone::Success => p.c("status-success"),
        StatusTone::Warning => p.c("status-warning"),
        StatusTone::Error => p.c("status-error"),
        StatusTone::Info => p.c("status-info"),
        StatusTone::Muted => p.c("muted-foreground"),
    }
}

/// The rows (`ServerList`, touch layout): `px-3 py-1`, `space-y-1`.
fn list(servers: &Servers, cx: &Context<Shell>) -> impl IntoElement {
    let rows = servers
        .items()
        .into_iter()
        .map(|item| row(&item, servers, cx).into_any_element());
    div()
        .id("server-list")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(12.))
        .py(px(4.))
        .child(div().flex().flex_col().gap_1().children(rows))
}

/// One server (`ServerRow`, `layout="touch"`): dot, name · route [Current], status, address;
/// the star and the actions button on the right.
fn row(item: &ServerListItem, servers: &Servers, cx: &Context<Shell>) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let refreshing = servers.in_flight > 0;
    let pending = servers.switching.as_deref() == Some(item.id.as_str());
    let blocked = item.status.is_blocked();
    let tone = tone_color(item.status.tone(), p);
    let mut status = item.status.label().to_owned();
    if let Some(ms) = item.latency_ms.filter(|_| {
        matches!(
            item.status,
            hosts::ServerStatus::Connected | hosts::ServerStatus::Reachable
        )
    }) {
        status.push_str(&format!(" \u{b7} {ms}ms"));
    }
    if refreshing && item.status != hosts::ServerStatus::Checking {
        status.push_str(" \u{b7} checking");
    }
    let dot = div()
        .flex_none()
        .mt(px(6.))
        .size(px(8.))
        .rounded_full()
        .when(item.status.tone() == StatusTone::Muted, |d| {
            d.bg(p.c("muted-foreground").opacity(0.4))
        })
        .when(item.status.tone() != StatusTone::Muted, |d| d.bg(tone));
    let route = item.active_route.as_ref().or(item.routes.first());
    let name_line = div()
        .flex()
        .flex_wrap()
        .min_w_0()
        .items_center()
        .gap_x(px(6.))
        .child(
            div()
                .min_w_0()
                .truncate()
                .typo(Typo::UiLabel)
                .medium()
                .text_color(p.c("foreground"))
                .child(item.label.clone()),
        )
        .when_some(route, |d, route| {
            d.child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(16.))
                            .line_height(px(24.))
                            .text_color(p.c("subtle-foreground"))
                            .child("\u{b7}"),
                    )
                    .child(
                        div()
                            .truncate()
                            .typo(Typo::Micro)
                            .text_color(p.c("muted-foreground"))
                            .child(route.label()),
                    ),
            )
        })
        .when(item.is_current, |d| {
            d.child(
                div()
                    .flex_none()
                    .px_1()
                    .pb(px(1.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.c("border").opacity(0.5))
                    .bg(p.c("muted"))
                    .text_size(px(12.))
                    .line_height(px(12.))
                    .text_color(p.c("muted-foreground"))
                    .child("Current"),
            )
        });
    let body = div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_start()
        .gap_2()
        .when(pending, |d| {
            d.child(pc_ui::WorkingMark::new(p.c("muted-foreground")).box_size(16.))
        })
        .child(dot)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(name_line)
                .child(
                    div()
                        .truncate()
                        .typo(Typo::Meta)
                        .text_color(tone)
                        .child(status),
                )
                .when_some(item.display_address().map(str::to_owned), |d, address| {
                    d.child(
                        div()
                            .truncate()
                            .font_family(SharedString::from(Ui::get(cx).fonts.mono.clone()))
                            .typo(Typo::Meta)
                            .text_color(p.c("subtle-foreground"))
                            .child(address),
                    )
                }),
        );
    let switchable = !item.is_current && servers.switching.is_none();
    let id = item.id.clone();
    let main = div()
        .id(SharedString::from(format!("server-{}", item.id)))
        .flex()
        .flex_1()
        .min_w_0()
        .rounded(px(6.))
        .when(servers.switching.is_some() && !item.is_current, |d| {
            d.opacity(0.7)
        })
        .when(switchable, |d| {
            d.cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.switch_server(&id, cx)))
        })
        .child(body);
    let default_disabled = !item.is_default && blocked;
    let star_id = item.id.clone();
    let star = div()
        .id(SharedString::from(format!("server-default-{}", item.id)))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(44.))
        .rounded(px(6.))
        .when(default_disabled, |d| d.opacity(0.4))
        .when(!default_disabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(p.c("interactive-hover")))
                .on_click(cx.listener(move |this, _, _, cx| this.set_default_server(&star_id, cx)))
        })
        .child(
            Icon::new(if item.is_default { "star-fill" } else { "star" })
                .size(16.)
                .color(if item.is_default {
                    p.c("primary")
                } else {
                    p.c("subtle-foreground")
                }),
        )
        // An HTML `title`.
        .title(if item.is_default {
            "Default"
        } else {
            "Set as default"
        });
    let more_id = item.id.clone();
    let more = div()
        .id(SharedString::from(format!("server-more-{}", item.id)))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(44.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(p.c("interactive-hover")))
        .child(Icon::new("more").size(16.).color(p.c("subtle-foreground")))
        .on_click(cx.listener(move |this, e: &gpui_kit::ClickEvent, _, cx| {
            this.servers.row_menu = Some((more_id.clone(), e.position()));
            cx.notify();
        }));
    div()
        .flex()
        .flex_col()
        .gap_2()
        .overflow_hidden()
        .rounded(px(12.))
        .px(px(14.))
        .py(px(12.))
        .map(|d| {
            if item.is_current {
                // `bg-[var(--interactive-selection)]/25`.
                d.bg(p.c("interactive-selection").opacity(0.25))
            } else {
                d.bg(p.c("surface-elevated"))
            }
        })
        .child(
            div()
                .flex()
                .min_w_0()
                .flex_1()
                .items_start()
                .gap_2()
                .child(main)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .child(star)
                        .child(more),
                ),
        )
}

/// A row's actions: switch (or "Current server"). React's "Open in new window" waits for
/// multi-window support.
fn row_menu(servers: &Servers, cx: &Context<Shell>) -> Option<AnyElement> {
    let (id, at) = servers.row_menu.clone()?;
    let item = servers.items().into_iter().find(|i| i.id == id)?;
    let p = &Ui::get(cx).palette;
    let enabled = !item.is_current && servers.switching.is_none();
    let label = if item.is_current {
        "Current server"
    } else {
        "Switch to this server"
    };
    let entry = div()
        .id("server-row-switch")
        .flex()
        .items_center()
        .px_2()
        .py(px(6.))
        .rounded(px(6.))
        .typo(Typo::UiLabel)
        .text_color(p.c("foreground"))
        .when(!enabled, |d| d.opacity(0.5))
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(p.c("interactive-hover")))
                .on_click(cx.listener(move |this, _, _, cx| this.switch_server(&id, cx)))
        })
        .child(label);
    let menu = pc_ui::popover::surface(p, None)
        .id("server-row-menu")
        .min_w(px(180.))
        .p_1()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(entry);
    Some(
        deferred(
            anchored()
                .position(at)
                .anchor(gpui_kit::Anchor::TopRight)
                .snap_to_window_with_margin(px(8.))
                .child(pc_ui::popover::appear("server-row-popup", menu)),
        )
        .with_priority(3)
        .into_any_element(),
    )
}

/// "Add server" across the bottom (`border-t`, `px-2 py-2`).
fn add_row(cx: &Context<Shell>) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    div()
        .flex_none()
        .border_t_1()
        .border_color(p.c("interactive-border"))
        .child(
            div()
                .id("server-add")
                .group("server-add")
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .p_2()
                .cursor_pointer()
                .text_color(p.c("muted-foreground"))
                .hover(|s| {
                    s.text_color(p.c("foreground"))
                        .bg(p.c("interactive-hover").opacity(0.3))
                })
                .child(
                    Icon::new("add")
                        .size(16.)
                        .color(p.c("muted-foreground"))
                        .group_hover_color("server-add", p.c("foreground")),
                )
                .child(div().typo(Typo::UiLabel).child("Add server"))
                .on_click(cx.listener(|this, _, window, cx| this.open_add_server(window, cx))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_labels_match_the_header() {
        assert_eq!(compact_label("Local"), "Local");
        assert_eq!(compact_label("Build box"), "Build box");
        assert_eq!(compact_label("Studio machine"), "Studio mac...");
        assert_eq!(compact_label("my big server"), "my big...");
        assert_eq!(compact_label("averyveryverylongname"), "averyvery...");
    }

    #[test]
    fn platform_icons_follow_the_metadata() {
        let m = serde_json::json!({"serverPlatform": "linux", "serverDistribution": "ubuntu"});
        assert_eq!(platform_icon(Some(&m)).name, "ubuntu-fill");
        let m = serde_json::json!({"serverPlatform": "win32"});
        assert_eq!(platform_icon(Some(&m)).name, "windows");
        let m = serde_json::json!({"deploymentKind": "docker", "serverPlatform": "linux"});
        assert_eq!(platform_icon(Some(&m)).name, "docker");
        assert_eq!(platform_icon(None).name, "server");
    }
}
