use super::{MAX_ALTERNATIVES, MAX_TERM_CHARS};
use regex::Regex;
use regex_syntax::ast::{
    parse::Parser, AssertionKind, Ast, ClassSet, ClassSetItem, RepetitionKind,
};

const LIMIT: usize = 1 + MAX_ALTERNATIVES;

// Literal search always checks both neighbours. Only offer a conversion
// when the expression has those semantics and every branch fits the editor.
pub(super) fn whole_word_variants(pattern: &str, regex: &Regex) -> Option<Vec<String>> {
    let Ast::Concat(concat) = &Parser::new().parse(pattern).ok()? else {
        return None;
    };
    let [Ast::Assertion(left), body @ .., Ast::Assertion(right)] = concat.asts.as_slice() else {
        return None;
    };
    if !matches!(
        left.kind,
        AssertionKind::WordBoundary | AssertionKind::WordBoundaryStartHalf
    ) || !matches!(
        right.kind,
        AssertionKind::WordBoundary | AssertionKind::WordBoundaryEndHalf
    ) {
        return None;
    }
    let terms = expand_sequence(body)?;
    for term in &terms {
        if term.trim().is_empty()
            || term.chars().any(char::is_control)
            || term.chars().count() > MAX_TERM_CHARS
            || !regex.find(term).is_some_and(|m| m.as_str() == term)
        {
            return None;
        }
    }
    Some(terms)
}

fn expand_sequence(parts: &[Ast]) -> Option<Vec<String>> {
    let mut prefixes = vec![String::new()];
    for part in parts {
        let suffixes = expand(part)?;
        if prefixes.len() * suffixes.len() > LIMIT {
            return None;
        }
        prefixes = prefixes
            .iter()
            .flat_map(|prefix| {
                suffixes
                    .iter()
                    .map(move |suffix| format!("{prefix}{suffix}"))
            })
            .collect();
    }
    Some(prefixes)
}

fn expand(ast: &Ast) -> Option<Vec<String>> {
    match ast {
        Ast::Literal(literal) => Some(vec![literal.c.to_string()]),
        Ast::Concat(parts) => expand_sequence(&parts.asts),
        Ast::Group(group) if group.flags().is_none_or(|flags| flags.items.is_empty()) => {
            expand(&group.ast)
        }
        Ast::Alternation(branches) => {
            let mut terms = Vec::new();
            for branch in &branches.asts {
                terms.extend(expand(branch)?);
                if terms.len() > LIMIT {
                    return None;
                }
            }
            Some(terms)
        }
        Ast::Repetition(rep) if rep.op.kind == RepetitionKind::ZeroOrOne => {
            let mut terms = expand(&rep.ast)?;
            terms.push(String::new());
            (terms.len() <= LIMIT).then_some(terms)
        }
        Ast::ClassBracketed(class) if !class.negated => {
            let ClassSet::Item(item) = &class.kind else {
                return None;
            };
            let items = match item {
                ClassSetItem::Union(union) => union.items.as_slice(),
                _ => std::slice::from_ref(item),
            };
            if items.len() > LIMIT {
                return None;
            }
            items
                .iter()
                .map(|item| match item {
                    ClassSetItem::Literal(literal) => Some(literal.c.to_string()),
                    _ => None,
                })
                .collect()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_replacements::compile_rule_regex;

    fn variants(pattern: &str) -> Option<Vec<String>> {
        whole_word_variants(pattern, &compile_rule_regex(pattern, false).unwrap())
    }

    #[test]
    fn expands_only_complete_whole_word_lists_and_reproduces_leading_space() {
        let area = compile_rule_regex(r"\b{start-half}м²\b{end-half}", false).unwrap();
        assert!(area.is_match("10 м²."));
        assert!(!area.is_match("м²x"));
        let broken = r"\b(?:shadcn ui|chat ?cn ui|chatcny|шад си?ен юай| Shad CN UI)\b";
        let fixed = broken.replace("| Shad", "|Shad");
        let before = compile_rule_regex(broken, false).unwrap();
        let after = compile_rule_regex(&fixed, false).unwrap();
        assert!(!before.is_match("Shad CN UI"));
        assert_eq!(before.replace("в Shad CN UI.", "shadcn/ui"), "вshadcn/ui.");
        assert_eq!(after.replace("Shad CN UI", "shadcn/ui"), "shadcn/ui");
        assert_eq!(after.replace("в Shad CN UI.", "shadcn/ui"), "в shadcn/ui.");
        assert!(variants(broken).is_none());
        assert_eq!(
            variants(&fixed).unwrap(),
            [
                "shadcn ui",
                "chat cn ui",
                "chatcn ui",
                "chatcny",
                "шад сиен юай",
                "шад сен юай",
                "Shad CN UI"
            ]
        );
        assert_eq!(variants(r"\bvers[ea]l\b").unwrap(), ["versel", "versal"]);
        assert_eq!(
            variants(r"\b(?:GPU UI|GPU AI)\b").unwrap(),
            ["GPU UI", "GPU AI"]
        );
        assert_eq!(
            variants(r"\b{start-half}(?:C\+\+|\.NET)\b{end-half}").unwrap(),
            ["C++", ".NET"]
        );
        for pattern in [
            r"foo|bar",
            r"\bone|two\b",
            r"\b(?:foo|foo bar)\b",
            r"\ba.*b\b",
            r"\b(?i:foo)\b",
            r"\b[abc][abc]\b",
            r"\ba?b?c?d?e\b",
            r"\ba\nb\b",
            r"\b[a-z]\b",
        ] {
            assert!(variants(pattern).is_none(), "{pattern}");
        }
    }
}
