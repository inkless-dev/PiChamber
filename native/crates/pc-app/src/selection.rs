//! The composer's model and thinking selection (`ModelControls.tsx`,
//! `session-ui-message-routing.ts`).
//!
//! Picking a model or a thinking level changes only the composer's choice for that session.
//! The session's committed selection (the transcript's `model`/`thinking`, kept current by
//! `session.model`/`session.thinking` events) stays authoritative. On send, a choice that
//! differs is committed first (`/model`, then `/thinking`), then the prompt goes out; a
//! "Default" thinking level commits nothing. A choice the server has caught up with is dropped.

use std::collections::HashMap;

use pc_protocol::enums::ThinkingLevel;
use pc_protocol::model::{Model, ModelRef, Provider};

/// The composer's own choice for one session. `None` fields follow the committed selection.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choice {
    pub model: Option<ModelRef>,
    /// `Some(None)`: the user chose "Default".
    pub thinking: Option<Option<ThinkingLevel>>,
}

/// Per-session choices.
#[derive(Debug, Default)]
pub struct Choices(HashMap<String, Choice>);

/// What the composer shows and sends.
#[derive(Debug, Clone, PartialEq)]
pub struct Effective {
    pub model: Option<ModelRef>,
    pub thinking: Option<ThinkingLevel>,
}

impl Choices {
    #[cfg(test)]
    pub fn get(&self, session: &str) -> Option<&Choice> {
        self.0.get(session)
    }

    /// Pick a model. Pi resets thinking to the model's default on `setModel`, so a thinking
    /// choice made for another model is dropped.
    pub fn choose_model(&mut self, session: &str, model: ModelRef) {
        let choice = self.0.entry(session.to_string()).or_default();
        if choice.model.as_ref() != Some(&model) {
            choice.thinking = None;
        }
        choice.model = Some(model);
    }

    pub fn choose_thinking(&mut self, session: &str, thinking: Option<ThinkingLevel>) {
        self.0.entry(session.to_string()).or_default().thinking = Some(thinking);
    }

    /// The selection to show and send: the choice over the committed selection. A thinking
    /// level the effective model doesn't offer reads as Default.
    pub fn effective(
        &self,
        session: &str,
        committed_model: Option<&ModelRef>,
        committed_thinking: Option<&ThinkingLevel>,
        providers: &[Provider],
    ) -> Effective {
        let choice = self.0.get(session);
        let model = choice
            .and_then(|c| c.model.clone())
            .or_else(|| committed_model.cloned());
        let thinking = match choice.and_then(|c| c.thinking.clone()) {
            Some(chosen) => chosen,
            None if model.as_ref() == committed_model => committed_thinking.cloned(),
            // A new model starts at its default.
            None => None,
        };
        let levels = model
            .as_ref()
            .map(|m| levels(providers, m))
            .unwrap_or_default();
        let thinking = thinking.filter(|t| levels.is_empty() || levels.contains(t));
        Effective { model, thinking }
    }

    /// Drop parts of a choice the committed selection has caught up with.
    pub fn reconcile(
        &mut self,
        session: &str,
        committed_model: Option<&ModelRef>,
        committed_thinking: Option<&ThinkingLevel>,
    ) {
        let Some(choice) = self.0.get_mut(session) else {
            return;
        };
        if choice.model.is_some() && choice.model.as_ref() == committed_model {
            choice.model = None;
            if let Some(Some(t)) = &choice.thinking
                && Some(t) == committed_thinking
            {
                choice.thinking = None;
            }
        } else if choice.model.is_none()
            && let Some(Some(t)) = &choice.thinking
            && Some(t) == committed_thinking
        {
            choice.thinking = None;
        }
        if *choice == Choice::default() {
            self.0.remove(session);
        }
    }
}

/// What to commit before a prompt: `(model, thinking)` calls, each only when it differs from
/// the committed selection. A model change always re-commits a chosen level.
pub fn commits(
    effective: &Effective,
    committed_model: Option<&ModelRef>,
    committed_thinking: Option<&ThinkingLevel>,
) -> (Option<ModelRef>, Option<ThinkingLevel>) {
    let model = effective
        .model
        .clone()
        .filter(|m| Some(m) != committed_model);
    let thinking = effective
        .thinking
        .clone()
        .filter(|t| model.is_some() || Some(t) != committed_thinking);
    (model, thinking)
}

/// `isConfiguredProvider`: providers with working credentials and models.
pub fn configured(providers: &[Provider]) -> impl Iterator<Item = &Provider> {
    providers
        .iter()
        .filter(|p| p.authenticated && !p.models.is_empty())
}

pub fn find<'a>(providers: &'a [Provider], model: &ModelRef) -> Option<(&'a Provider, &'a Model)> {
    let provider = providers.iter().find(|p| p.id == model.provider_id)?;
    let m = provider.models.iter().find(|m| m.id == model.model_id)?;
    Some((provider, m))
}

/// The thinking levels a model offers (empty: no thinking control).
pub fn levels(providers: &[Provider], model: &ModelRef) -> Vec<ThinkingLevel> {
    find(providers, model)
        .filter(|(_, m)| m.supports_thinking != Some(false))
        .and_then(|(_, m)| m.thinking_levels.clone())
        .unwrap_or_default()
}

/// `getModelDisplayName`: the label, else the id.
pub fn display_name(providers: &[Provider], model: &ModelRef) -> String {
    find(providers, model)
        .and_then(|(_, m)| m.label.clone())
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| model.model_id.clone())
}

/// `thinkingLevelLabel`.
pub fn thinking_label(level: Option<&ThinkingLevel>) -> String {
    let Some(level) = level else {
        return "Default".into();
    };
    match level {
        ThinkingLevel::Off => "Off",
        ThinkingLevel::Minimal => "Minimal",
        ThinkingLevel::Low => "Low",
        ThinkingLevel::Medium => "Medium",
        ThinkingLevel::High => "High",
        ThinkingLevel::Xhigh => "Extra high",
        ThinkingLevel::Max => "Max",
        ThinkingLevel::Other(s) => return s.clone(),
    }
    .into()
}

/// `formatModelContextTokens`: en-US compact notation, at most one fraction digit.
pub fn context_tokens(value: u64) -> String {
    if value == 0 {
        return "0".into();
    }
    let (div, suffix) = match value {
        v if v >= 1_000_000_000_000 => (1e12, "T"),
        v if v >= 1_000_000_000 => (1e9, "B"),
        v if v >= 1_000_000 => (1e6, "M"),
        v if v >= 1_000 => (1e3, "K"),
        _ => return value.to_string(),
    };
    let x = (value as f64 / div * 10.).round() / 10.;
    let s = format!("{x:.1}");
    format!("{}{suffix}", s.strip_suffix(".0").unwrap_or(&s))
}

/// The slider's stops: Default, then the model's levels (`thinkingOptions(levels, true)`).
pub fn slider_options(levels: &[ThinkingLevel]) -> Vec<Option<ThinkingLevel>> {
    std::iter::once(None)
        .chain(levels.iter().cloned().map(Some))
        .collect()
}

/// `nearestDiscreteIndex`: the stop nearest `fraction` (0..=1) of `count` stops.
pub fn nearest_index(fraction: f32, count: usize) -> usize {
    if count <= 1 {
        return 0;
    }
    let max = (count - 1) as f32;
    (fraction.clamp(0., 1.) * max).round() as usize
}

/// `matchesQuery`: a case-insensitive substring of the model or provider name.
pub fn matches(query: &str, model_name: &str, provider_name: &str) -> bool {
    let q = query.trim().to_lowercase();
    q.is_empty()
        || model_name.to_lowercase().contains(&q)
        || provider_name.to_lowercase().contains(&q)
}

/// `cycleThinkingLevel(levels, current, 1)`: the next of Default and the model's known levels
/// after the current one, wrapping. `None` when the model has no level besides Off.
pub fn cycle_thinking(
    levels: &[ThinkingLevel],
    current: Option<&ThinkingLevel>,
) -> Option<Option<ThinkingLevel>> {
    let known: Vec<ThinkingLevel> = levels
        .iter()
        .filter(|l| !matches!(l, ThinkingLevel::Other(_)))
        .cloned()
        .collect();
    if !known.iter().any(|l| *l != ThinkingLevel::Off) {
        return None;
    }
    let options = slider_options(&known);
    let current = current.filter(|c| known.contains(c)).cloned();
    let index = options.iter().position(|o| *o == current).unwrap_or(0);
    Some(options[(index + 1) % options.len()].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_cycles_through_default_and_wraps() {
        use ThinkingLevel::{High, Low, Off};
        let levels = [Off, Low, High];
        assert_eq!(cycle_thinking(&levels, None), Some(Some(Off)));
        assert_eq!(cycle_thinking(&levels, Some(&Low)), Some(Some(High)));
        assert_eq!(cycle_thinking(&levels, Some(&High)), Some(None));
        assert_eq!(cycle_thinking(&[Off], None), None);
        assert_eq!(cycle_thinking(&[], None), None);
    }

    fn mref(p: &str, m: &str) -> ModelRef {
        ModelRef {
            provider_id: p.into(),
            model_id: m.into(),
        }
    }

    fn providers() -> Vec<Provider> {
        let model = |id: &str, levels: Option<Vec<ThinkingLevel>>| Model {
            id: id.into(),
            provider_id: "p".into(),
            label: Some(format!("Label {id}")),
            context_window: Some(200_000),
            supports_thinking: levels.as_ref().map(|_| true),
            thinking_levels: levels,
        };
        vec![
            Provider {
                id: "p".into(),
                label: "P".into(),
                authenticated: true,
                error: None,
                models: vec![
                    model("a", Some(vec![ThinkingLevel::Low, ThinkingLevel::High])),
                    model("b", None),
                ],
            },
            Provider {
                id: "q".into(),
                label: "Q".into(),
                authenticated: false,
                error: None,
                models: vec![model("c", None)],
            },
        ]
    }

    #[test]
    fn compact_tokens_match_intl() {
        assert_eq!(context_tokens(200_000), "200K");
        assert_eq!(context_tokens(1_048_576), "1M");
        assert_eq!(context_tokens(262_144), "262.1K");
        assert_eq!(context_tokens(202_752), "202.8K");
        assert_eq!(context_tokens(1_000_000), "1M");
        assert_eq!(context_tokens(512), "512");
    }

    #[test]
    fn only_configured_providers_are_listed() {
        let ps = providers();
        let ids: Vec<_> = configured(&ps).map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["p"]);
    }

    #[test]
    fn slider_has_default_then_levels() {
        let opts = slider_options(&[ThinkingLevel::Low, ThinkingLevel::High]);
        assert_eq!(
            opts,
            [None, Some(ThinkingLevel::Low), Some(ThinkingLevel::High)]
        );
        assert_eq!(nearest_index(0.74, 3), 1);
        assert_eq!(nearest_index(0.76, 3), 2);
        assert_eq!(nearest_index(-1., 3), 0);
    }

    #[test]
    fn effective_prefers_the_choice_and_drops_unsupported_levels() {
        let ps = providers();
        let mut c = Choices::default();
        let committed = mref("p", "a");
        let e = c.effective("s", Some(&committed), Some(&ThinkingLevel::High), &ps);
        assert_eq!(e.thinking, Some(ThinkingLevel::High));
        // A model without levels shows Default and never commits a level.
        c.choose_model("s", mref("p", "b"));
        let e = c.effective("s", Some(&committed), Some(&ThinkingLevel::High), &ps);
        assert_eq!(e.model, Some(mref("p", "b")));
        assert_eq!(e.thinking, None);
        assert_eq!(
            commits(&e, Some(&committed), Some(&ThinkingLevel::High)),
            (Some(mref("p", "b")), None)
        );
    }

    #[test]
    fn default_thinking_commits_nothing() {
        let ps = providers();
        let mut c = Choices::default();
        let committed = mref("p", "a");
        c.choose_thinking("s", None);
        let e = c.effective("s", Some(&committed), Some(&ThinkingLevel::High), &ps);
        assert_eq!(e.thinking, None);
        assert_eq!(
            commits(&e, Some(&committed), Some(&ThinkingLevel::High)),
            (None, None)
        );
    }

    #[test]
    fn a_model_change_recommits_the_level() {
        let e = Effective {
            model: Some(mref("p", "a")),
            thinking: Some(ThinkingLevel::Low),
        };
        let (m, t) = commits(&e, Some(&mref("p", "b")), Some(&ThinkingLevel::Low));
        assert!(m.is_some());
        assert_eq!(t, Some(ThinkingLevel::Low));
    }

    #[test]
    fn reconcile_drops_what_the_server_caught_up_with() {
        let mut c = Choices::default();
        c.choose_model("s", mref("p", "a"));
        c.choose_thinking("s", Some(ThinkingLevel::Low));
        c.reconcile("s", Some(&mref("p", "a")), Some(&ThinkingLevel::High));
        assert_eq!(
            c.get("s"),
            Some(&Choice {
                model: None,
                thinking: Some(Some(ThinkingLevel::Low))
            })
        );
        c.reconcile("s", Some(&mref("p", "a")), Some(&ThinkingLevel::Low));
        assert_eq!(c.get("s"), None);
    }

    #[test]
    fn search_matches_model_or_provider() {
        assert!(matches("fix", "Fixture Model", "fixtures"));
        assert!(matches(" FIXTURES ", "x", "fixtures"));
        assert!(!matches("zzz", "Fixture Model", "fixtures"));
    }
}
