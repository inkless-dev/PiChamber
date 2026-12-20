//! The composer's plugin toggles and extension controls (`ComposerPluginToggles.tsx`,
//! `plugins/composerToggles.ts`, `plugins/extensionControls.ts`, `plugins/sessionStore.ts`).
//!
//! - Plugin toggles: each enabled plugin's `composerToggles` whose state key is boolean. A
//!   toggle reads the session's own value (`GET /api/pi/plugins/sessions/:id`), else the
//!   plugin's resolved state. Until the session's values are read the toggles show defaults
//!   and take no clicks. A flip shows at once, is written with `PUT`, and is rolled back if the
//!   write fails; a value equal to the default clears the session's own value.
//! - Extension controls: the session's `extensionControls`. A click asks for the next value
//!   (`POST /api/pi/extensions/control`, never retried) and shows it until the extension's
//!   `extension.control` event catches up, the call reports nothing ran, or 8 s pass.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Context, Hsla, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, div, px,
};
use pc_protocol::extension::{ComposerControl, ComposerControlKind};
use pc_protocol::plugins::{PluginComposerToggle, PluginOverrides, PluginStateValue, PluginView};
use pc_ui::{Icon, Palette, Tip, TipContent, Typo, TypoExt, Ui};
use serde_json::Value;

use crate::shell::Shell;

/// `PENDING_MS`: how long a click's value shows before the extension must have confirmed it.
pub const CONTROL_PENDING: Duration = Duration::from_secs(8);
/// `MAX_STEPPED_OPTIONS`: longer cycles (and menus) open a list instead of stepping.
const MAX_STEPPED_OPTIONS: usize = 3;

/// One plugin toggle as this session has it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToggleItem {
    pub plugin_id: String,
    pub toggle: PluginComposerToggle,
    pub on: bool,
    pub default_on: bool,
}

/// `listComposerToggles`.
pub fn list_toggles(plugins: &[PluginView], overrides: &PluginOverrides) -> Vec<ToggleItem> {
    plugins
        .iter()
        .filter(|p| p.enabled)
        .flat_map(|p| {
            p.contributes.composer_toggles.iter().filter_map(move |t| {
                if p.state_schema.get(&t.state).map(|f| f.kind.as_str()) != Some("boolean") {
                    return None;
                }
                let default_on = p.state.get(&t.state) == Some(&PluginStateValue::Bool(true));
                let own = overrides.get(&p.id).and_then(|o| o.get(&t.state));
                let on = match own {
                    Some(PluginStateValue::Bool(b)) => *b,
                    _ => default_on,
                };
                Some(ToggleItem {
                    plugin_id: p.id.clone(),
                    toggle: t.clone(),
                    on,
                    default_on,
                })
            })
        })
        .collect()
}

/// A toggle's or cycle's value; an action has none.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlValue {
    Bool(bool),
    Text(String),
    None,
}

impl ControlValue {
    pub(crate) fn json(&self) -> Option<Value> {
        match self {
            Self::Bool(b) => Some(Value::Bool(*b)),
            Self::Text(s) => Some(Value::String(s.clone())),
            Self::None => None,
        }
    }
}

/// The extension's own value.
pub fn control_value(c: &ComposerControl) -> ControlValue {
    match &c.kind {
        ComposerControlKind::Toggle { value, .. } => ControlValue::Bool(*value),
        ComposerControlKind::Cycle { value: Some(v), .. } => ControlValue::Text(v.clone()),
        _ => ControlValue::None,
    }
}

/// `controlHasValue`.
pub fn has_value(c: &ComposerControl) -> bool {
    matches!(
        c.kind,
        ComposerControlKind::Toggle { .. } | ComposerControlKind::Cycle { .. }
    )
}

/// `controlOpensList`.
pub fn opens_list(c: &ComposerControl) -> bool {
    match &c.kind {
        ComposerControlKind::Menu { .. } => true,
        ComposerControlKind::Cycle { options, .. } => options.len() > MAX_STEPPED_OPTIONS,
        _ => false,
    }
}

/// `shownControlValue`: the value on its way, else the extension's.
pub fn shown(c: &ComposerControl, pending: Option<&ControlValue>) -> ControlValue {
    if !has_value(c) {
        return ControlValue::None;
    }
    pending.cloned().unwrap_or_else(|| control_value(c))
}

/// `nextControlValue`: a toggle flips, a cycle steps (wrapping), an action asks for nothing.
pub fn next_value(c: &ComposerControl, shown: &ControlValue) -> ControlValue {
    match &c.kind {
        ComposerControlKind::Toggle { .. } => {
            ControlValue::Bool(*shown != ControlValue::Bool(true))
        }
        ComposerControlKind::Cycle { options, .. } => {
            let at = options
                .iter()
                .position(|o| ControlValue::Text(o.value.clone()) == *shown);
            let next = at.map_or(0, |i| (i + 1) % options.len());
            options
                .get(next)
                .map_or(ControlValue::None, |o| ControlValue::Text(o.value.clone()))
        }
        _ => ControlValue::None,
    }
}

/// `controlPillText`: a cycle's current option, else the control's label.
pub fn pill_text(c: &ComposerControl, shown: &ControlValue) -> String {
    if let (ComposerControlKind::Cycle { options, .. }, ControlValue::Text(v)) = (&c.kind, shown)
        && let Some(o) = options.iter().find(|o| &o.value == v)
    {
        return o.label.clone();
    }
    c.label.clone()
}

/// `controlAccessibleName`: `Mode: Balance` for a cycle, the label otherwise.
pub fn accessible_name(c: &ComposerControl, shown: &ControlValue) -> String {
    let option = pill_text(c, shown);
    match c.kind {
        ComposerControlKind::Cycle { .. } if option != c.label => format!("{}: {option}", c.label),
        _ => c.label.clone(),
    }
}

/// `controlHintText`: the tooltip's second line, what a click does.
pub fn hint_text(c: &ComposerControl, shown: &ControlValue) -> String {
    match &c.kind {
        ComposerControlKind::Toggle { .. } if *shown == ControlValue::Bool(true) => {
            "On. Click to turn off".into()
        }
        ComposerControlKind::Toggle { .. } => "Off. Click to turn on".into(),
        ComposerControlKind::Action { command } => format!("Runs /{command}"),
        ComposerControlKind::Menu { .. } | ComposerControlKind::Unknown => String::new(),
        ComposerControlKind::Cycle { options, .. } => {
            if opens_list(c) {
                return "Click to choose".into();
            }
            let next = next_value(c, shown);
            options
                .iter()
                .find(|o| matches!(&next, ControlValue::Text(v) if *v == o.value))
                .map(|o| format!("Next: {}", o.label))
                .unwrap_or_default()
        }
    }
}

/// `sessionStateText`: a toggle's state here and, when it differs, its default.
fn session_state_text(item: &ToggleItem) -> String {
    let here = if item.on {
        "On for this session"
    } else {
        "Off for this session"
    };
    if item.on == item.default_on {
        here.into()
    } else {
        format!(
            "{here}, {} by default",
            if item.default_on { "on" } else { "off" }
        )
    }
}

/// The pills' tooltip: `side="top"`, after 600 ms.
const PILL_TIP: pc_ui::Placement = pc_ui::Placement::new(pc_ui::Side::Top, 0.).delayed(600);

/// `resolvePluginIcon` / `resolveExtensionControlIcon`: the sprite names a manifest may use.
fn plugin_icon(name: Option<&str>, filled: bool, fallback: bool) -> Option<&'static str> {
    const ICONS: [(&str, &str, &str); 8] = [
        ("artboard", "artboard", "artboard-fill"),
        ("robot-2", "robot-2", "robot-2-fill"),
        ("puzzle", "puzzle", "puzzle-fill"),
        ("lightbulb", "lightbulb", "lightbulb-fill"),
        ("shield-check", "shield-check", "shield-check-fill"),
        ("eye", "eye", "eye-fill"),
        ("brain", "brain", "brain-fill"),
        ("search", "search", "search-fill"),
    ];
    let pick = |n: &str| {
        ICONS
            .iter()
            .find(|(k, ..)| *k == n)
            .map(|(_, plain, fill)| if filled { *fill } else { *plain })
    };
    match name.and_then(pick) {
        Some(icon) => Some(icon),
        None if fallback => pick("puzzle"),
        None => None,
    }
}

/// What the composer row needs for one session: plugin lists per folder, the session's own
/// values, writes and clicks on their way.
#[derive(Default)]
pub struct State {
    /// `None` until a list loads for the folder (a failure keeps the last list).
    pub plugins: HashMap<String, Vec<PluginView>>,
    /// The session's own values once read.
    pub overrides: HashMap<String, PluginOverrides>,
    /// `(session, plugin, key)` writes on their way.
    pub writes: HashSet<(String, String, String)>,
    /// `(session, control)` → the value a click asked for, and when to stop showing it.
    pub clicks: HashMap<(String, String), (ControlValue, Instant)>,
}

impl State {
    pub fn toggles(&self, session: &str, directory: &str) -> Vec<(ToggleItem, bool)> {
        let Some(plugins) = self.plugins.get(directory) else {
            return Vec::new();
        };
        let known = self.overrides.get(session);
        let empty = PluginOverrides::new();
        list_toggles(plugins, known.unwrap_or(&empty))
            .into_iter()
            .map(|item| {
                let busy = known.is_none()
                    || self.writes.contains(&(
                        session.to_string(),
                        item.plugin_id.clone(),
                        item.toggle.state.clone(),
                    ));
                (item, busy)
            })
            .collect()
    }

    /// Show a flip at once; `None` when the toggle can't take it. Returns the value to write
    /// (`None` clears the session's own value) and the one to roll back to.
    pub fn begin_flip(
        &mut self,
        session: &str,
        item: &ToggleItem,
    ) -> Option<(Option<PluginStateValue>, Option<PluginStateValue>)> {
        let key = (
            session.to_string(),
            item.plugin_id.clone(),
            item.toggle.state.clone(),
        );
        if self.writes.contains(&key) {
            return None;
        }
        let overrides = self.overrides.get_mut(session)?;
        let next = !item.on;
        let stored = (next != item.default_on).then_some(PluginStateValue::Bool(next));
        let own = overrides.entry(item.plugin_id.clone()).or_default();
        let before = own.get(&item.toggle.state).cloned();
        set_own(own, &item.toggle.state, stored.clone());
        self.writes.insert(key);
        Some((stored, before))
    }

    /// The write's answer is authoritative for its key; a failure restores `before`.
    pub fn end_flip(
        &mut self,
        session: &str,
        plugin: &str,
        key: &str,
        result: Result<BTreeMap<String, PluginStateValue>, ()>,
        before: Option<PluginStateValue>,
    ) {
        self.writes
            .remove(&(session.to_string(), plugin.to_string(), key.to_string()));
        let Some(overrides) = self.overrides.get_mut(session) else {
            return;
        };
        let own = overrides.entry(plugin.to_string()).or_default();
        let value = match result {
            Ok(answer) => answer.get(key).cloned(),
            Err(()) => before,
        };
        set_own(own, key, value);
        if own.is_empty() {
            overrides.remove(plugin);
        }
    }

    /// The value a click shows, dropping clicks the extension caught up with or that timed out.
    pub fn shown(&mut self, session: &str, c: &ComposerControl, now: Instant) -> ControlValue {
        let key = (session.to_string(), c.id.clone());
        if let Some((value, until)) = self.clicks.get(&key)
            && (now >= *until || control_value(c) == *value)
        {
            self.clicks.remove(&key);
        }
        shown(c, self.clicks.get(&key).map(|(v, _)| v))
    }

    pub fn busy(&self, session: &str, control: &str) -> bool {
        self.clicks
            .contains_key(&(session.to_string(), control.to_string()))
    }

    /// The click to send, or `None` (busy, or the value is already set).
    /// `choice`: a value picked from the control's list (a cycle option or a menu item's id);
    /// `None` asks for the next value.
    pub fn begin_click(
        &mut self,
        session: &str,
        c: &ComposerControl,
        choice: Option<ControlValue>,
        now: Instant,
    ) -> Option<Option<Value>> {
        if self.busy(session, &c.id) {
            return None;
        }
        let shown = self.shown(session, c, now);
        let next = choice.unwrap_or_else(|| next_value(c, &shown));
        if has_value(c) && next == control_value(c) {
            return None;
        }
        // A menu item has no value to show while it runs.
        let shows = if has_value(c) {
            next.clone()
        } else {
            ControlValue::None
        };
        self.clicks.insert(
            (session.to_string(), c.id.clone()),
            (shows, now + CONTROL_PENDING),
        );
        Some(next.json())
    }

    /// The call answered: nothing ran (no event will come), an action finished, or it failed.
    pub fn end_click(&mut self, session: &str, control: &str, ran: Result<bool, ()>, valued: bool) {
        if !matches!(ran, Ok(true)) || !valued {
            self.clicks
                .remove(&(session.to_string(), control.to_string()));
        }
    }
}

fn set_own(own: &mut BTreeMap<String, PluginStateValue>, key: &str, v: Option<PluginStateValue>) {
    match v {
        Some(v) => {
            own.insert(key.to_string(), v);
        }
        None => {
            own.remove(key);
        }
    }
}

/// Pill colours: on (tinted fill, `primary-base` text), off (`subtle-foreground`, fill on
/// hover), neutral (cycles and actions, `muted-foreground`).
#[derive(Clone, Copy)]
enum Look {
    On,
    Off,
    Neutral,
}

fn pill(
    id: gpui_kit::SharedString,
    look: Look,
    icon: Option<&'static str>,
    text: String,
    chevron: bool,
    p: &Palette,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let (fg, bg, hover_fg, hover_bg): (Hsla, Option<Hsla>, Hsla, Hsla) = match look {
        Look::On if p.dark => (
            p.c("primary-base"),
            Some(p.c("primary-base/16")),
            p.c("primary-base"),
            p.c("primary-base/22"),
        ),
        Look::On => (
            p.c("primary-base"),
            Some(pc_ui::popover::mix(
                p.c("primary-base"),
                p.c("background"),
                0.10,
            )),
            p.c("primary-base"),
            pc_ui::popover::mix(p.c("primary-base"), p.c("background"), 0.16),
        ),
        Look::Off => (
            p.c("subtle-foreground"),
            None,
            p.c("muted-foreground"),
            p.c("interactive-hover"),
        ),
        Look::Neutral => (
            p.c("muted-foreground"),
            None,
            p.c("foreground"),
            p.c("interactive-hover"),
        ),
    };
    let group = id.clone();
    let icon_el = |name: &'static str| {
        Icon::new(name)
            .size(14.)
            .color(fg)
            .group_hover_color(group.clone(), hover_fg)
    };
    div()
        .id(id.clone())
        .group(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(24.))
        .px_2()
        .when(chevron, |d| d.pr(px(6.)))
        .rounded_full()
        .cursor_pointer()
        .text_color(fg)
        .when_some(bg, |d, bg| d.bg(bg))
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .when_some(icon, |d, icon| d.child(icon_el(icon)))
        .child(div().typo(Typo::Meta).whitespace_nowrap().child(text))
        .when(chevron, |d| {
            d.child(div().ml(px(-2.)).child(icon_el("arrow-down-s")))
        })
}

/// The row of pills after the model and thinking triggers (`ml-1.5`, `gap-x-1`), for the
/// open session or the draft: its toggles, and its controls with the value each shows.
pub fn render(
    toggles: Vec<(ToggleItem, bool)>,
    controls: &[(ComposerControl, ControlValue)],
    ui: &crate::model_controls::Controls,
    cx: &Context<Shell>,
) -> Option<impl IntoElement + use<>> {
    let p = &Ui::get(cx).palette;
    if toggles.is_empty() && controls.is_empty() {
        return None;
    }
    let mut pills = Vec::new();
    for (item, _busy) in toggles {
        let look = if item.on { Look::On } else { Look::Off };
        let icon = plugin_icon(item.toggle.icon.as_deref(), item.on, true);
        let id = format!("plugin-{}-{}", item.plugin_id, item.toggle.id);
        let flip = item.clone();
        pills.push(
            pill(id.into(), look, icon, item.toggle.label.clone(), false, p)
                .tip_content(
                    TipContent::text(
                        item.toggle
                            .description
                            .clone()
                            .unwrap_or_else(|| item.toggle.label.clone()),
                    )
                    .muted_line(session_state_text(&item), Typo::Meta),
                    PILL_TIP,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.flip_plugin_toggle(&flip, cx)))
                .into_any_element(),
        );
    }
    for (c, shown) in controls {
        if matches!(c.kind, ComposerControlKind::Unknown) {
            continue;
        }
        let shown = shown.clone();
        let on = matches!(c.kind, ComposerControlKind::Toggle { .. })
            && shown == ControlValue::Bool(true);
        let look = match c.kind {
            ComposerControlKind::Toggle { .. } if on => Look::On,
            ComposerControlKind::Toggle { .. } => Look::Off,
            _ => Look::Neutral,
        };
        let icon = plugin_icon(c.icon.as_deref(), on, false);
        let list = opens_list(c);
        let control = c.clone();
        let hint = hint_text(c, &shown);
        let tip = TipContent::text(
            c.description
                .clone()
                .unwrap_or_else(|| accessible_name(c, &shown)),
        );
        let tip = if hint.is_empty() {
            tip
        } else {
            tip.muted_line(hint, Typo::Meta)
        };
        let el = pill(
            format!("ext-{}", c.id).into(),
            look,
            icon,
            pill_text(c, &shown),
            list,
            p,
        )
        .tip_content(tip, PILL_TIP);
        let el =
            if list {
                let anchor = std::rc::Rc::clone(
                    ui.control_anchors
                        .borrow_mut()
                        .entry(c.id.clone())
                        .or_default(),
                );
                let id = c.id.clone();
                el.relative()
                    .child(crate::model_controls::anchor_probe(&anchor))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_control_list(&id, window, cx)
                    }))
            } else {
                el.on_click(cx.listener(move |this, _, _, cx| this.run_control(&control, None, cx)))
            };
        pills.push(el.into_any_element());
    }
    Some(
        // The footer row's `gap-x-1.5` plus the toggles' own `ml-1.5`.
        div()
            .ml(px(12.))
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .children(pills),
            ),
    )
}

/// A pill's list (`ExtensionControlList`): a menu's items with separators and descriptions,
/// or a long cycle's options with the shown one checked. `min-w-44 max-w-72`, `p-1`.
pub fn list(
    control: &ComposerControl,
    shown: &ControlValue,
    cx: &Context<Shell>,
) -> gpui_kit::AnyElement {
    use pc_protocol::extension::ComposerControlMenuEntry;
    let p = &Ui::get(cx).palette;
    let hover = p.c("interactive-hover");
    let item = |key: String, enabled: bool| {
        div()
            .id(gpui_kit::SharedString::from(key))
            .flex()
            .flex_col()
            .items_start()
            .rounded(px(8.))
            .px_2()
            .py_1()
            .typo(Typo::UiLabel)
            .text_color(p.c("foreground"))
            .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
            .when(!enabled, |d| d.opacity(0.5))
    };
    let mut rows: Vec<gpui_kit::AnyElement> = Vec::new();
    match &control.kind {
        ComposerControlKind::Menu { items } => {
            for (i, entry) in items.iter().enumerate() {
                match entry {
                    ComposerControlMenuEntry::Separator(_) => rows.push(
                        div()
                            .mx(px(-4.))
                            .my(px(2.))
                            .h(px(1.))
                            .bg(p.c("border"))
                            .into_any_element(),
                    ),
                    ComposerControlMenuEntry::Item(it) => {
                        let enabled = it.disabled != Some(true);
                        let (c, value) = (control.clone(), it.id.clone());
                        rows.push(
                            item(format!("menu-{}-{i}", control.id), enabled)
                                .child(it.label.clone())
                                .when_some(it.description.clone(), |d, desc| {
                                    d.child(
                                        div()
                                            .typo(Typo::Meta)
                                            .text_color(p.c("muted-foreground"))
                                            .child(desc),
                                    )
                                })
                                .when(enabled, |d| {
                                    d.on_click(cx.listener(move |this, _, window, cx| {
                                        this.pick_control(
                                            &c,
                                            ControlValue::Text(value.clone()),
                                            window,
                                            cx,
                                        )
                                    }))
                                })
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        ComposerControlKind::Cycle { options, .. } => {
            let selection = p.c("interactive-selection");
            let selection_fg = p.c("interactive-selection-foreground");
            for o in options {
                let checked = *shown == ControlValue::Text(o.value.clone());
                let (c, value) = (control.clone(), o.value.clone());
                rows.push(
                    item(format!("opt-{}-{}", control.id, o.value), true)
                        .relative()
                        .pr(px(32.))
                        .when(checked, |d| d.bg(selection).text_color(selection_fg))
                        .child(o.label.clone())
                        .when(checked, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .right(px(8.))
                                    .top_0()
                                    .bottom_0()
                                    .flex()
                                    .items_center()
                                    .child(Icon::new("check").size(12.).color(p.c("primary"))),
                            )
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick_control(&c, ControlValue::Text(value.clone()), window, cx)
                        }))
                        .into_any_element(),
                );
            }
        }
        _ => {}
    }
    pc_ui::popover::surface(p, None)
        .id("control-list")
        .min_w(px(176.))
        .max_w(px(288.))
        .p_1()
        .flex()
        .flex_col()
        .occlude()
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation()
        })
        .children(rows)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_protocol::extension::ComposerControlOption;
    use pc_protocol::plugins::{PluginContributes, PluginStateField};

    fn plugin(on: bool) -> PluginView {
        PluginView {
            id: "subagents".into(),
            name: "Sub-agents".into(),
            enabled: true,
            state: [("on".to_string(), PluginStateValue::Bool(on))].into(),
            state_schema: [(
                "on".to_string(),
                PluginStateField {
                    kind: "boolean".into(),
                    label: None,
                },
            )]
            .into(),
            contributes: PluginContributes {
                composer_toggles: vec![PluginComposerToggle {
                    id: "subagents".into(),
                    state: "on".into(),
                    label: "Sub-agents".into(),
                    icon: Some("robot-2".into()),
                    description: None,
                }],
                other: BTreeMap::new(),
            },
            other: BTreeMap::new(),
        }
    }

    fn cycle() -> ComposerControl {
        let opt = |v: &str| ComposerControlOption {
            value: v.into(),
            label: v.to_uppercase(),
            command: format!("c {v}"),
        };
        ComposerControl {
            id: "mode".into(),
            label: "Mode".into(),
            description: None,
            icon: None,
            kind: ComposerControlKind::Cycle {
                options: vec![opt("a"), opt("b"), opt("c")],
                value: Some("c".into()),
            },
        }
    }

    #[test]
    fn tooltip_copy_names_the_option_and_what_a_click_does() {
        let c = cycle();
        let shown = ControlValue::Text("c".into());
        assert_eq!(accessible_name(&c, &shown), "Mode: C");
        assert_eq!(hint_text(&c, &shown), "Next: A");
        let mut t = cycle();
        t.kind = ComposerControlKind::Toggle {
            value: true,
            command: "t".into(),
        };
        assert_eq!(accessible_name(&t, &ControlValue::Bool(true)), "Mode");
        assert_eq!(
            hint_text(&t, &ControlValue::Bool(true)),
            "On. Click to turn off"
        );
        t.kind = ComposerControlKind::Action {
            command: "go".into(),
        };
        assert_eq!(hint_text(&t, &ControlValue::None), "Runs /go");
    }

    #[test]
    fn toggles_follow_the_session_then_the_default() {
        let plugins = vec![plugin(true)];
        let t = list_toggles(&plugins, &PluginOverrides::new());
        assert!(t[0].on && t[0].default_on);
        let own: PluginOverrides = [(
            "subagents".to_string(),
            [("on".to_string(), PluginStateValue::Bool(false))].into(),
        )]
        .into();
        assert!(!list_toggles(&plugins, &own)[0].on);
        let mut disabled = plugin(true);
        disabled.enabled = false;
        assert!(list_toggles(&[disabled], &own).is_empty());
    }

    #[test]
    fn a_flip_back_to_the_default_clears_and_a_failure_rolls_back() {
        let mut s = State::default();
        s.plugins.insert("/d".into(), vec![plugin(true)]);
        // Unknown session values: no clicks.
        let (item, busy) = s.toggles("s", "/d").remove(0);
        assert!(busy);
        assert!(s.begin_flip("s", &item).is_none());
        s.overrides.insert("s".into(), PluginOverrides::new());
        let (item, _) = s.toggles("s", "/d").remove(0);
        let (stored, before) = s.begin_flip("s", &item).unwrap();
        assert_eq!(stored, Some(PluginStateValue::Bool(false)));
        assert!(!s.toggles("s", "/d")[0].0.on);
        assert!(s.begin_flip("s", &item).is_none(), "one write at a time");
        s.end_flip("s", "subagents", "on", Err(()), before);
        assert!(s.toggles("s", "/d")[0].0.on);
        assert!(!s.toggles("s", "/d")[0].1);
    }

    #[test]
    fn cycles_step_and_wrap_and_toggles_flip() {
        let c = cycle();
        assert_eq!(
            next_value(&c, &control_value(&c)),
            ControlValue::Text("a".into())
        );
        assert_eq!(pill_text(&c, &ControlValue::Text("b".into())), "B");
        assert!(!opens_list(&c));
        let t = ComposerControl {
            kind: ComposerControlKind::Toggle {
                value: false,
                command: "x".into(),
            },
            ..c
        };
        assert_eq!(next_value(&t, &control_value(&t)), ControlValue::Bool(true));
    }

    #[test]
    fn a_click_shows_until_the_extension_catches_up() {
        let mut s = State::default();
        let mut c = cycle();
        let now = Instant::now();
        assert_eq!(
            s.begin_click("s", &c, None, now),
            Some(Some(Value::String("a".into())))
        );
        assert_eq!(s.shown("s", &c, now), ControlValue::Text("a".into()));
        assert!(s.begin_click("s", &c, None, now).is_none(), "busy");
        s.end_click("s", "mode", Ok(true), true);
        assert!(s.busy("s", "mode"), "waits for the event");
        c.kind = ComposerControlKind::Cycle {
            options: match c.kind {
                ComposerControlKind::Cycle { options, .. } => options,
                _ => unreachable!(),
            },
            value: Some("a".into()),
        };
        assert_eq!(s.shown("s", &c, now), ControlValue::Text("a".into()));
        assert!(!s.busy("s", "mode"));
    }

    #[test]
    fn a_click_times_out() {
        let mut s = State::default();
        let c = cycle();
        let now = Instant::now();
        s.begin_click("s", &c, None, now);
        assert_eq!(
            s.shown("s", &c, now + CONTROL_PENDING),
            ControlValue::Text("c".into())
        );
    }

    #[test]
    fn unknown_icons_fall_back_only_for_plugins() {
        assert_eq!(
            plugin_icon(Some("robot-2"), true, true),
            Some("robot-2-fill")
        );
        assert_eq!(plugin_icon(Some("nope"), false, true), Some("puzzle"));
        assert_eq!(plugin_icon(Some("nope"), false, false), None);
    }
}
