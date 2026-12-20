//! Server list view model: port of `desktopHostToServerListItem`,
//! `sortServerListItems`, the status vocabulary and `resolveQuietStatus`
//! (`packages/ui/src/lib/servers/serverViewModel.ts`).
//!
//! Relay probing is out of scope, so a probe snapshot never carries `via`
//! and no route is ever the active relay route.

use std::collections::HashMap;

use super::url::{hostname, redact_sensitive_url};
use super::{DesktopHost, HostsConfig, LOCAL_HOST_ID, ProbeResult, ProbeStatus};

/// `ServerStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerStatus {
    Checking,
    Connected,
    Reachable,
    Offline,
    SignInRequired,
    UpdateRequired,
    UpdateRecommended,
    Incompatible,
    WrongService,
    Unknown,
}

/// `ServerStatusTone`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Success,
    Warning,
    Error,
    Info,
    Muted,
}

impl ServerStatus {
    /// `SERVER_STATUS_META[..].label`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Checking => "Checking",
            Self::Connected => "Connected",
            Self::Reachable => "Reachable",
            Self::Offline => "Offline",
            Self::SignInRequired => "Sign-in required",
            Self::UpdateRequired => "Update required",
            Self::UpdateRecommended => "Update recommended",
            Self::Incompatible => "Incompatible",
            Self::WrongService => "Wrong service",
            Self::Unknown => "Unknown",
        }
    }

    pub fn tone(self) -> StatusTone {
        match self {
            Self::Connected => StatusTone::Success,
            Self::SignInRequired | Self::UpdateRecommended => StatusTone::Warning,
            Self::Offline | Self::UpdateRequired | Self::Incompatible | Self::WrongService => {
                StatusTone::Error
            }
            Self::Checking | Self::Reachable => StatusTone::Info,
            Self::Unknown => StatusTone::Muted,
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Checking => "Probing the server for reachability.",
            Self::Connected => "The server answered and accepted the saved credential.",
            Self::Reachable => "The server answered, but sign-in state is not verified.",
            Self::Offline => "The server did not answer.",
            Self::SignInRequired => "The server rejected the saved credential.",
            Self::UpdateRequired => "The server version is too old to connect.",
            Self::UpdateRecommended => "The server works, but a newer version is available.",
            Self::Incompatible => "The server version cannot work with this app.",
            Self::WrongService => "The address answered, but it is not a PiChamber server.",
            Self::Unknown => "This server has not been probed yet.",
        }
    }

    /// `isServerStatusBlocked`.
    pub fn is_blocked(self) -> bool {
        matches!(
            self,
            Self::Offline | Self::WrongService | Self::Incompatible
        )
    }
}

/// `probeStatusToServerStatus`.
pub fn probe_status_to_server_status(status: ProbeStatus) -> ServerStatus {
    match status {
        ProbeStatus::Ok => ServerStatus::Connected,
        ProbeStatus::Auth => ServerStatus::SignInRequired,
        ProbeStatus::UpdateRecommended => ServerStatus::UpdateRecommended,
        ProbeStatus::Incompatible => ServerStatus::Incompatible,
        ProbeStatus::WrongService => ServerStatus::WrongService,
        ProbeStatus::Unreachable => ServerStatus::Offline,
    }
}

/// `ServerRouteKind` (`relay` is shown for hosts that carry a relay).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteKind {
    Local,
    Lan,
    Tailscale,
    Relay,
    Tunnel,
    Direct,
}

impl RouteKind {
    /// `SERVER_ROUTE_LABELS`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "This computer",
            Self::Lan => "Local network",
            Self::Tailscale => "Tailscale",
            Self::Relay => "PiChamber Relay",
            Self::Tunnel => "Tunnel",
            Self::Direct => "Direct",
        }
    }
}

/// `ServerRoute`; `address` is already redacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerRoute {
    pub kind: RouteKind,
    pub address: Option<String>,
}

impl ServerRoute {
    pub fn label(&self) -> &'static str {
        self.kind.label()
    }
}

/// The last probe of one host (`ServerProbeSnapshot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeSnapshot {
    pub status: ProbeStatus,
    pub latency_ms: u64,
}

impl From<&ProbeResult> for ProbeSnapshot {
    fn from(result: &ProbeResult) -> Self {
        Self {
            status: result.status,
            latency_ms: result.latency_ms,
        }
    }
}

/// `ServerListItem`. Every string is safe to render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerListItem {
    pub id: String,
    /// Redacted (a label may itself be an address).
    pub label: String,
    pub is_current: bool,
    pub is_default: bool,
    pub is_local: bool,
    pub routes: Vec<ServerRoute>,
    pub active_route: Option<ServerRoute>,
    pub status: ServerStatus,
    pub latency_ms: Option<u64>,
    /// A probe is in flight; keep showing `status` with a subtle indicator.
    pub refreshing: bool,
    pub can_edit: bool,
    pub can_remove: bool,
}

impl ServerListItem {
    /// Text for the status chip, e.g. `Connected`.
    pub fn status_text(&self) -> &'static str {
        self.status.label()
    }

    /// `serverDisplayAddress`: active route first, then the first address.
    pub fn display_address(&self) -> Option<&str> {
        if let Some(address) = self
            .active_route
            .as_ref()
            .and_then(|r| r.address.as_deref())
        {
            return Some(address);
        }
        self.routes.iter().find_map(|r| r.address.as_deref())
    }
}

/// `classifyDirectRoute`.
pub fn classify_direct_route(raw_url: &str) -> RouteKind {
    let Some(host) = hostname(raw_url) else {
        return RouteKind::Direct;
    };
    if host.ends_with(".ts.net") {
        return RouteKind::Tailscale;
    }
    if host.ends_with(".trycloudflare.com") || host.ends_with(".cfargotunnel.com") {
        return RouteKind::Tunnel;
    }
    if is_lan_hostname(&host) {
        return RouteKind::Lan;
    }
    RouteKind::Direct
}

fn is_lan_hostname(host: &str) -> bool {
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        let [a, b, ..] = ip.octets();
        return a == 10
            || (a == 172 && (16..=31).contains(&b))
            || (a == 192 && b == 168)
            || (a == 169 && b == 254);
    }
    [".local", ".lan", ".home", ".internal"]
        .iter()
        .any(|suffix| host.ends_with(suffix))
}

/// Inputs that are not part of the saved config.
#[derive(Debug, Clone, Copy)]
pub struct ListContext<'a> {
    /// Origin of the local server, shown as the local route address.
    pub local_origin: Option<&'a str>,
    /// Id of the host the window is connected to (`LOCAL_HOST_ID` or a saved id).
    pub current_host_id: &'a str,
    /// Last probe per host id; absent means never probed.
    pub probes: &'a HashMap<String, ProbeSnapshot>,
    /// A probe cycle is running.
    pub probing: bool,
}

/// `buildLocalDesktopHost`.
pub fn local_host(local_origin: Option<&str>) -> DesktopHost {
    DesktopHost {
        id: LOCAL_HOST_ID.to_owned(),
        label: "Local".to_owned(),
        url: local_origin.unwrap_or_default().to_owned(),
        api_url: None,
        client_token: None,
        request_headers: Default::default(),
        server_id: None,
        relay: None,
    }
}

/// `desktopHostToServerListItem`.
pub fn host_to_list_item(
    host: &DesktopHost,
    ctx: &ListContext<'_>,
    default_id: &str,
) -> ServerListItem {
    let is_local = host.id == LOCAL_HOST_ID;
    let probe = ctx.probes.get(&host.id);
    let (status, latency_ms) = match probe {
        Some(snapshot) => (
            probe_status_to_server_status(snapshot.status),
            Some(snapshot.latency_ms),
        ),
        None if ctx.probing => (ServerStatus::Checking, None),
        None => (ServerStatus::Unknown, None),
    };
    let relay_only = host.relay.is_some() && host.api_url.is_none() && !is_local;

    let routes = if is_local {
        let origin = ctx.local_origin.unwrap_or(&host.url).trim();
        vec![ServerRoute {
            kind: RouteKind::Local,
            address: (!origin.is_empty()).then(|| redact_sensitive_url(origin)),
        }]
    } else if relay_only {
        vec![ServerRoute {
            kind: RouteKind::Relay,
            address: None,
        }]
    } else {
        let direct_url = host.api_url.as_deref().unwrap_or(&host.url);
        let direct = ServerRoute {
            kind: classify_direct_route(direct_url),
            address: Some(redact_sensitive_url(direct_url)),
        };
        if host.relay.is_some() {
            vec![
                direct,
                ServerRoute {
                    kind: RouteKind::Relay,
                    address: None,
                },
            ]
        } else {
            vec![direct]
        }
    };
    let active_route = (status == ServerStatus::Connected)
        .then(|| {
            routes
                .iter()
                .find(|r| r.kind != RouteKind::Relay)
                .or(routes.first())
                .cloned()
        })
        .flatten();

    ServerListItem {
        id: host.id.clone(),
        label: redact_sensitive_url(&host.label),
        is_current: host.id == ctx.current_host_id,
        is_default: host.id == default_id,
        is_local,
        routes,
        active_route,
        status,
        latency_ms,
        refreshing: ctx.probing,
        can_edit: !is_local && !relay_only,
        can_remove: !is_local,
    }
}

/// `sortServerListItems`: current first, then default, then by label
/// (case-insensitive, lowercase before uppercase on a tie, like ICU).
pub fn sort_server_list_items(items: &mut [ServerListItem]) {
    items.sort_by(|a, b| {
        b.is_current
            .cmp(&a.is_current)
            .then(b.is_default.cmp(&a.is_default))
            .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
            .then_with(|| b.label.cmp(&a.label))
    });
}

/// The whole list as `useDesktopServers` builds it: Local plus every saved
/// host, sorted.
pub fn server_list_items(config: &HostsConfig, ctx: &ListContext<'_>) -> Vec<ServerListItem> {
    let default_id = config.effective_default_id();
    let mut items: Vec<ServerListItem> = std::iter::once(local_host(ctx.local_origin))
        .chain(config.hosts.iter().cloned())
        .map(|host| host_to_list_item(&host, ctx, default_id))
        .collect();
    sort_server_list_items(&mut items);
    items
}
