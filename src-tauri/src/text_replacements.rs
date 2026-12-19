use regex::{Regex, RegexBuilder};
mod variants;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

const MAX_RULES: usize = 100;
const MAX_ALTERNATIVES: usize = 7;
const MAX_WORD_FORMS: usize = 32;
const MAX_TERM_CHARS: usize = 200;
const MAX_REGEX_SIZE: usize = 512 * 1024;
const REGEX_TIME_BUDGET: Duration = Duration::from_secs(1);
const MAX_REPLACED_TEXT_BYTES: usize = 16 * 1024 * 1024;
const RUSSIAN_FORMAL_RULES: &str = include_str!("../../src/lib/text-replacement-presets.json");
static WORD_CHARACTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?u)^\w$").expect("word character regex must compile"));

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextReplacementRule {
    pub from: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<String>,
    pub to: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word_forms: Option<Vec<String>>,
}

pub const FORMAL_PRESET: &str = "russian-formal";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplacementGroup {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<TextReplacementRule>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TextReplacementSettings {
    pub enabled: bool,
    pub groups: Vec<ReplacementGroup>,
}

impl Default for TextReplacementSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            groups: vec![ReplacementGroup::system(false)],
        }
    }
}

impl ReplacementGroup {
    fn system(enabled: bool) -> Self {
        Self {
            id: "system-russian-formal".into(),
            name: String::new(),
            enabled,
            preset_id: Some(FORMAL_PRESET.into()),
            rules: Vec::new(),
        }
    }

    fn custom(id: String, rules: Vec<TextReplacementRule>) -> Self {
        Self {
            id,
            name: "Custom".into(),
            enabled: true,
            preset_id: None,
            rules,
        }
    }
}

impl<'de> Deserialize<'de> for TextReplacementSettings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Stored {
            #[serde(default)]
            enabled: bool,
            groups: Option<Vec<ReplacementGroup>>,
            rules: Option<Vec<TextReplacementRule>>,
        }
        let stored = Stored::deserialize(deserializer)?;
        if stored.groups.is_some() && stored.rules.is_some() {
            return Err(serde::de::Error::custom(
                "replacement groups and legacy rules cannot coexist",
            ));
        }
        Ok(match stored.groups {
            Some(mut groups) => {
                // Newly installed presets become available without enabling new replacements.
                if !groups
                    .iter()
                    .any(|group| group.preset_id.as_deref() == Some(FORMAL_PRESET))
                {
                    groups.push(ReplacementGroup::system(false));
                }
                Self {
                    enabled: stored.enabled,
                    groups,
                }
            }
            None => Self::from_legacy(stored.enabled, stored.rules.unwrap_or_default()),
        })
    }
}

impl TextReplacementSettings {
    pub fn russian_formal_rules() -> Vec<TextReplacementRule> {
        serde_json::from_str(RUSSIAN_FORMAL_RULES)
            .expect("the bundled Russian formal address preset must be valid")
    }

    pub fn from_legacy(enabled: bool, rules: Vec<TextReplacementRule>) -> Self {
        let preset = Self::russian_formal_rules();
        let start = rules.windows(preset.len()).position(|part| part == preset);
        let mut groups = Vec::new();
        if let Some(start) = start {
            if start > 0 {
                groups.push(ReplacementGroup::custom(
                    "legacy-before".into(),
                    rules[..start].to_vec(),
                ));
            }
            groups.push(ReplacementGroup::system(true));
            if start + preset.len() < rules.len() {
                groups.push(ReplacementGroup::custom(
                    "legacy-after".into(),
                    rules[start + preset.len()..].to_vec(),
                ));
            }
        } else {
            if !rules.is_empty() {
                groups.push(ReplacementGroup::custom("legacy-custom".into(), rules));
            }
            groups.push(ReplacementGroup::system(false));
        }
        Self { enabled, groups }
    }

    #[cfg(test)]
    pub fn custom_rules(&self) -> &[TextReplacementRule] {
        self.groups
            .iter()
            .find(|group| group.preset_id.is_none())
            .map(|group| group.rules.as_slice())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub fn custom_rules_mut(&mut self) -> &mut Vec<TextReplacementRule> {
        let index = self
            .groups
            .iter()
            .position(|group| group.preset_id.is_none())
            .unwrap_or_else(|| {
                self.groups
                    .push(ReplacementGroup::custom("native-custom".into(), Vec::new()));
                self.groups.len() - 1
            });
        &mut self.groups[index].rules
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        use std::collections::HashSet;
        let mut ids = HashSet::new();
        let mut presets = HashSet::new();
        if self
            .groups
            .iter()
            .filter(|group| group.preset_id.is_none())
            .count()
            > 20
            || self
                .groups
                .iter()
                .map(|group| group.rules.len())
                .sum::<usize>()
                > MAX_RULES
        {
            return Err("text replacements must not exceed 20 custom groups or 100 custom rules");
        }
        for group in &self.groups {
            if group.id.is_empty()
                || group.id.len() > 80
                || !ids.insert(&group.id)
                || group.id.chars().any(char::is_control)
            {
                return Err("replacement group IDs must be unique and valid");
            }
            if let Some(preset) = &group.preset_id {
                if preset != FORMAL_PRESET || !presets.insert(preset) || !group.rules.is_empty() {
                    return Err("unknown, duplicate, or modified system replacement preset");
                }
            } else if group.name.trim().is_empty()
                || group.name.chars().count() > 80
                || group.name.chars().any(char::is_control)
            {
                return Err("custom replacement group names must be 1-80 characters");
            }
            for rule in &group.rules {
                if rule.alternatives.len() > MAX_ALTERNATIVES {
                    return Err("text replacement rules must have at most 8 search variants");
                }
                if rule.word_forms.as_ref().is_some_and(|forms| {
                    rule.regex.is_some()
                        || forms.is_empty()
                        || forms.len() > MAX_WORD_FORMS
                        || forms.iter().any(|form| form.trim().is_empty())
                }) {
                    return Err(
                        "word forms require 1-32 non-empty entries and cannot coexist with a regex",
                    );
                }
                if search_terms(rule)
                    .chain(rule.word_forms.iter().flatten().map(String::as_str))
                    .chain([rule.to.as_str()])
                    .any(|term| {
                        term.chars().count() > MAX_TERM_CHARS || term.chars().any(char::is_control)
                    })
                {
                    return Err("text replacement terms must be at most 200 characters and contain no control characters");
                }
                if let Some(pattern) = &rule.regex {
                    validate_rule_regex(pattern, rule.case_sensitive)?;
                }
            }
        }
        Ok(())
    }
}

pub fn apply_text_replacements(mut text: String, settings: &TextReplacementSettings) -> String {
    if !settings.enabled {
        return text;
    }

    if text.len() > MAX_REPLACED_TEXT_BYTES {
        tracing::warn!("text replacement skipped because the transcript exceeds the size limit");
        return text;
    }

    let formal = TextReplacementSettings::russian_formal_rules();
    let mut regex_time_left = REGEX_TIME_BUDGET;
    for rule in settings
        .groups
        .iter()
        .filter(|group| group.enabled)
        .flat_map(|group| {
            if group.preset_id.as_deref() == Some(FORMAL_PRESET) {
                formal.as_slice()
            } else {
                group.rules.as_slice()
            }
        })
    {
        match replace_rule(&text, rule, &mut regex_time_left) {
            RuleApplication::Unchanged => {}
            RuleApplication::Replaced(next) => text = next,
            RuleApplication::OutputLimitExceeded => {
                tracing::warn!("text replacement rule skipped because it exceeds the size limit");
            }
            RuleApplication::RegexTimeExceeded => {
                tracing::warn!("text replacement regex skipped because its time budget expired");
            }
        }
    }
    text
}

enum RuleApplication {
    Unchanged,
    Replaced(String),
    OutputLimitExceeded,
    RegexTimeExceeded,
}

fn search_terms(rule: &TextReplacementRule) -> impl Iterator<Item = &str> {
    std::iter::once(rule.from.as_str()).chain(rule.alternatives.iter().map(String::as_str))
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RegexIssue {
    InvalidLengthOrControl,
    InvalidSyntaxOrComplexity,
    EmptyMatch,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum RegexInspection {
    Valid {
        matches: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        variants: Option<Vec<String>>,
    },
    Invalid {
        reason: RegexIssue,
    },
}

fn compile_rule_regex(pattern: &str, case_sensitive: bool) -> Result<Regex, RegexIssue> {
    if pattern.trim().is_empty()
        || pattern.chars().count() > MAX_TERM_CHARS
        || pattern.chars().any(char::is_control)
    {
        return Err(RegexIssue::InvalidLengthOrControl);
    }
    let regex = RegexBuilder::new(pattern)
        .case_insensitive(!case_sensitive)
        .size_limit(MAX_REGEX_SIZE)
        .build()
        .map_err(|_| RegexIssue::InvalidSyntaxOrComplexity)?;
    if regex.is_match("") {
        return Err(RegexIssue::EmptyMatch);
    }
    Ok(regex)
}

pub fn validate_rule_regex(pattern: &str, case_sensitive: bool) -> Result<(), &'static str> {
    compile_rule_regex(pattern, case_sensitive)
        .map(|_| ())
        .map_err(|reason| match reason {
            RegexIssue::InvalidLengthOrControl => {
                "text replacement regex must contain 1-200 characters without control characters"
            }
            RegexIssue::InvalidSyntaxOrComplexity => {
                "text replacement regex is invalid or too complex"
            }
            RegexIssue::EmptyMatch => "text replacement regex must not match an empty string",
        })
}

pub fn inspect_regex(pattern: &str, case_sensitive: bool, samples: &[String]) -> RegexInspection {
    let regex = match compile_rule_regex(pattern, case_sensitive) {
        Ok(regex) => regex,
        Err(reason) => return RegexInspection::Invalid { reason },
    };
    let mut matches = Vec::new();
    'samples: for sample in samples.iter().take(1 + MAX_ALTERNATIVES) {
        // The editor sends short terms. Skip oversized IPC inputs instead of
        // truncating them, which would change the meaning of end anchors.
        if sample.chars().take(MAX_TERM_CHARS + 1).count() > MAX_TERM_CHARS {
            continue;
        }
        for matched in regex
            .find_iter(sample)
            .filter(|matched| !matched.is_empty())
        {
            let matched = matched.as_str();
            if !matches.contains(&matched) {
                matches.push(matched);
                if matches.len() == 12 {
                    break 'samples;
                }
            }
        }
    }
    RegexInspection::Valid {
        matches: matches.into_iter().map(str::to_owned).collect(),
        variants: variants::whole_word_variants(pattern, &regex),
    }
}

fn replace_rule(
    text: &str,
    rule: &TextReplacementRule,
    regex_time_left: &mut Duration,
) -> RuleApplication {
    if let Some(pattern) = &rule.regex {
        if regex_time_left.is_zero() {
            return RuleApplication::RegexTimeExceeded;
        }
        let started = Instant::now();
        let result = if let Ok(regex) = compile_rule_regex(pattern, rule.case_sensitive) {
            replace_matches(text, &rule.to, regex.find_iter(text), || {
                started.elapsed() >= *regex_time_left
            })
        } else {
            tracing::warn!("invalid text replacement regex skipped");
            RuleApplication::Unchanged
        };
        *regex_time_left = regex_time_left.saturating_sub(started.elapsed());
        return result;
    }
    let active_forms = rule.word_forms.iter().flatten().map(String::as_str);
    let plain_terms = search_terms(rule).filter(|_| rule.word_forms.is_none());
    let patterns: Vec<_> = active_forms
        .chain(plain_terms)
        .filter(|term| !term.trim().is_empty())
        .map(|term| {
            RegexBuilder::new(&regex::escape(term))
                .case_insensitive(!rule.case_sensitive)
                .build()
                .expect("escaped text replacement pattern must compile")
        })
        .collect();
    replace_matches(text, &rule.to, rule_matches(&patterns, text), || false)
}

fn replace_matches<'a>(
    text: &'a str,
    replacement: &str,
    mut matches: impl Iterator<Item = regex::Match<'a>>,
    expired: impl Fn() -> bool,
) -> RuleApplication {
    let mut result = String::new();
    let mut copied_until = 0;
    while !expired() {
        let Some(matched) = matches.next() else {
            break;
        };
        if expired() {
            return RuleApplication::RegexTimeExceeded;
        }
        if matched.is_empty() {
            continue;
        }
        let unchanged = &text[copied_until..matched.start()];
        if result.len() + unchanged.len() + replacement.len() > MAX_REPLACED_TEXT_BYTES {
            return RuleApplication::OutputLimitExceeded;
        }
        result.push_str(unchanged);
        result.push_str(replacement);
        copied_until = matched.end();
    }
    if expired() {
        return RuleApplication::RegexTimeExceeded;
    }
    if copied_until == 0 {
        return RuleApplication::Unchanged;
    }
    let trailing = &text[copied_until..];
    if result.len() + trailing.len() > MAX_REPLACED_TEXT_BYTES {
        return RuleApplication::OutputLimitExceeded;
    }
    result.push_str(trailing);
    RuleApplication::Replaced(result)
}

fn rule_matches<'a>(
    patterns: &'a [Regex],
    text: &'a str,
) -> impl Iterator<Item = regex::Match<'a>> {
    let mut pending: Vec<_> = patterns
        .iter()
        .map(|pattern| next_word_match(pattern, text, 0))
        .collect();
    std::iter::from_fn(move || {
        // Match only against the original text. At the same position
        // prefer the longest variant that satisfies both word boundaries.
        let matched = pending
            .iter()
            .flatten()
            .copied()
            .min_by_key(|matched| (matched.start(), std::cmp::Reverse(matched.len())))?;
        for (pattern, next) in patterns.iter().zip(&mut pending) {
            if next.is_some_and(|next| next.start() < matched.end()) {
                *next = next_word_match(pattern, text, matched.end());
            }
        }
        Some(matched)
    })
}

fn next_word_match<'a>(
    regex: &Regex,
    text: &'a str,
    mut search_at: usize,
) -> Option<regex::Match<'a>> {
    while let Some(matched) = regex.find_at(text, search_at) {
        if has_word_boundaries(text, matched.start(), matched.end()) {
            return Some(matched);
        }
        search_at = next_char_boundary(text, matched.start())?;
    }
    None
}

fn next_char_boundary(text: &str, start: usize) -> Option<usize> {
    text[start..]
        .char_indices()
        .nth(1)
        .map(|(offset, _)| start + offset)
}

fn has_word_boundaries(text: &str, start: usize, end: usize) -> bool {
    let previous_is_word = text[..start].chars().next_back().is_some_and(is_word_char);
    let next_is_word = text[end..].chars().next().is_some_and(is_word_char);
    !previous_is_word && !next_is_word
}

fn is_word_char(ch: char) -> bool {
    let mut encoded = [0; 4];
    WORD_CHARACTER.is_match(ch.encode_utf8(&mut encoded))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(from: &str, to: &str, case_sensitive: bool) -> TextReplacementRule {
        TextReplacementRule {
            from: from.into(),
            alternatives: Vec::new(),
            to: to.into(),
            case_sensitive,
            regex: None,
            word_forms: None,
        }
    }

    fn settings(rules: Vec<TextReplacementRule>) -> TextReplacementSettings {
        TextReplacementSettings {
            enabled: true,
            groups: vec![ReplacementGroup::custom("test".into(), rules)],
        }
    }

    #[test]
    fn disabled_and_blank_rules_preserve_transcript() {
        let mut config = settings(vec![rule("вы", "Вы", false)]);
        config.enabled = false;
        assert_eq!(apply_text_replacements("вы".into(), &config), "вы");
        config.enabled = true;
        *config.custom_rules_mut() = vec![rule("", "x", false), rule(" \t", "x", false)];
        assert_eq!(apply_text_replacements(" вы \n".into(), &config), " вы \n");
        assert_eq!(apply_text_replacements(String::new(), &config), "");
    }

    #[test]
    fn formal_preset_covers_all_forms_without_changing_partial_words() {
        let config = settings(TextReplacementSettings::russian_formal_rules());
        config.validate().unwrap();
        assert_eq!(config.custom_rules().len(), 16);
        let input = config
            .custom_rules()
            .iter()
            .map(|item| item.from.clone())
            .collect::<Vec<_>>()
            .join(", ");
        let expected = config
            .custom_rules()
            .iter()
            .map(|item| item.to.clone())
            .collect::<Vec<_>>()
            .join(", ");
        assert_eq!(apply_text_replacements(input, &config), expected);
        assert_eq!(
            apply_text_replacements("выставка, вашингтон, ВЫ!".into(), &config),
            "выставка, вашингтон, Вы!"
        );
    }

    #[test]
    fn word_boundaries_include_unicode_letters_marks_digits_and_underscore() {
        let config = settings(vec![rule("вы", "Вы", false)]);
        assert_eq!(
            apply_text_replacements(
                "вы вы2 _вы вы_ αвы выя вы\u{301} (вы) вы-вы".into(),
                &config
            ),
            "Вы вы2 _вы вы_ αвы выя вы\u{301} (Вы) Вы-Вы"
        );
        assert_eq!(
            apply_text_replacements("явывы вы".into(), &config),
            "явывы Вы"
        );
    }

    #[test]
    fn case_sensitive_rule_only_changes_exact_case() {
        let config = settings(vec![rule("API", "интерфейс", true)]);
        assert_eq!(
            apply_text_replacements("API api Api API".into(), &config),
            "интерфейс api Api интерфейс"
        );
    }

    #[test]
    fn saved_word_forms_are_the_complete_search_list_and_match_whole_words() {
        let mut word_forms = rule("флексбокс", "flexbox", false);
        word_forms.alternatives = vec!["флексбоксами".into()];
        word_forms.word_forms = Some(
            [
                "флексбокса",
                "флексбоксу",
                "флексбоксом",
                "флексбоксе",
                "флексбоксы",
                "флексбоксов",
                "флексбоксам",
                "флексбоксах",
                "UI-китом",
                "C++",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        );
        let mut config = settings(vec![word_forms]);
        config.groups.push(ReplacementGroup::system(false));
        let serialized = serde_json::to_string(&config).unwrap();
        let restored: TextReplacementSettings = serde_json::from_str(&serialized).unwrap();
        assert_eq!(restored, config);
        restored.validate().unwrap();
        assert_eq!(
            apply_text_replacements(
                "из ФЛЕКСБОКСА, с флексбоксом, о флексбоксах, UI-китом и C++; флексбокс, флексбоксами, суперфлексбоксу".into(),
                &restored,
            ),
            "из flexbox, с flexbox, о flexbox, flexbox и flexbox; флексбокс, флексбоксами, суперфлексбоксу"
        );
    }

    #[test]
    fn word_forms_reject_invalid_entries_and_an_ambiguous_search_mode() {
        let mut invalid = rule("one", "replacement", false);
        for forms in [
            vec![],
            vec![" ".into()],
            vec!["a".into(); MAX_WORD_FORMS + 1],
            vec!["line\nbreak".into()],
        ] {
            invalid.word_forms = Some(forms);
            assert!(settings(vec![invalid.clone()]).validate().is_err());
        }
        invalid.word_forms = Some(vec!["one".into()]);
        invalid.regex = Some("one".into());
        assert!(settings(vec![invalid]).validate().is_err());
    }

    #[test]
    fn patterns_and_replacement_values_are_literal() {
        let config = settings(vec![rule("C++", "$1\\api", true)]);
        assert_eq!(
            apply_text_replacements("C++ C+ C++!".into(), &config),
            "$1\\api C+ $1\\api!"
        );
        let config = settings(vec![rule("[test]", "$name", true)]);
        assert_eq!(
            apply_text_replacements("[test] test".into(), &config),
            "$name test"
        );
    }

    #[test]
    fn regex_rules_round_trip_and_keep_literal_search_as_a_fallback() {
        let literal = TextReplacementRule {
            alternatives: vec!["Фигму".into(), "Фигме".into()],
            ..rule("Фигма", "$1 Figma", false)
        };
        let pattern = TextReplacementRule {
            regex: Some(r"\bфигм[ауе]\b".into()),
            ..literal.clone()
        };
        let config = settings(vec![pattern]);
        config.validate().unwrap();
        let mut restored: TextReplacementSettings =
            serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        let input = "ФИГМА, фигму; фигме. Фигмой, фигматоз, _фигма, фигма2";
        assert_eq!(
            apply_text_replacements(input.into(), &restored),
            "$1 Figma, $1 Figma; $1 Figma. Фигмой, фигматоз, _фигма, фигма2"
        );
        restored.custom_rules_mut()[0].case_sensitive = true;
        assert_eq!(
            apply_text_replacements("ФИГМА фигму".into(), &restored),
            "ФИГМА $1 Figma"
        );
        restored.custom_rules_mut()[0].regex = None;
        restored.custom_rules_mut()[0].case_sensitive = false;
        assert_eq!(restored.custom_rules(), &[literal]);
    }

    #[test]
    fn regex_validation_rejects_bad_patterns_and_engine_ignores_zero_width() {
        for pattern in ["[", " ", "a*", "a{99999999}", "a\nb"] {
            assert!(validate_rule_regex(pattern, false).is_err(), "{pattern}");
        }
        let config = settings(vec![TextReplacementRule {
            regex: Some(r"\+|\b".into()),
            ..rule("unused", "x", false)
        }]);
        config.validate().unwrap();
        assert_eq!(
            apply_text_replacements("a ++ b+".into(), &config),
            "a xx bx"
        );
    }

    #[test]
    fn exhausted_regex_budget_skips_the_rule_and_keeps_literal_replacements_available() {
        let pattern = TextReplacementRule {
            regex: Some(r"(?s:.*z)|a".into()),
            ..rule("unused", "x", false)
        };
        let mut exhausted = Duration::ZERO;
        assert!(matches!(
            replace_rule("aaaa", &pattern, &mut exhausted),
            RuleApplication::RegexTimeExceeded
        ));
        let literal = rule("aaaa", "kept", false);
        assert!(matches!(
            replace_rule("aaaa", &literal, &mut exhausted),
            RuleApplication::Replaced(result) if result == "kept"
        ));

        let matches = compile_rule_regex("a", false).unwrap();
        let remaining_checks = std::cell::Cell::new(2usize);
        assert!(matches!(
            replace_matches("aa", "x", matches.find_iter("aa"), || {
                let checks = remaining_checks.get();
                remaining_checks.set(checks.saturating_sub(1));
                checks == 0
            }),
            RuleApplication::RegexTimeExceeded
        ));
    }

    #[test]
    fn variants_round_trip_and_match_once_with_word_boundaries() {
        let grouped: TextReplacementRule = serde_json::from_str(
            r#"{"from":"ChatCN","alternatives":["ChatCN UI","Chat CN UI","C++",""],"to":"C++","caseSensitive":false}"#,
        )
        .unwrap();
        let mut config = settings(vec![grouped]);
        config.groups.push(ReplacementGroup::system(false));
        config.validate().unwrap();
        let restored = serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert_eq!(config, restored);
        assert_eq!(
            apply_text_replacements(
                "CHATCN UI, Chat CN UI; xChatCN C++Builder C++!".into(),
                &restored
            ),
            "C++, C++; xChatCN C++Builder C++!"
        );
        let mut config = settings(vec![rule("A", "B", true)]);
        config.custom_rules_mut()[0].alternatives = vec!["B C".into()];
        assert_eq!(
            apply_text_replacements("A C / B C / b c".into(), &config),
            "B C / B / b c"
        );
    }

    #[test]
    fn variant_limits_are_validated_with_other_rule_terms() {
        let mut config = settings(vec![rule("A", "B", false)]);
        config.custom_rules_mut()[0].alternatives = vec!["ok".into(); MAX_ALTERNATIVES + 1];
        assert!(config.validate().is_err());
        config.custom_rules_mut()[0].alternatives = vec!["line\nbreak".into()];
        assert!(config.validate().is_err());
        config.custom_rules_mut()[0].alternatives = vec!["я".repeat(MAX_TERM_CHARS + 1)];
        assert!(config.validate().is_err());
    }

    #[test]
    fn variant_output_limit_uses_the_final_size() {
        let mut config = settings(vec![rule("A", "BB", true)]);
        config.custom_rules_mut()[0].alternatives = vec!["LONG".into()];
        let text = format!("{} A LONG", "x".repeat(MAX_REPLACED_TEXT_BYTES - 7));
        let result = apply_text_replacements(text, &config);
        assert_eq!(result.len(), MAX_REPLACED_TEXT_BYTES - 1);
        assert!(result.ends_with(" BB BB"));
    }

    #[test]
    fn rules_apply_in_order_and_support_deletion() {
        let config = settings(vec![
            rule("api", "OpenRouter", false),
            rule("OpenRouter", "service", true),
            rule("remove", "", false),
        ]);
        assert_eq!(
            apply_text_replacements("api remove API.".into(), &config),
            "service  service."
        );
    }

    #[test]
    fn validation_limits_unicode_characters_rather_than_bytes() {
        let mut config = settings(vec![rule(&"я".repeat(MAX_TERM_CHARS), "Вы", false)]);
        config.validate().unwrap();
        config.custom_rules_mut()[0].from.push('я');
        assert!(config.validate().is_err());
        config.custom_rules_mut()[0].from = "вы".into();
        config.custom_rules_mut()[0].to = "я".repeat(MAX_TERM_CHARS + 1);
        assert!(config.validate().is_err());
        *config.custom_rules_mut() = vec![rule("вы", "Вы", false); MAX_RULES];
        config.validate().unwrap();
        config.custom_rules_mut().push(rule("ваш", "Ваш", false));
        assert!(config.validate().is_err());
    }

    #[test]
    fn validation_rejects_control_characters_on_both_sides() {
        for control in ['\n', '\r', '\t', '\0', '\u{7f}'] {
            assert!(settings(vec![rule(&format!("a{control}"), "b", false)])
                .validate()
                .is_err());
            assert!(settings(vec![rule("a", &format!("b{control}"), false)])
                .validate()
                .is_err());
        }
    }

    #[test]
    fn transcripts_over_limit_are_preserved() {
        let transcript = "a".repeat(MAX_REPLACED_TEXT_BYTES + 1);
        let config = settings(vec![rule(&transcript, "small", true)]);
        assert_eq!(
            apply_text_replacements(transcript.clone(), &config),
            transcript
        );
    }

    #[test]
    fn expansion_over_limit_skips_entire_rule_and_continues_with_next_rule() {
        let transcript = format!("a {}", " ".repeat(MAX_REPLACED_TEXT_BYTES - 2));
        let config = settings(vec![rule("a", "aa", true), rule("a", "b", true)]);
        let result = apply_text_replacements(transcript, &config);
        assert_eq!(result.len(), MAX_REPLACED_TEXT_BYTES);
        assert!(result.starts_with("b "));
        assert!(result[1..].bytes().all(|byte| byte == b' '));
    }

    #[test]
    fn expansion_limit_rejects_partial_results_after_multiple_matches() {
        let transcript = format!("a a {}", " ".repeat(MAX_REPLACED_TEXT_BYTES - 5));
        let config = settings(vec![rule("a", "aa", true)]);
        assert_eq!(
            apply_text_replacements(transcript.clone(), &config),
            transcript
        );
    }
    #[test]
    fn grouped_migration_preserves_order_customizations_and_restart() {
        let mut rules = vec![rule("hello", "вы", true)];
        rules.extend(TextReplacementSettings::russian_formal_rules());
        rules.push(rule("Вы", "CUSTOM", true));
        let old = settings(rules.clone());
        let legacy = serde_json::json!({ "enabled": true, "rules": rules });
        let migrated: TextReplacementSettings = serde_json::from_value(legacy).unwrap();
        migrated.validate().unwrap();
        assert_eq!(migrated.groups.len(), 3);
        assert_eq!(migrated.groups[1].preset_id.as_deref(), Some(FORMAL_PRESET));
        assert_eq!(
            apply_text_replacements("hello вас".into(), &migrated),
            apply_text_replacements("hello вас".into(), &old)
        );
        let value = serde_json::to_value(&migrated).unwrap();
        assert!(value.get("rules").is_none());
        assert!(value["groups"][1].get("rules").is_none());
        assert_eq!(
            serde_json::from_value::<TextReplacementSettings>(value).unwrap(),
            migrated
        );
        let modified: TextReplacementSettings = serde_json::from_value(serde_json::json!({"enabled": false, "rules": [{"from":"вы", "to":"CUSTOM", "caseSensitive":false}]})).unwrap();
        assert!(!modified.enabled);
        assert_eq!(modified.custom_rules()[0].to, "CUSTOM");
        assert!(!modified.groups[1].enabled);
    }

    #[test]
    fn system_rules_are_resolved_from_resources_and_disabled_groups_do_not_run() {
        let mut config = TextReplacementSettings::default();
        config.enabled = true;
        assert_eq!(apply_text_replacements("вы".into(), &config), "вы");
        config.groups[0].enabled = true;
        assert_eq!(apply_text_replacements("вы".into(), &config), "Вы");
        let exported = serde_json::to_string(&config).unwrap();
        assert!(!exported.contains("caseSensitive"));
        config.groups.push(ReplacementGroup::custom(
            "custom".into(),
            vec![rule("Вы", "personal", true)],
        ));
        assert_eq!(apply_text_replacements("вы".into(), &config), "personal");
        config.groups[1].enabled = false;
        assert_eq!(apply_text_replacements("вы".into(), &config), "Вы");
    }

    #[test]
    fn rejects_conflicting_or_forged_system_groups() {
        assert!(serde_json::from_value::<TextReplacementSettings>(
            serde_json::json!({"enabled": true, "groups": [], "rules": []})
        )
        .is_err());
        let mut config = TextReplacementSettings::default();
        config.groups.push(config.groups[0].clone());
        assert!(config.validate().is_err());
        config.groups.pop();
        config.groups[0].rules.push(rule("вы", "injected", false));
        assert!(config.validate().is_err());
        config.groups[0].rules.clear();
        config.groups[0].preset_id = Some("unknown".into());
        assert!(config.validate().is_err());
    }
    #[test]
    fn newly_available_system_presets_are_added_disabled() {
        let loaded: TextReplacementSettings =
            serde_json::from_value(serde_json::json!({"enabled":true,"groups":[]})).unwrap();
        assert_eq!(loaded.groups.len(), 1);
        assert!(!loaded.groups[0].enabled);
        assert_eq!(apply_text_replacements("вы".into(), &loaded), "вы");
    }
}
