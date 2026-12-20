//! The composer's model and thinking controls (`ModelControls.tsx`, `ThinkingLevelControl.tsx`,
//! `ModelPickerList.tsx`): the two triggers in the controls row and their popovers.
//!
//! - Model trigger: provider logo (or `pencil-ai`), the model's name, a chevron. It opens a
//!   380 px glass popover above it, its right edge 40 px past the trigger's (`align="end"
//!   alignOffset={-40}`, `sideOffset` 4): "Add new provider", a search box, then each
//!   configured provider's models.
//! - Thinking trigger: `brain-ai-3` and the level ("Default" muted). It opens a 280 px slider
//!   centred 8 px above it: Default, then the model's levels.
//!
//! Choices are the composer's own (`selection`); nothing reaches the server until a send.
//! The popovers are deferred overlays anchored to bounds the triggers record while painting;
//! a click outside (an occluding layer under the popover) or Escape closes them.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::AppContext as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Bounds, Context, Entity, Image, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, StatefulInteractiveElement, Styled, Window, anchored, canvas, deferred,
    div, point, px,
};
use pc_protocol::enums::ThinkingLevel;
use pc_protocol::model::{ModelRef, Provider};
use pc_ui::{Icon, Palette, Typo, TypoExt, Ui};

use crate::model_lists::{self, Row, Section};
use crate::selection::{self, Choices};
use crate::shell::Shell;

/// Which popover is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Open {
    #[default]
    None,
    Model,
    Thinking,
    /// An extension control's list (`Controls::open_control`).
    Control,
    /// A session row's menu, at `Controls::menu_at`.
    RowMenu,
}

/// `w-[min(380px,calc(100vw-2rem))]`.
const PICKER_WIDTH: f32 = 380.;
/// `w-[min(17.5rem,calc(100vw-2rem))]`.
const SLIDER_WIDTH: f32 = 280.;
/// `max-h-[min(400px,…)]`.
const LIST_MAX_HEIGHT: f32 = 400.;
/// Half the slider track's height: ticks sit inside its rounded caps (`TRACK_INSET_PX`).
const TRACK_INSET: f32 = 10.;

/// The controls' state on the shell.
pub struct Controls {
    pub open: Open,
    pub choices: Choices,
    pub search: Entity<InputState>,
    /// Collapsed provider sections in the picker.
    collapsed: HashSet<String>,
    /// The row under the pointer or picked by the arrow keys (`isHighlighted`).
    highlighted: Option<Row>,
    /// The favourite being dragged by its handle.
    reordering: Option<ModelRef>,
    model_anchor: Rc<Cell<Bounds<Pixels>>>,
    thinking_anchor: Rc<Cell<Bounds<Pixels>>>,
    track: Rc<Cell<Bounds<Pixels>>>,
    /// Where the open popover was placed. Kept while it is open, so the slider stays put
    /// when the trigger's label changes width (`WidthReservedText reserve={open}`).
    placed: Cell<Option<gpui_kit::Point<Pixels>>>,
    dragging: bool,
    /// The extension control whose list is open.
    pub open_control: Option<String>,
    /// Where the row menu opens (the pointer, `ContextMenu` style).
    pub menu_at: gpui_kit::Point<Pixels>,
    /// Where each list-opening control pill was last painted.
    pub control_anchors:
        std::cell::RefCell<std::collections::HashMap<String, Rc<Cell<Bounds<Pixels>>>>>,
}

impl Controls {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models"));
        Self {
            open: Open::None,
            choices: Choices::default(),
            search,
            collapsed: HashSet::new(),
            highlighted: None,
            reordering: None,
            model_anchor: Rc::default(),
            thinking_anchor: Rc::default(),
            track: Rc::default(),
            placed: Cell::new(None),
            dragging: false,
            open_control: None,
            menu_at: gpui_kit::Point::default(),
            control_anchors: Default::default(),
        }
    }

    pub fn query(&self, cx: &gpui_kit::App) -> String {
        self.search.read(cx).value().to_string()
    }
}

/// What the triggers show for the open session.
pub struct View {
    pub model: Option<ModelRef>,
    pub label: String,
    pub logo: Option<Arc<Image>>,
    pub thinking: Option<ThinkingLevel>,
    /// The model's levels; empty hides the thinking trigger.
    pub levels: Vec<ThinkingLevel>,
    /// `favoriteModels` and `recentModels`.
    pub favorites: Vec<ModelRef>,
    pub recent: Vec<ModelRef>,
}

pub fn anchor_probe(cell: &Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
    let cell = Rc::clone(cell);
    canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

/// The two triggers (`gap-x-3`).
pub fn triggers(view: &View, controls: &Controls, cx: &Context<Shell>) -> impl IntoElement {
    let p = &Ui::get(cx).palette;
    let open = controls.open;
    let icon = match &view.logo {
        Some(image) => gpui_kit::img(Arc::clone(image))
            .size(px(14.))
            .flex_none()
            .into_any_element(),
        None => Icon::new("pencil-ai")
            .size(14.)
            .color(p.c("muted-foreground"))
            .into_any_element(),
    };
    let model = div()
        .id("model-trigger")
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .cursor_pointer()
        // `hover:opacity-70`; the open trigger keeps it.
        .when(open == Open::Model, |d| d.opacity(0.7))
        .hover(|s| s.opacity(0.7))
        .child(anchor_probe(&controls.model_anchor))
        .child(icon)
        .child(
            div()
                .typo(Typo::Meta)
                .max_w(px(260.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(p.c("foreground"))
                .child(view.label.clone()),
        )
        .child(
            Icon::new("arrow-down-s")
                .size(14.)
                .color(p.c("muted-foreground")),
        )
        .on_click(cx.listener(|this, _, window, cx| this.toggle_controls(Open::Model, window, cx)));
    let thinking = (!view.levels.is_empty()).then(|| {
        let color = if view.thinking.is_some() {
            p.c("foreground")
        } else {
            p.c("muted-foreground")
        };
        div()
            .id("thinking-trigger")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .cursor_pointer()
            .hover(|s| s.opacity(0.7))
            .child(anchor_probe(&controls.thinking_anchor))
            .child(Icon::new("brain-ai-3").size(14.).color(color))
            .child(
                div()
                    .typo(Typo::Meta)
                    .whitespace_nowrap()
                    .text_color(color)
                    .child(selection::thinking_label(view.thinking.as_ref())),
            )
            .on_click(
                cx.listener(|this, _, window, cx| this.toggle_controls(Open::Thinking, window, cx)),
            )
    });
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .child(model)
        .children(thinking)
}

/// The open popover and the layer under it that closes it, or nothing.
pub fn overlay(
    controls: &Controls,
    view: Option<&View>,
    providers: &[Provider],
    logos: &dyn Fn(&str) -> Option<Arc<Image>>,
    control_list: Option<AnyElement>,
    cx: &Context<Shell>,
) -> Option<AnyElement> {
    let p = &Ui::get(cx).palette;
    let (surface, position, corner) = match controls.open {
        Open::None => return None,
        Open::Control => {
            let list = control_list?;
            let id = controls.open_control.as_ref()?;
            let b = controls.control_anchors.borrow().get(id)?.get();
            // `side="top" align="start"`, `sideOffset` 4.
            (
                list,
                point(b.left(), b.top() - px(4.)),
                gpui_kit::Anchor::BottomLeft,
            )
        }
        Open::RowMenu => (control_list?, controls.menu_at, gpui_kit::Anchor::TopLeft),
        Open::Model => {
            let view = view?;
            let b = controls.model_anchor.get();
            (
                picker(controls, view, providers, logos, p, cx).into_any_element(),
                point(b.right() + px(40.), b.top() - px(4.)),
                gpui_kit::Anchor::BottomRight,
            )
        }
        Open::Thinking => {
            let view = view?;
            let b = controls.thinking_anchor.get();
            let at = controls
                .placed
                .get()
                .unwrap_or_else(|| point(b.center().x - px(SLIDER_WIDTH / 2.), b.top() - px(8.)));
            controls.placed.set(Some(at));
            (
                slider(controls, view, p, cx).into_any_element(),
                at,
                gpui_kit::Anchor::BottomLeft,
            )
        }
    };
    let scrim = deferred(
        div()
            .id("controls-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_controls(window, cx)),
            ),
    )
    .with_priority(1);
    let popover = deferred(
        anchored()
            .position(position)
            .anchor(corner)
            .snap_to_window_with_margin(px(8.))
            .child(pc_ui::popover::appear("composer-popup", surface)),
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
            .into_any_element(),
    )
}

/// The model picker popover.
fn picker(
    controls: &Controls,
    view: &View,
    providers: &[Provider],
    logos: &dyn Fn(&str) -> Option<Arc<Image>>,
    p: &Palette,
    cx: &Context<Shell>,
) -> impl IntoElement {
    let query = controls.query(cx);
    let hover50 = p.c("interactive-hover/50");
    let add = div()
        .p_1()
        .border_b_1()
        .border_color(p.c("border/40"))
        .child(
            div()
                .id("add-provider")
                .flex()
                .items_center()
                .gap(px(4.))
                .w_full()
                .px_2()
                .py(px(6.))
                .rounded(px(7.))
                .typo(Typo::Meta)
                .cursor_pointer()
                .hover(move |s| s.bg(hover50))
                .child(
                    div()
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new("add").size(16.).color(p.c("muted-foreground"))),
                )
                .child(
                    div()
                        .medium()
                        .text_color(p.c("foreground"))
                        .child("Add new provider"),
                ),
        );
    let search = div().p_2().border_b_1().border_color(p.c("border")).child(
        div()
            .h(px(32.))
            .flex()
            .items_center()
            .rounded(px(9.))
            .bg(p.c("surface-elevated"))
            .px(px(12. - 8.))
            .typo(Typo::Meta)
            .shadow(vec![gpui_kit::BoxShadow {
                color: p.c("interactive-focus-ring"),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(2.),
                inset: true,
            }])
            .child(
                Input::new(&controls.search)
                    .appearance(false)
                    .bordered(false),
            ),
    );
    let favorites = &view.favorites;
    let grouped = model_lists::rows(
        providers,
        favorites,
        &view.recent,
        &controls.collapsed,
        &query,
    );
    let sortable = query.trim().is_empty()
        && grouped
            .first()
            .is_some_and(|(s, _)| *s == Section::Favorites)
        && favorites
            .iter()
            .filter(|m| selection::find(providers, m).is_some())
            .count()
            > 1;
    // With nothing highlighted the selected model's first row stands in.
    let lit = controls.highlighted.clone().or_else(|| {
        model_lists::flat(&grouped)
            .into_iter()
            .find(|r| view.model.as_ref() == Some(&r.model))
    });
    let logo_of = |provider_id: &str| match logos(provider_id) {
        Some(image) => gpui_kit::img(image)
            .size(px(14.))
            .flex_none()
            .into_any_element(),
        None => Icon::new("pencil-ai")
            .size(14.)
            .color(p.c("muted-foreground"))
            .into_any_element(),
    };
    let mut sections: Vec<AnyElement> = Vec::new();
    for (section, models) in grouped {
        let key = section.key();
        let collapsed = controls.collapsed.contains(&key) && query.trim().is_empty();
        let (icon, label) = match &section {
            Section::Favorites => (
                Icon::new("star-fill")
                    .size(14.)
                    .color(p.c("primary"))
                    .into_any_element(),
                "Favorites".to_string(),
            ),
            Section::Recent => (
                Icon::new("history")
                    .size(14.)
                    .color(p.c("muted-foreground"))
                    .into_any_element(),
                "Recent".to_string(),
            ),
            Section::Provider(id) => (
                logo_of(id),
                selection::configured(providers)
                    .find(|pr| pr.id == *id)
                    .map_or_else(|| id.clone(), |pr| pr.label.clone()),
            ),
        };
        let header = div()
            .id(gpui_kit::SharedString::from(format!("section-{key}")))
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .px_2()
            .py(px(6.))
            .typo(Typo::Micro)
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .text_color(p.c("muted-foreground"))
            .cursor_pointer()
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label.to_uppercase()),
            )
            .child(
                Icon::new(if collapsed {
                    "arrow-right-s"
                } else {
                    "arrow-down-s"
                })
                .size(16.)
                .color(p.c("muted-foreground")),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let c = &mut this.controls.collapsed;
                if !c.remove(&key) {
                    c.insert(key.clone());
                }
                cx.notify();
            }));
        let rows =
            (!collapsed).then(|| {
                div().flex().flex_col().gap(px(2.)).mt(px(2.)).children(
                    models.into_iter().filter_map(|mref| {
                        let (provider, m) = selection::find(providers, &mref)?;
                        let entry = Row {
                            section: section.clone(),
                            model: mref,
                        };
                        let lead = match &section {
                            Section::Provider(_) => None,
                            _ => Some(logo_of(&provider.id)),
                        };
                        let handle = sortable && section == Section::Favorites;
                        Some(
                            row(lit.as_ref(), view, entry, provider, m, lead, handle, p, cx)
                                .into_any_element(),
                        )
                    }),
                )
            });
        sections.push(
            div()
                .flex()
                .flex_col()
                .child(header)
                .children(rows)
                .into_any_element(),
        );
    }
    let list = if sections.is_empty() {
        div()
            .p_4()
            .flex()
            .justify_center()
            .typo(Typo::Meta)
            .text_color(p.c("muted-foreground"))
            .child(if providers.is_empty() {
                "Loading models…"
            } else {
                "No models found"
            })
            .into_any_element()
    } else {
        div()
            .id("model-list")
            .max_h(px(LIST_MAX_HEIGHT))
            .overflow_y_scroll()
            .p_2()
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(sections)
            .into_any_element()
    };
    pc_ui::popover::surface(p, None)
        .id("model-picker")
        .w(px(PICKER_WIDTH))
        .flex()
        .flex_col()
        .overflow_hidden()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        // The surface occludes the root, whose mouse-up would not fire over it.
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.reorder_drop(cx)),
        )
        .capture_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, _, cx| {
            match e.keystroke.key.as_str() {
                "down" => this.move_highlight(1, cx),
                "up" => this.move_highlight(-1, cx),
                _ => return,
            }
            cx.stop_propagation();
        }))
        .child(add)
        .child(search)
        .child(list)
}

#[allow(clippy::too_many_arguments)]
fn row(
    lit: Option<&Row>,
    view: &View,
    entry: Row,
    provider: &Provider,
    m: &pc_protocol::model::Model,
    logo: Option<AnyElement>,
    handle: bool,
    p: &Palette,
    cx: &Context<Shell>,
) -> impl IntoElement {
    let mref = entry.model.clone();
    let selected = view.model.as_ref() == Some(&mref);
    let highlighted = lit == Some(&entry);
    let favorite = view.favorites.contains(&mref);
    let has_levels = m.supports_thinking != Some(false)
        && m.thinking_levels.as_ref().is_some_and(|l| !l.is_empty());
    let thinking = (has_levels && (highlighted || selected)).then(|| {
        let level = if selected {
            view.thinking.as_ref()
        } else {
            None
        };
        div()
            .typo(Typo::Micro)
            .whitespace_nowrap()
            .text_color(p.c("muted-foreground"))
            .child(format!("Thinking: {}", selection::thinking_label(level)))
    });
    let hover50 = p.c("interactive-hover/50");
    let (pick, star) = (mref.clone(), mref);
    let drag = entry.model.clone();
    let enter = entry.clone();
    div()
        .id(gpui_kit::SharedString::from(format!(
            "model-{}-{}-{}",
            entry.section.key(),
            provider.id,
            m.id
        )))
        .flex()
        .items_center()
        .gap_2()
        .w_full()
        .px_2()
        .py(px(6.))
        .rounded(px(7.))
        .typo(Typo::Meta)
        .cursor_pointer()
        .when(highlighted, |d| d.bg(p.c("interactive-selection")))
        .when(!highlighted, |d| d.hover(move |s| s.bg(hover50)))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            if *hovered && enter.section == Section::Favorites {
                this.reorder_over(&enter.model, cx);
            }
            if *hovered && this.controls.highlighted.as_ref() != Some(&enter) {
                this.controls.highlighted = Some(enter.clone());
                cx.notify();
            }
        }))
        .on_click(cx.listener(move |this, _, window, cx| this.pick_model(pick.clone(), window, cx)))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .when(handle, |d| {
                    let (muted, fg) = (p.c("muted-foreground"), p.c("foreground"));
                    d.child(
                        div()
                            .id("favorite-drag")
                            .size(px(16.))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .group("favorite-drag")
                            .child(
                                Icon::new("draggable")
                                    .size(14.)
                                    .color(muted)
                                    .group_hover_color("favorite-drag", fg),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.controls.reordering = Some(drag.clone());
                                    cx.stop_propagation();
                                }),
                            )
                            // Released on a handle: the click stops here, so drop here too.
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.reorder_drop(cx);
                            })),
                    )
                })
                .children(logo)
                .child(
                    div()
                        .medium()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(p.c("foreground"))
                        .child(m.label.clone().unwrap_or_else(|| m.id.clone())),
                )
                .when_some(m.context_window, |d, ctx| {
                    d.child(
                        div()
                            .flex_none()
                            .typo(Typo::Micro)
                            .text_color(p.c("muted-foreground"))
                            .child(selection::context_tokens(ctx)),
                    )
                }),
        )
        .children(thinking)
        .when(selected, |d| {
            d.child(Icon::new("check").size(16.).color(p.c("primary")))
        })
        .child(
            div()
                .size(px(16.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .id("favorite")
                .group("favorite-star")
                .child(
                    Icon::new(if favorite { "star-fill" } else { "star" })
                        .size(14.)
                        .color(if favorite {
                            p.c("primary")
                        } else {
                            p.c("muted-foreground")
                        })
                        .group_hover_color("favorite-star", p.c("primary/80")),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_favorite(&star, cx);
                })),
        )
}

/// The thinking slider popover (`ThinkingLevelPicker`).
fn slider(controls: &Controls, view: &View, p: &Palette, cx: &Context<Shell>) -> impl IntoElement {
    let options = selection::slider_options(&view.levels);
    let max = options.len().saturating_sub(1);
    let index = options
        .iter()
        .position(|o| o.as_ref() == view.thinking.as_ref())
        .unwrap_or(0);
    let fraction = if max == 0 {
        0.
    } else {
        index as f32 / max as f32
    };
    let track = Rc::clone(&controls.track);
    let ticks = options.iter().enumerate().map(|(i, _)| {
        let at = if max == 0 { 0.5 } else { i as f32 / max as f32 };
        let color = if i <= index {
            p.c("primary-foreground/50")
        } else {
            p.c("foreground/35")
        };
        (at, color)
    });
    // The track's inner width is known only after layout; ticks and the thumb are placed
    // with relative fractions of an absolutely positioned inner box.
    let inner = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left(px(TRACK_INSET))
        .right(px(TRACK_INSET))
        .child(anchor_probe(&track))
        .children(ticks.map(|(at, color)| {
            div()
                .absolute()
                .top(px(16. - 1.5))
                .left(gpui_kit::relative(at))
                .ml(px(-1.5))
                .size(px(3.))
                .rounded_full()
                .bg(color)
        }))
        .child(
            div()
                .absolute()
                .top_0()
                .left(gpui_kit::relative(fraction))
                .ml(px(-16.))
                .size(px(32.))
                .rounded_full()
                .bg(p.c("foreground")),
        );
    let track_box = div()
        .id("thinking-slider")
        .relative()
        .h(px(32.))
        .cursor_pointer()
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(6.))
                .h(px(20.))
                .rounded_full()
                .bg(p.c("muted")),
        )
        .child(
            // `calc(10px + (100% - 20px) * fraction)`: a full-width box whose fill ends there.
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(6.))
                .h(px(20.))
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .bg(p.c("primary"))
                        .w(px(2. * TRACK_INSET))
                        .min_w(px(2. * TRACK_INSET)),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .h_full()
                        .left(px(TRACK_INSET))
                        .right(px(TRACK_INSET))
                        .child(
                            div()
                                .h_full()
                                .w(gpui_kit::relative(fraction))
                                .bg(p.c("primary")),
                        ),
                ),
        )
        .child(inner)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, e: &gpui_kit::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.controls.dragging = true;
                this.slide_to(f32::from(e.position.x), cx);
            }),
        )
        .on_mouse_move(cx.listener(|this, e: &gpui_kit::MouseMoveEvent, _, cx| {
            if this.controls.dragging && e.pressed_button == Some(MouseButton::Left) {
                this.slide_to(f32::from(e.position.x), cx);
            } else if this.controls.dragging {
                this.controls.dragging = false;
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, _| this.controls.dragging = false),
        );
    let labels = div()
        .mt(px(6.))
        .px_4()
        .flex()
        .justify_between()
        .typo(Typo::Micro)
        .text_color(p.c("muted-foreground"))
        .child(selection::thinking_label(
            options.first().cloned().flatten().as_ref(),
        ))
        .child(selection::thinking_label(
            options.last().cloned().flatten().as_ref(),
        ));
    pc_ui::popover::surface(p, Some(p.c("surface-elevated")))
        .id("thinking-popover")
        .w(px(SLIDER_WIDTH))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .w_full()
                .pt(px(14.))
                .px_4()
                .pb_2()
                .child(div().px_4().py_1().child(track_box))
                .child(labels),
        )
}

impl Shell {
    pub fn toggle_controls(&mut self, which: Open, window: &mut Window, cx: &mut Context<Self>) {
        if self.controls.open == which {
            self.close_controls(window, cx);
            return;
        }
        self.controls.open = which;
        self.controls.highlighted = None;
        self.controls.placed.set(None);
        if which == Open::Model {
            self.controls.search.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.focus(window, cx);
            });
        }
        cx.notify();
    }

    pub fn close_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.controls.open == Open::None {
            return;
        }
        self.controls.open = Open::None;
        self.controls.open_control = None;
        self.row_menu = None;
        self.controls.dragging = false;
        self.controls.reordering = None;
        self.composer.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn pick_model(&mut self, model: ModelRef, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(live) = self.live.as_mut() {
            let recent = model_lists::add_recent(&live.recent_models, &model);
            let favorites = live.favorite_models.clone();
            live.save_model_lists(favorites, recent);
        }
        if let Some(session) = self.composer_key() {
            self.controls.choices.choose_model(&session, model);
        }
        self.close_controls(window, cx);
    }

    /// Move the slider to the stop nearest window x.
    fn slide_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some(session) = self.composer_key() else {
            return;
        };
        let Some(view) = self.controls_view(cx) else {
            return;
        };
        let options = selection::slider_options(&view.levels);
        let b = self.controls.track.get();
        let w = f32::from(b.size.width);
        if w <= 0. {
            return;
        }
        let fraction = (x - f32::from(b.left())) / w;
        let next = options[selection::nearest_index(fraction, options.len())].clone();
        if next != view.thinking {
            self.controls.choices.choose_thinking(&session, next);
            cx.notify();
        }
    }
}

impl Shell {
    fn picker_rows(&self, cx: &gpui_kit::App) -> Vec<Row> {
        let Some(live) = self.live.as_ref() else {
            return Vec::new();
        };
        let providers = live.providers.as_deref().unwrap_or(&[]);
        model_lists::flat(&model_lists::rows(
            providers,
            &live.favorite_models,
            &live.recent_models,
            &self.controls.collapsed,
            &self.controls.query(cx),
        ))
    }

    /// The star: favourite or unfavourite a model.
    fn toggle_favorite(&mut self, model: &ModelRef, cx: &mut Context<Self>) {
        if let Some(live) = self.live.as_mut() {
            let favorites = model_lists::toggle(&live.favorite_models, model);
            let recent = live.recent_models.clone();
            live.save_model_lists(favorites, recent);
            cx.notify();
        }
    }

    /// Dragging a favourite over another: it takes that place (`arrayMove`), kept on drop.
    fn reorder_over(&mut self, over: &ModelRef, cx: &mut Context<Self>) {
        let (Some(dragged), Some(live)) = (self.controls.reordering.as_ref(), self.live.as_mut())
        else {
            return;
        };
        let list = &mut live.favorite_models;
        let (Some(from), Some(to)) = (
            list.iter().position(|m| m == dragged),
            list.iter().position(|m| m == over),
        ) else {
            return;
        };
        if from != to {
            let m = list.remove(from);
            list.insert(to, m);
            cx.notify();
        }
    }

    /// The button came up: save a reordered favourites list.
    pub fn reorder_drop(&mut self, cx: &mut Context<Self>) {
        if self.controls.reordering.take().is_none() {
            return;
        }
        if let Some(live) = self.live.as_mut() {
            live.save_model_lists_now();
        }
        cx.notify();
    }

    /// Typing in the search box: the highlight returns to the first match.
    pub fn search_changed(&mut self, cx: &mut Context<Self>) {
        self.controls.highlighted = self.picker_rows(cx).into_iter().next();
        cx.notify();
    }

    /// Enter in the search box picks the highlighted row (or the first match).
    pub fn pick_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.picker_rows(cx);
        let pick = self
            .controls
            .highlighted
            .clone()
            .filter(|h| rows.contains(h))
            .or_else(|| rows.into_iter().next());
        if let Some(m) = pick {
            self.pick_model(m.model, window, cx);
        }
    }

    /// Arrow keys move the highlight through the rows.
    pub fn move_highlight(&mut self, delta: isize, cx: &mut Context<Self>) {
        let rows = self.picker_rows(cx);
        if rows.is_empty() {
            return;
        }
        let current = self
            .controls
            .highlighted
            .as_ref()
            .and_then(|h| rows.iter().position(|r| r == h));
        let next = match current {
            Some(i) => (i as isize + delta).clamp(0, rows.len() as isize - 1) as usize,
            None if delta > 0 => 0,
            None => rows.len() - 1,
        };
        self.controls.highlighted = Some(rows[next].clone());
        cx.notify();
    }
}
