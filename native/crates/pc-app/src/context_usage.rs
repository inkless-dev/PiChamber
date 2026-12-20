//! Data behind the Context rail item: the usage ring and its tooltip card.
//!
//! Ports `stores/utils/tokenUtils.ts` and the rail computation in
//! `components/layout/ContextPanelRail.tsx`. Native messages carry only a
//! `usage` payload, so React's historical `info.tokens` / per-part `tokens`
//! fallback has no equivalent here. Native has no models.dev metadata either,
//! so the output limit is `None` unless a future source supplies it.

use pc_protocol::model::{ModelRef, Provider, Usage};
use pc_sync::{Message, Role};

/// `DetailedTokenBreakdown`. Pi has no reasoning field, so it is omitted.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TokenBreakdown {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub total: f64,
}

/// `computeCacheHitRate` result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CacheHitRate {
    /// 0-100; 0 when there is no input to compare against.
    pub percent: f64,
    /// True iff the inclusive input total was positive.
    pub has_input: bool,
}

/// `NON_NEGATIVE`: finite, non-negative numbers pass; everything else is 0.
fn non_negative(value: f64) -> f64 {
    if value.is_finite() && value >= 0.0 {
        value
    } else {
        0.0
    }
}

/// `computePiContextWindowTokens`: input + cacheRead + cacheWrite, output
/// excluded.
pub fn compute_pi_context_window_tokens(usage: Option<&Usage>) -> f64 {
    usage.map_or(0.0, |u| {
        non_negative(u.input) + non_negative(u.cache_read) + non_negative(u.cache_write)
    })
}

/// `extractPiUsageBreakdown` / `extractSessionMessageBreakdown` for a Pi
/// usage payload.
pub fn extract_usage_breakdown(usage: &Usage) -> TokenBreakdown {
    let input = non_negative(usage.input);
    let output = non_negative(usage.output);
    let cache_read = non_negative(usage.cache_read);
    let cache_write = non_negative(usage.cache_write);
    TokenBreakdown {
        input,
        output,
        cache_read,
        cache_write,
        total: input + output + cache_read + cache_write,
    }
}

/// `computeCacheHitRate`: `cache.read / (input + read + write)`.
pub fn compute_cache_hit_rate(input: f64, cache_read: f64, cache_write: f64) -> CacheHitRate {
    let total = input + cache_read + cache_write;
    if total <= 0.0 {
        return CacheHitRate {
            percent: 0.0,
            has_input: false,
        };
    }
    let percent = ((cache_read.max(0.0) / total) * 100.0).clamp(0.0, 100.0);
    CacheHitRate {
        percent,
        has_input: true,
    }
}

/// `formatTokensCompact`.
pub fn format_tokens_compact(value: f64) -> String {
    if value >= 1_000_000.0 {
        format!("{:.1}M", value / 1_000_000.0)
    } else if value >= 1_000.0 {
        format!("{:.1}K", value / 1_000.0)
    } else {
        format!("{value}")
    }
}

/// `getRailPercentageColor`: the theme token name behind the class
/// (`--status-error`, `--status-warning`, `--status-success`).
pub fn rail_percentage_color(pct: f64) -> &'static str {
    if pct >= 90.0 {
        "status-error"
    } else if pct >= 75.0 {
        "status-warning"
    } else {
        "status-success"
    }
}

/// `railChartDetails` plus the ring percentage (`railChartPercentage`).
#[derive(Debug, Clone, PartialEq)]
pub struct RailUsage {
    pub percentage: f64,
    pub total_tokens: f64,
    pub context_limit: f64,
    /// Always `None` natively: no output-limit source exists yet.
    pub output_limit: Option<f64>,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
    pub cache_hit_percent: Option<f64>,
    pub has_data: bool,
    /// `railChartPercentage`: `Some` only once usage is known; `None` shows
    /// the plain Context icon.
    pub chart_percentage: Option<f64>,
}

fn model_context_limit(providers: &[Provider], model: &ModelRef) -> Option<u64> {
    providers
        .iter()
        .find(|p| p.id == model.provider_id)?
        .models
        .iter()
        .find(|m| m.id == model.model_id)?
        .context_window
}

/// The rail computation from `ContextPanelRail`.
///
/// The model is React's chain: the latest user message's, the context
/// message's, then `fallback_model` (the session's saved model or the current
/// one).
pub fn rail_usage(
    messages: &[Message],
    providers: &[Provider],
    fallback_model: Option<&ModelRef>,
    draft_open: bool,
) -> RailUsage {
    // railContextMessage: last assistant message with breakdown total > 0.
    let context_message = messages.iter().rev().find_map(|m| {
        (m.role == Role::Assistant)
            .then_some(m.usage.as_ref())
            .flatten()
            .filter(|u| extract_usage_breakdown(u).total > 0.0)
            .map(|u| (m, u))
    });
    let named = |m: &&ModelRef| !m.provider_id.trim().is_empty() && !m.model_id.trim().is_empty();
    // `railLatestUserModel`, then the context message's model, then the session's.
    let latest_user_model = messages
        .iter()
        .rev()
        .filter(|m| m.role == Role::User)
        .find_map(|m| m.model.as_ref().filter(named));
    let model_ref = latest_user_model
        .or_else(|| {
            context_message
                .and_then(|(a, _)| a.model.as_ref())
                .filter(named)
        })
        .or(fallback_model);

    let context_limit = model_ref
        .and_then(|m| model_context_limit(providers, m))
        .or_else(|| fallback_model.and_then(|m| model_context_limit(providers, m)))
        .unwrap_or(0) as f64;

    let breakdown = context_message.map(|(_, u)| extract_usage_breakdown(u));
    let total_tokens =
        context_message.map_or(0.0, |(_, u)| compute_pi_context_window_tokens(Some(u)));

    let percentage = if !draft_open && total_tokens > 0.0 && context_limit > 0.0 {
        ((total_tokens / context_limit) * 100.0).min(999.0)
    } else {
        0.0
    };
    let has_usage =
        !draft_open && context_message.is_some() && total_tokens > 0.0 && context_limit > 0.0;
    let cache_hit = breakdown.map(|b| compute_cache_hit_rate(b.input, b.cache_read, b.cache_write));

    RailUsage {
        percentage,
        total_tokens,
        context_limit,
        output_limit: None,
        cache_read: breakdown.map(|b| b.cache_read),
        cache_write: breakdown.map(|b| b.cache_write),
        cache_hit_percent: cache_hit.filter(|c| c.has_input).map(|c| c.percent),
        // Unlike `has_usage`, React's `hasData` ignores the draft flag.
        has_data: context_message.is_some() && total_tokens > 0.0 && context_limit > 0.0,
        chart_percentage: has_usage.then_some(percentage),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pc_protocol::model::Model;

    fn usage(input: f64, output: f64, cache_read: f64, cache_write: f64) -> Usage {
        Usage {
            input,
            output,
            cache_read,
            cache_write,
            ..Usage::default()
        }
    }

    fn assistant(u: Option<Usage>, model: Option<ModelRef>) -> Message {
        let mut m = Message::new("a", Role::Assistant, 0.0);
        m.usage = u;
        m.model = model;
        m
    }

    fn user() -> Message {
        Message::new("u", Role::User, 0.0)
    }

    fn mref(p: &str, m: &str) -> ModelRef {
        ModelRef {
            provider_id: p.into(),
            model_id: m.into(),
        }
    }

    fn providers(window: Option<u64>) -> Vec<Provider> {
        vec![Provider {
            id: "p".into(),
            label: "P".into(),
            authenticated: true,
            error: None,
            models: vec![Model {
                id: "m".into(),
                provider_id: "p".into(),
                label: None,
                context_window: window,
                supports_thinking: None,
                thinking_levels: None,
            }],
        }]
    }

    #[test]
    fn the_latest_user_model_picks_the_limit() {
        let mut providers = providers(Some(1000));
        providers[0].models.push(Model {
            id: "big".into(),
            provider_id: "p".into(),
            label: None,
            context_window: Some(4000),
            supports_thinking: None,
            thinking_levels: None,
        });
        let mut u = user();
        u.model = Some(mref("p", "big"));
        let msgs = [
            u,
            assistant(Some(usage(400.0, 0.0, 0.0, 0.0)), Some(mref("p", "m"))),
        ];
        let r = rail_usage(&msgs, &providers, None, false);
        assert_eq!(r.context_limit, 4000.0);
        assert_eq!(r.chart_percentage, Some(10.0));
    }

    #[test]
    fn window_tokens_exclude_output_and_coerce() {
        assert_eq!(compute_pi_context_window_tokens(None), 0.0);
        let u = usage(100.0, 50.0, 20.0, 5.0);
        assert_eq!(compute_pi_context_window_tokens(Some(&u)), 125.0);
        let bad = usage(f64::NAN, 1.0, -3.0, 7.0);
        assert_eq!(compute_pi_context_window_tokens(Some(&bad)), 7.0);
    }

    #[test]
    fn breakdown_sums_all_and_coerces() {
        let b = extract_usage_breakdown(&usage(10.0, 5.0, 3.0, 2.0));
        assert_eq!(b.total, 20.0);
        let b = extract_usage_breakdown(&usage(f64::INFINITY, -1.0, 0.0, 4.0));
        assert_eq!((b.input, b.output, b.total), (0.0, 0.0, 4.0));
    }

    #[test]
    fn cache_hit_rate() {
        assert!(!compute_cache_hit_rate(0.0, 0.0, 0.0).has_input);
        let r = compute_cache_hit_rate(25.0, 75.0, 0.0);
        assert!(r.has_input);
        assert_eq!(r.percent, 75.0);
    }

    #[test]
    fn compact_format_and_colors() {
        assert_eq!(format_tokens_compact(999.0), "999");
        assert_eq!(format_tokens_compact(1500.0), "1.5K");
        assert_eq!(format_tokens_compact(2_000_000.0), "2.0M");
        assert_eq!(rail_percentage_color(89.9), "status-warning");
        assert_eq!(rail_percentage_color(90.0), "status-error");
        assert_eq!(rail_percentage_color(74.0), "status-success");
    }

    #[test]
    fn rail_uses_last_assistant_with_tokens() {
        let msgs = vec![
            assistant(Some(usage(50.0, 0.0, 0.0, 0.0)), None),
            user(),
            assistant(Some(usage(0.0, 0.0, 0.0, 0.0)), None),
            assistant(None, None),
        ];
        let fb = mref("p", "m");
        let r = rail_usage(&msgs, &providers(Some(1000)), Some(&fb), false);
        assert!(r.has_data);
        assert_eq!(r.total_tokens, 50.0);
        assert_eq!(r.percentage, 5.0);
        assert_eq!(r.chart_percentage, Some(5.0));
        assert_eq!(r.output_limit, None);
    }

    #[test]
    fn rail_caps_and_draft_and_missing_limit() {
        let msgs = vec![assistant(
            Some(usage(5000.0, 0.0, 0.0, 0.0)),
            Some(mref("p", "m")),
        )];
        let p = providers(Some(100));
        let r = rail_usage(&msgs, &p, None, false);
        assert_eq!(r.percentage, 999.0);

        let r = rail_usage(&msgs, &p, None, true);
        assert_eq!(r.percentage, 0.0);
        assert_eq!(r.chart_percentage, None);
        assert!(r.has_data);

        let r = rail_usage(&msgs, &providers(None), None, false);
        assert!(!r.has_data);
        assert_eq!(r.chart_percentage, None);
    }

    #[test]
    fn rail_cache_details() {
        let msgs = vec![assistant(
            Some(usage(25.0, 9.0, 75.0, 0.0)),
            Some(mref("p", "m")),
        )];
        let r = rail_usage(&msgs, &providers(Some(1000)), None, false);
        assert_eq!(r.cache_read, Some(75.0));
        assert_eq!(r.cache_write, Some(0.0));
        assert_eq!(r.cache_hit_percent, Some(75.0));
        assert_eq!(r.total_tokens, 100.0);

        let none = rail_usage(&[], &providers(Some(1000)), None, false);
        assert_eq!(none.cache_read, None);
        assert!(!none.has_data);
    }
}
