//! cmdk's `commandScore` (cmdk 1.1.1, `command-score.ts`): how well a search matches a
//! command list item's value, from 0 (hidden) to 1. React's `Command` lists filter and sort
//! by it. Indices count chars where JS counts UTF-16 units; they differ only outside the BMP.

use std::collections::HashMap;

const SCORE_CONTINUE_MATCH: f64 = 1.;
const SCORE_SPACE_WORD_JUMP: f64 = 0.9;
const SCORE_NON_SPACE_WORD_JUMP: f64 = 0.8;
const SCORE_CHARACTER_JUMP: f64 = 0.17;
const SCORE_TRANSPOSITION: f64 = 0.1;
const PENALTY_SKIPPED: f64 = 0.999;
const PENALTY_CASE_MISMATCH: f64 = 0.9999;
const PENALTY_NOT_COMPLETE: f64 = 0.99;

/// `IS_GAP_REGEXP`.
fn is_gap(c: char) -> bool {
    matches!(
        c,
        '\\' | '/' | '_' | '+' | '.' | '#' | '"' | '@' | '[' | '(' | '{' | '&'
    )
}

/// `IS_SPACE_REGEXP` (`\s` or `-`).
fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '-'
}

struct Inputs<'a> {
    string: &'a [char],
    abbreviation: &'a [char],
    lower_string: &'a [char],
    lower_abbreviation: &'a [char],
}

/// `indexOf(ch, from)` over chars.
fn index_of(haystack: &[char], ch: char, from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .iter()
        .position(|&c| c == ch)
        .map(|i| i + from)
}

fn score_inner(
    t: &Inputs,
    string_index: usize,
    abbreviation_index: usize,
    memo: &mut HashMap<(usize, usize), f64>,
) -> f64 {
    if abbreviation_index == t.abbreviation.len() {
        return if string_index == t.string.len() {
            SCORE_CONTINUE_MATCH
        } else {
            PENALTY_NOT_COMPLETE
        };
    }
    if let Some(&score) = memo.get(&(string_index, abbreviation_index)) {
        return score;
    }
    let abbreviation_char = t.lower_abbreviation[abbreviation_index];
    let next_abbreviation = t.lower_abbreviation.get(abbreviation_index + 1).copied();
    let mut index = index_of(t.lower_string, abbreviation_char, string_index);
    let mut high_score = 0.;
    while let Some(i) = index {
        let mut score = score_inner(t, i + 1, abbreviation_index + 1, memo);
        if score > high_score {
            let before = i.checked_sub(1).map(|b| t.string[b]);
            // `string.slice(stringIndex, index - 1)`: empty when it would run backwards.
            let skipped = t
                .string
                .get(string_index..i.saturating_sub(1).max(string_index))
                .unwrap_or_default();
            if i == string_index {
                score *= SCORE_CONTINUE_MATCH;
            } else if before.is_some_and(is_gap) {
                score *= SCORE_NON_SPACE_WORD_JUMP;
                let gaps = skipped.iter().filter(|&&c| is_gap(c)).count();
                if gaps > 0 && string_index > 0 {
                    score *= PENALTY_SKIPPED.powi(gaps as i32);
                }
            } else if before.is_some_and(is_space) {
                score *= SCORE_SPACE_WORD_JUMP;
                let spaces = skipped.iter().filter(|&&c| is_space(c)).count();
                if spaces > 0 && string_index > 0 {
                    score *= PENALTY_SKIPPED.powi(spaces as i32);
                }
            } else {
                score *= SCORE_CHARACTER_JUMP;
                if string_index > 0 {
                    score *= PENALTY_SKIPPED.powi((i - string_index) as i32);
                }
            }
            if t.string[i] != t.abbreviation[abbreviation_index] {
                score *= PENALTY_CASE_MISMATCH;
            }
        }
        let lower_before = i.checked_sub(1).map(|b| t.lower_string[b]);
        let transposed = (score < SCORE_TRANSPOSITION && lower_before == next_abbreviation)
            || (next_abbreviation == Some(abbreviation_char)
                && lower_before != Some(abbreviation_char));
        // JS would also try a transposition past the end of the abbreviation; that score can
        // never win, so it is skipped.
        if transposed && abbreviation_index + 2 <= t.abbreviation.len() {
            let transposed_score = score_inner(t, i + 1, abbreviation_index + 2, memo);
            if transposed_score * SCORE_TRANSPOSITION > score {
                score = transposed_score * SCORE_TRANSPOSITION;
            }
        }
        if score > high_score {
            high_score = score;
        }
        index = index_of(t.lower_string, abbreviation_char, i + 1);
    }
    memo.insert((string_index, abbreviation_index), high_score);
    high_score
}

/// `formatInput`: lowercase, spaces and dashes as spaces.
fn format_input(s: &str) -> Vec<char> {
    s.to_lowercase()
        .chars()
        .map(|c| if is_space(c) { ' ' } else { c })
        .collect()
}

/// `commandScore(string, abbreviation)` (no keywords).
pub fn command_score(string: &str, abbreviation: &str) -> f64 {
    let s: Vec<char> = string.chars().collect();
    let a: Vec<char> = abbreviation.chars().collect();
    let ls = format_input(string);
    let la = format_input(abbreviation);
    // Lowercasing can change the length (e.g. 'İ'); cmdk would misalign too, so give up.
    if ls.len() != s.len() || la.len() != a.len() {
        return if string.to_lowercase().contains(&abbreviation.to_lowercase()) {
            SCORE_CHARACTER_JUMP
        } else {
            0.
        };
    }
    let inputs = Inputs {
        string: &s,
        abbreviation: &a,
        lower_string: &ls,
        lower_abbreviation: &la,
    };
    score_inner(&inputs, 0, 0, &mut HashMap::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scores from cmdk 1.1.1's `commandScore`, run under Bun.
    #[test]
    fn matches_cmdk() {
        let cases = [
            ("prompt Release notes release_notes", "rel", 0.891),
            ("prompt Release notes release_notes", "notes", 0.891),
            ("prompt Review code review-code", "rc", 0.8019000000000001),
            ("prompt Review code review-code", "code", 0.9),
            ("prompt Review code review-code", "xyz", 0.),
            ("prompt Review code review-code", "", 0.99),
            (
                "prompt Review code review-code",
                "PROMPT",
                0.9894061484802015,
            ),
            ("prompt Review code review-code", "rvw", 0.0256727275239501),
            ("prompt Review code review-code", "ee", 0.1),
            ("abc/def.ghi", "dg", 0.6336),
            ("aaa bbb", "ab", 0.891),
            ("hello world", "hw", 0.891),
            ("hello world", "lo w", 0.1683),
        ];
        for (value, search, expected) in cases {
            let got = command_score(value, search);
            assert!(
                (got - expected).abs() < 1e-12,
                "{value:?} {search:?}: {got} != {expected}"
            );
        }
    }
}
