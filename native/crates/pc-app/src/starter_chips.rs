//! The draft's starter chips (`DraftPresetChips`): the global then the project group, each
//! reorderable by dragging within itself, a remove button on a hovered chip, and the "+"
//! picker (`AddStarterPicker`) to pin a prompt template.
//!
//! Dragging follows dnd-kit's setup there: the mouse must move 8 px first (so a click still
//! inserts), the chip itself follows the pointer (translate only), the rest of its group
//! slides into `rectSortingStrategy`'s slots over 250 ms (`transform 250ms ease`), the
//! target is the chip whose centre is closest (`closestCenter`), and the list is reordered
//! once, on drop. The phone-only trash drop zone has no desktop counterpart.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    StatefulInteractiveElement, Styled, Window, canvas, deferred, div, px,
};
use pc_ui::motion::{Tween, curve};
use pc_ui::{Icon, Typo, TypoExt, Ui};

use crate::draft_starters::{Group, PinnableItem, ResolvedStarter};
use crate::shell::Shell;

/// dnd-kit `MouseSensor`'s `activationConstraint: { distance: 8 }`.
const DRAG_DISTANCE: f32 = 8.;
/// `useSortable`'s default `transition`: `transform 250ms ease`.
const SLIDE: Tween = Tween::ms(250, curve::CSS_EASE);

/// The chips and picker as the draft shows them (`useDraftStarters`' result).
pub struct StarterView {
    pub global: Vec<ResolvedStarter>,
    pub project: Vec<ResolvedStarter>,
    pub pinnable: Vec<PinnableItem>,
    pub has_project: bool,
}

impl StarterView {
    fn chip(&self, id: &str) -> Option<&ResolvedStarter> {
        self.global.iter().chain(&self.project).find(|c| c.id == id)
    }
}

/// A slide between two offsets.
#[derive(Debug, Clone, Copy)]
struct Slide {
    from: (f32, f32),
    to: (f32, f32),
    start: Instant,
}

impl Slide {
    fn at(&self, now: Instant) -> (f32, f32) {
        let t = SLIDE.at(now.saturating_duration_since(self.start));
        (
            self.from.0 + (self.to.0 - self.from.0) * t,
            self.from.1 + (self.to.1 - self.from.1) * t,
        )
    }

    fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= SLIDE.duration
    }
}

/// A press on a chip: a click until the mouse moves 8 px, then a drag.
#[derive(Debug, Clone)]
pub struct ChipDrag {
    id: String,
    group: Group,
    origin: Point<Pixels>,
    pointer: Point<Pixels>,
    /// Every chip's laid-out place when the drag began, in order.
    home: Vec<(String, Group, Bounds<Pixels>)>,
    active: bool,
    over: Option<String>,
}

/// The starter row's own state.
#[derive(Default)]
pub struct ChipsUi {
    /// Each chip's laid-out bounds, written while painting.
    pub bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    pub drag: Option<ChipDrag>,
    slides: HashMap<String, Slide>,
    /// The "+" picker, open, with its highlighted row (`cmdk`'s selected item).
    pub picker: Option<Option<usize>>,
}

impl ChipsUi {
    /// Where `id` is drawn now, relative to its place in the layout.
    fn offset(&self, id: &str, now: Instant) -> (f32, f32) {
        if let Some(d) = self.drag.as_ref().filter(|d| d.active && d.id == id) {
            return (
                f32::from(d.pointer.x - d.origin.x),
                f32::from(d.pointer.y - d.origin.y),
            );
        }
        self.slides.get(id).map_or((0., 0.), |s| s.at(now))
    }

    fn animating(&self, now: Instant) -> bool {
        self.slides.values().any(|s| !s.done(now))
    }

    /// Move each chip of the dragged one's group toward its slot for the current target.
    fn retarget(&mut self, now: Instant) {
        let Some(drag) = &self.drag else {
            return;
        };
        let group: Vec<(String, Bounds<Pixels>)> = drag
            .home
            .iter()
            .filter(|(_, g, _)| *g == drag.group)
            .map(|(id, _, b)| (id.clone(), *b))
            .collect();
        let active = group.iter().position(|(id, _)| *id == drag.id);
        let over = drag
            .over
            .as_ref()
            .and_then(|o| group.iter().position(|(id, _)| id == o));
        let shifts = match (active, over) {
            (Some(a), Some(o)) => rect_shifts(&group, a, o),
            _ => group.iter().map(|(id, _)| (id.clone(), (0., 0.))).collect(),
        };
        for (id, to) in shifts {
            if id == drag.id {
                continue;
            }
            let from = self.slides.get(&id).map_or((0., 0.), |s| s.at(now));
            if self.slides.get(&id).is_some_and(|s| s.to == to) || (from == to && to == (0., 0.)) {
                continue;
            }
            self.slides.insert(
                id,
                Slide {
                    from,
                    to,
                    start: now,
                },
            );
        }
    }
}

/// `closestCenter`: the candidate whose centre is nearest the dragged rect's centre (the first
/// on a tie).
pub fn closest_center(
    dragged: Bounds<Pixels>,
    candidates: &[(String, Group, Bounds<Pixels>)],
) -> Option<String> {
    let centre = |b: &Bounds<Pixels>| {
        (
            f32::from(b.origin.x) + f32::from(b.size.width) / 2.,
            f32::from(b.origin.y) + f32::from(b.size.height) / 2.,
        )
    };
    let (cx, cy) = centre(&dragged);
    let mut best: Option<(f32, &String)> = None;
    for (id, _, b) in candidates {
        let (x, y) = centre(b);
        let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, id));
        }
    }
    best.map(|(_, id)| id.clone())
}

/// `rectSortingStrategy` for every item but the dragged one: the offset from its rect to the
/// rect it takes once the dragged item moves from `active` to `over` (`arrayMove`).
pub fn rect_shifts(
    rects: &[(String, Bounds<Pixels>)],
    active: usize,
    over: usize,
) -> Vec<(String, (f32, f32))> {
    let mut moved: Vec<Bounds<Pixels>> = rects.iter().map(|(_, b)| *b).collect();
    let item = moved.remove(over);
    moved.insert(active, item);
    rects
        .iter()
        .zip(moved)
        .map(|((id, old), new)| {
            (
                id.clone(),
                (
                    f32::from(new.origin.x - old.origin.x),
                    f32::from(new.origin.y - old.origin.y),
                ),
            )
        })
        .collect()
}

/// The picker's rows for `query`: cmdk keeps rows scoring above 0 for value
/// `"{section} {label} {name}"`, best first (ties keep their order).
pub fn picker_rows<'a>(pinnable: &'a [PinnableItem], query: &str) -> Vec<&'a PinnableItem> {
    if query.is_empty() {
        return pinnable.iter().collect();
    }
    let mut scored: Vec<(f64, &PinnableItem)> = pinnable
        .iter()
        .map(|item| {
            let value = format!("prompt {} {}", item.label, item.name);
            (
                crate::command_score::command_score(value.trim(), query),
                item,
            )
        })
        .filter(|(score, _)| *score > 0.)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().map(|(_, item)| item).collect()
}

impl Shell {
    /// `useDraftStarters` for the open draft: `None` when the chips are hidden or there is
    /// nothing to show (no chips and nothing to pin).
    pub(crate) fn starter_view(&self) -> Option<StarterView> {
        use crate::draft_starters::{global_refs, pinnable, resolve_lists};
        let directory = &self.draft.as_ref()?.directory;
        let fallback = crate::starters_io::Starters::default();
        let starters = self.live.as_ref().map_or(&fallback, |l| &l.starters);
        if starters.hidden {
            return None;
        }
        let project = self.draft_project().map(|p| p.directory.clone());
        let prompts = starters
            .prompts
            .get(directory)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let authoritative = starters.authoritative.contains(directory);
        let global = global_refs(starters.global.as_deref());
        let project_refs = project
            .as_ref()
            .and_then(|p| starters.project.get(p))
            .cloned()
            .unwrap_or_default();
        let (global_chips, project_chips) =
            resolve_lists(&global, &project_refs, prompts, authoritative);
        let view = StarterView {
            pinnable: pinnable(prompts, &global, &project_refs),
            global: global_chips,
            project: project_chips,
            has_project: project.is_some(),
        };
        (!view.global.is_empty() || !view.project.is_empty() || !view.pinnable.is_empty())
            .then_some(view)
    }

    /// `onInsert`: a prompt puts `/name ` before the draft, a built-in its text.
    fn insert_chip(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chip) = self.starter_view().and_then(|v| v.chip(id).cloned()) else {
            return;
        };
        let current = self.composer.read(cx).value().to_string();
        let edit = match chip.r#ref {
            crate::draft_starters::StarterRef::Text { .. } => {
                if chip.insert_text.trim().is_empty() {
                    return;
                }
                crate::draft::insert_starter(&current, &chip.insert_text)
            }
            crate::draft_starters::StarterRef::Prompt { .. } => {
                match crate::draft::insert_prompt_starter(&current, &chip.prompt_name) {
                    Some(edit) => edit,
                    None => return,
                }
            }
        };
        let (text, cursor) = edit;
        self.set_composer(&crate::composer_data::Edit { text, cursor }, window, cx);
        self.composer.update(cx, |s, cx| s.focus(window, cx));
    }

    /// The group's stored list (`globalRaw ?? DEFAULT_GLOBAL_STARTERS`, or the project's).
    fn starter_refs(
        &self,
        group: Group,
    ) -> Option<(Vec<crate::draft_starters::StarterRef>, Option<String>)> {
        let live = self.live.as_ref()?;
        match group {
            Group::Global => Some((
                crate::draft_starters::global_refs(live.starters.global.as_deref()),
                None,
            )),
            Group::Project => {
                let project = self.draft_project()?.directory.clone();
                let refs = live
                    .starters
                    .project
                    .get(&project)
                    .cloned()
                    .unwrap_or_default();
                Some((refs, Some(project)))
            }
        }
    }

    fn save_starters(
        &mut self,
        refs: Vec<crate::draft_starters::StarterRef>,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.live.as_mut() else {
            return;
        };
        match project {
            Some(project) => live.save_project_starters(&project, refs),
            None => live.save_global_starters(refs),
        }
        cx.notify();
    }

    /// `removeStarter`.
    fn remove_chip(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(chip) = self.starter_view().and_then(|v| v.chip(id).cloned()) else {
            return;
        };
        let Some((base, project)) = self.starter_refs(chip.group) else {
            return;
        };
        let next = crate::draft_starters::remove_starter(&base, &chip.r#ref);
        self.save_starters(next, project, cx);
    }

    /// The "+" button: open the picker on its first row and load the prompts (`ensureLoaded`).
    fn open_starter_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft_ui.chips.picker = Some(Some(0));
        let directory = self.draft.as_ref().map(|d| d.directory.clone());
        if let (Some(directory), Some(live)) = (directory, self.live.as_mut()) {
            live.load_starters(&directory, None, false);
        }
        let search = self.starter_search.clone();
        search.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn close_starter_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft_ui.chips.picker.take().is_some() {
            self.composer.update(cx, |s, cx| s.focus(window, cx));
            cx.notify();
        }
    }

    fn starter_query(&self, cx: &Context<Self>) -> String {
        self.starter_search.read(cx).value().to_string()
    }

    /// Typing in the picker's search: the first match is selected again.
    pub(crate) fn starter_search_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(highlight) = self.draft_ui.chips.picker.as_mut() {
            *highlight = Some(0);
            cx.notify();
        }
    }

    /// `addStarter`, from the picker's row `index` (of the filtered rows).
    pub(crate) fn pick_starter(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.starter_query(cx);
        let Some(view) = self.starter_view() else {
            return;
        };
        let Some(item) = picker_rows(&view.pinnable, &query)
            .get(index)
            .map(|i| (*i).clone())
        else {
            return;
        };
        self.close_starter_picker(window, cx);
        let Some(live) = self.live.as_ref() else {
            return;
        };
        let global = crate::draft_starters::global_refs(live.starters.global.as_deref());
        let project = self.draft_project().map(|p| p.directory.clone());
        let project_refs = project
            .as_ref()
            .and_then(|p| live.starters.project.get(p))
            .cloned()
            .unwrap_or_default();
        if let Some((group, next)) =
            crate::draft_starters::add_starter(&item, view.has_project, &global, &project_refs)
        {
            let project = (group == Group::Project).then_some(project).flatten();
            self.save_starters(next, project, cx);
        }
    }

    /// The picker's list keys (cmdk, without looping): `true` when the key was the picker's.
    pub(crate) fn starter_picker_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(highlight) = self.draft_ui.chips.picker else {
            return false;
        };
        if key == "escape" {
            self.close_starter_picker(window, cx);
            return true;
        }
        let query = self.starter_query(cx);
        let len = self
            .starter_view()
            .map_or(0, |v| picker_rows(&v.pinnable, &query).len());
        let next = match key {
            "down" if len > 0 => Some(highlight.map_or(0, |i| (i + 1).min(len - 1))),
            "up" if len > 0 => Some(highlight.map_or(0, |i| i.saturating_sub(1))),
            "home" if len > 0 => Some(0),
            "end" if len > 0 => Some(len - 1),
            "down" | "up" | "home" | "end" => None,
            "enter" => {
                if let Some(i) = highlight {
                    self.pick_starter(i, window, cx);
                }
                return true;
            }
            _ => return false,
        };
        self.draft_ui.chips.picker = Some(next);
        cx.notify();
        true
    }

    fn chip_down(&mut self, id: &str, group: Group, at: Point<Pixels>) {
        self.draft_ui.chips.drag = Some(ChipDrag {
            id: id.to_string(),
            group,
            origin: at,
            pointer: at,
            home: Vec::new(),
            active: false,
            over: None,
        });
    }

    fn chip_move(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let order: Vec<(String, Group)> = match self.starter_view() {
            Some(v) => v
                .global
                .iter()
                .chain(&v.project)
                .map(|c| (c.id.clone(), c.group))
                .collect(),
            None => Vec::new(),
        };
        let chips = &mut self.draft_ui.chips;
        let Some(drag) = chips.drag.as_mut() else {
            return;
        };
        drag.pointer = at;
        if !drag.active {
            let moved = ((f32::from(at.x - drag.origin.x)).powi(2)
                + (f32::from(at.y - drag.origin.y)).powi(2))
            .sqrt();
            if moved < DRAG_DISTANCE {
                return;
            }
            let bounds = chips.bounds.borrow();
            drag.home = order
                .into_iter()
                .filter_map(|(id, g)| bounds.get(&id).map(|b| (id, g, *b)))
                .collect();
            drag.active = true;
        }
        let Some(start) = drag
            .home
            .iter()
            .find(|(id, _, _)| *id == drag.id)
            .map(|h| h.2)
        else {
            return;
        };
        let dragged = Bounds::new(start.origin + (at - drag.origin), start.size);
        let over = closest_center(dragged, &drag.home);
        if over != drag.over {
            drag.over = over;
            chips.retarget(Instant::now());
        }
        cx.notify();
    }

    fn chip_up(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.draft_ui.chips.drag.take() else {
            return;
        };
        if !drag.active {
            // A click: the press and release both on the chip.
            let inside = self
                .draft_ui
                .chips
                .bounds
                .borrow()
                .get(&drag.id)
                .is_some_and(|b| b.contains(&at));
            if inside {
                self.insert_chip(&drag.id, window, cx);
            }
            return;
        }
        let now = Instant::now();
        let chips = &mut self.draft_ui.chips;
        chips.slides.clear();
        let home = |id: &str| drag.home.iter().find(|h| h.0 == id).map(|h| h.2);
        let over = drag
            .over
            .clone()
            .filter(|o| *o != drag.id && drag.home.iter().any(|h| h.0 == *o && h.1 == drag.group));
        let target = over.as_deref().and_then(home).or_else(|| home(&drag.id));
        if let (Some(start), Some(target)) = (home(&drag.id), target) {
            // The chip settles from where it was dropped into its new place.
            let dropped = start.origin + (drag.pointer - drag.origin);
            chips.slides.insert(
                drag.id.clone(),
                Slide {
                    from: (
                        f32::from(dropped.x - target.origin.x),
                        f32::from(dropped.y - target.origin.y),
                    ),
                    to: (0., 0.),
                    start: now,
                },
            );
        }
        if let Some(over) = over
            && let Some((base, project)) = self.starter_refs(drag.group)
            && let Some(next) = crate::draft_starters::reorder(drag.group, &base, &drag.id, &over)
        {
            self.save_starters(next, project, cx);
        }
        cx.notify();
    }
}

/// The chip's icon name as the icon set's static string.
fn static_icon(name: &str) -> &'static str {
    crate::draft_starters::BuiltinKey::ALL
        .iter()
        .map(|k| k.starter().icon)
        .find(|icon| *icon == name)
        .unwrap_or(crate::draft_starters::PROMPT_FALLBACK_ICON)
}

/// `SortableChip`: the chip, quiet until hovered, with its remove button on hover.
fn chip(
    item: &ResolvedStarter,
    offset: (f32, f32),
    dragging: bool,
    bounds: &Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    cx: &Context<Shell>,
) -> AnyElement {
    let p = Ui::get(cx).palette.clone();
    let muted = p.c("muted-foreground");
    let fg = p.c("foreground");
    let hover_bg = p.c("interactive-hover");
    let group: gpui_kit::SharedString = format!("chip-{}", item.id).into();
    let id = item.id.clone();
    let probe = {
        let bounds = Rc::clone(bounds);
        let id = id.clone();
        canvas(
            move |b, _, _| {
                bounds.borrow_mut().insert(id.clone(), b);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    };
    let button = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px_3()
        .py(px(6.))
        .rounded_full()
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .cursor_pointer()
        .text_size(px(14.))
        .line_height(px(20.))
        .text_color(muted)
        .group_hover(group.clone(), move |s| s.bg(hover_bg).text_color(fg))
        .child(
            div()
                .flex_none()
                .opacity(0.7)
                .group_hover(group.clone(), |s| s.opacity(1.))
                .child(
                    Icon::new(static_icon(&item.icon))
                        .size(14.)
                        .color(muted)
                        .group_hover_color(group.clone(), fg),
                ),
        )
        .child(div().whitespace_nowrap().child(item.label.clone()));
    let remove_id = id.clone();
    let remove_group: gpui_kit::SharedString = format!("chip-x-{id}").into();
    let remove = div()
        .id(gpui_kit::ElementId::Name(
            format!("chip-remove:{id}").into(),
        ))
        .group(remove_group.clone())
        .absolute()
        .top(px(-6.))
        .right(px(-6.))
        .size(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(p.c("interactive-border"))
        .bg(p.c("surface-elevated"))
        .cursor_pointer()
        .invisible()
        .group_hover(group.clone(), |s| s.visible())
        .child(
            Icon::new("close")
                .size(10.)
                .color(muted)
                .group_hover_color(remove_group, fg),
        )
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation()
        })
        .on_click(cx.listener(move |this, _, _, cx| this.remove_chip(&remove_id, cx)));
    let down_id = id.clone();
    let chip_group = item.group;
    let body = div()
        .id(gpui_kit::ElementId::from(gpui_kit::SharedString::from(
            format!("chip:{id}"),
        )))
        .group(group)
        .relative()
        .flex_none()
        .left(px(offset.0))
        .top(px(offset.1))
        .when(dragging, |d| d.opacity(0.6))
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(move |this, e: &gpui_kit::MouseDownEvent, _, _| {
                this.chip_down(&down_id, chip_group, e.position);
            }),
        )
        .child(button)
        .child(remove)
        .child(probe);
    if dragging {
        // `z-10`: the dragged chip draws over its neighbours.
        div()
            .flex_none()
            .child(deferred(body).with_priority(1))
            .into_any_element()
    } else {
        body.into_any_element()
    }
}

/// The row under the draft composer (`flex flex-wrap items-center justify-center gap-2`).
pub fn row(
    view: &StarterView,
    ui: &crate::draft_view::DraftUi,
    window: &mut Window,
    cx: &Context<Shell>,
) -> AnyElement {
    let p = Ui::get(cx).palette.clone();
    let now = Instant::now();
    let chips = &ui.chips;
    if chips.animating(now) {
        window.request_animation_frame();
    }
    let dragging = chips
        .drag
        .as_ref()
        .filter(|d| d.active)
        .map(|d| d.id.clone());
    let items = view.global.iter().chain(&view.project).map(|item| {
        chip(
            item,
            chips.offset(&item.id, now),
            dragging.as_deref() == Some(item.id.as_str()),
            &chips.bounds,
            cx,
        )
    });
    let add = (!view.pinnable.is_empty()).then(|| {
        let hover_bg = p.c("interactive-hover");
        let fg = p.c("foreground");
        div()
            .id("starter-add")
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(p.c("interactive-border"))
            .bg(p.c("surface-elevated"))
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .child(
                Icon::new("add")
                    .size(16.)
                    .color(p.c("muted-foreground"))
                    .group_hover_color("starter-add-g", fg),
            )
            .group("starter-add-g")
            .on_click(cx.listener(|this, _, window, cx| this.open_starter_picker(window, cx)))
    });
    // While a chip is pressed, the whole window reports the mouse to the row.
    let tracker = chips.drag.is_some().then(|| {
        let shell = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let on_move = shell.clone();
                window.on_mouse_event(move |e: &gpui_kit::MouseMoveEvent, phase, _, cx| {
                    if phase == gpui_kit::DispatchPhase::Bubble {
                        let _ = on_move.update(cx, |this, cx| this.chip_move(e.position, cx));
                    }
                });
                let on_up = shell.clone();
                window.on_mouse_event(move |e: &gpui_kit::MouseUpEvent, phase, window, cx| {
                    if phase == gpui_kit::DispatchPhase::Bubble
                        && e.button == gpui_kit::MouseButton::Left
                    {
                        let _ = on_up.update(cx, |this, cx| this.chip_up(e.position, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    });
    div()
        .relative()
        .mt_3()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap_2()
        .children(items)
        .children(add)
        .children(tracker)
        .into_any_element()
}

/// `AddStarterPicker`'s dialog: "Add a starter", a search box, and the pinnable prompts.
pub fn picker(
    view: &StarterView,
    ui: &crate::draft_view::DraftUi,
    search_state: &gpui_kit::Entity<gpui_kit::component::input::InputState>,
    window: &Window,
    cx: &Context<Shell>,
) -> Option<AnyElement> {
    use gpui_kit::component::input::Input;
    let highlight = ui.chips.picker?;
    let p = Ui::get(cx).palette.clone();
    let query = search_state.read(cx).value().to_string();
    let rows = picker_rows(&view.pinnable, &query);
    let backdrop = gpui_kit::hsla(0., 0., 0., if p.dark { 0.4 } else { 0.25 });
    let header = div().px_4().pt_4().pb_2().child(
        div()
            .text_size(px(14.))
            .line_height(px(14.))
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(p.c("foreground"))
            .child("Add a starter"),
    );
    let search = div()
        .h(px(32.))
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px_3()
        .border_b_1()
        .border_color(p.c("border"))
        .child(
            div()
                .flex_none()
                .opacity(0.5)
                .child(Icon::new("search").size(16.).color(p.c("foreground"))),
        )
        .child(
            div().flex_1().min_w_0().typo(Typo::Meta).child(
                // `typography-meta`, no inline padding (the row's gap sets the indent).
                Input::new(search_state)
                    .appearance(false)
                    .bordered(false)
                    .px_0()
                    .text_size(px(13.))
                    .line_height(px(19.)),
            ),
        );
    let list = if rows.is_empty() {
        div()
            .py_6()
            .text_center()
            .typo(Typo::UiLabel)
            .text_color(p.c("foreground"))
            .child("Nothing to add")
            .into_any_element()
    } else {
        let hover = p.c("interactive-hover");
        let selected_bg = p.c("interactive-selection");
        let selected_fg = p.c("interactive-selection-foreground");
        let max_list = (f32::from(window.viewport_size().height) * 0.6 - 38. - 32.).max(64.);
        div()
            .id("starter-picker-list")
            .max_h(px(max_list))
            .overflow_y_scroll()
            .p_1()
            .child(
                div()
                    .px_2()
                    .py(px(6.))
                    .text_size(px(13.))
                    .line_height(px(19.5))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(p.c("muted-foreground"))
                    .child("Prompts"),
            )
            .children(rows.iter().enumerate().map(|(i, item)| {
                let selected = highlight == Some(i);
                div()
                    .id(("starter-picker-row", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(6.))
                    .rounded(px(9.))
                    .cursor_pointer()
                    .typo(Typo::Meta)
                    .text_color(if selected {
                        selected_fg
                    } else {
                        p.c("foreground")
                    })
                    .when(selected, |d| d.bg(selected_bg))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                    // cmdk selects the row under the pointer.
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.draft_ui.chips.picker == Some(Some(i)) {
                            return;
                        }
                        if this.draft_ui.chips.picker.is_some() {
                            this.draft_ui.chips.picker = Some(Some(i));
                            cx.notify();
                        }
                    }))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.pick_starter(i, window, cx)),
                    )
                    .child(div().truncate().child(item.label.clone()))
            }))
            .into_any_element()
    };
    let close = div()
        .id("starter-picker-close")
        .absolute()
        .top(px(8.))
        .right(px(8.))
        .size(px(16.))
        .rounded(px(9.))
        .opacity(0.7)
        .hover(|s| s.opacity(1.))
        .cursor_pointer()
        .child(Icon::new("close").size(16.).color(p.c("muted-foreground")))
        .on_click(cx.listener(|this, _, window, cx| this.close_starter_picker(window, cx)));
    let card = div()
        .id("starter-picker")
        .relative()
        .w_full()
        .max_w(px(384.))
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(12.))
        .border_1()
        .border_color(p.c("border"))
        .bg(p.c("background"))
        .text_color(p.c("foreground"))
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
            cx.stop_propagation()
        })
        .child(header)
        .child(search)
        .child(list)
        .child(close);
    Some(
        div()
            .id("starter-picker-backdrop")
            .absolute()
            .inset_0()
            .bg(backdrop)
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .occlude()
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_starter_picker(window, cx);
                }),
            )
            .capture_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, window, cx| {
                if !e.keystroke.modifiers.modified()
                    && this.starter_picker_key(&e.keystroke.key, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .child(card)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, size};
    use std::time::Duration;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn rect_strategy_moves_the_rest_into_the_neighbours_slots() {
        let rects = vec![
            ("a".to_string(), rect(0., 0., 100., 34.)),
            ("b".to_string(), rect(108., 0., 60., 34.)),
            ("c".to_string(), rect(176., 0., 80., 34.)),
        ];
        // `a` dragged onto `c`: b takes a's slot, c takes b's.
        let shifts = rect_shifts(&rects, 0, 2);
        assert_eq!(shifts[1], ("b".into(), (-108., 0.)));
        assert_eq!(shifts[2], ("c".into(), (-68., 0.)));
        // Over itself: nothing moves.
        assert!(
            rect_shifts(&rects, 1, 1)
                .iter()
                .all(|(_, s)| *s == (0., 0.))
        );
    }

    #[test]
    fn the_nearest_centre_is_the_target() {
        let home = vec![
            ("a".to_string(), Group::Global, rect(0., 0., 100., 34.)),
            ("b".to_string(), Group::Global, rect(108., 0., 60., 34.)),
            ("c".to_string(), Group::Global, rect(0., 42., 80., 34.)),
        ];
        assert_eq!(
            closest_center(rect(100., 0., 100., 34.), &home).as_deref(),
            Some("b")
        );
        assert_eq!(
            closest_center(rect(0., 30., 100., 34.), &home).as_deref(),
            Some("c")
        );
        assert_eq!(
            closest_center(rect(0., 0., 100., 34.), &home).as_deref(),
            Some("a")
        );
    }

    #[test]
    fn slides_ease_from_start_to_end() {
        let start = Instant::now();
        let slide = Slide {
            from: (10., 0.),
            to: (0., 0.),
            start,
        };
        assert_eq!(slide.at(start), (10., 0.));
        assert_eq!(slide.at(start + Duration::from_millis(250)), (0., 0.));
        assert!(slide.done(start + Duration::from_millis(250)));
    }

    #[test]
    fn picker_rows_follow_cmdk() {
        use crate::draft_starters::PinScope;
        let item = |name: &str, label: &str| PinnableItem {
            name: name.into(),
            label: label.into(),
            icon: "book-open".into(),
            scope: PinScope::User,
        };
        let all = vec![
            item("release_notes", "Release notes"),
            item("review-code", "Review code"),
        ];
        let names = |q: &str| -> Vec<String> {
            picker_rows(&all, q)
                .iter()
                .map(|i| i.name.clone())
                .collect()
        };
        assert_eq!(names(""), ["release_notes", "review-code"]);
        assert_eq!(names("code"), ["review-code"]);
        assert_eq!(names("zzz"), Vec::<String>::new());
    }
}
