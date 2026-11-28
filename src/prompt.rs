//! Builds the text around the caret and decides whether a request is worth
//! making at all.

use openidea_plugin::Position;
use openidea_plugin::providers::Document;
use openidea_plugin::text;

use crate::config::{Config, Fim, Trigger, should_skip};

/// Above this, a file is almost certainly generated or minified.
const MAX_FILE_BYTES: usize = 1_500_000;

pub struct Prompt {
    /// The `prompt` field of the request.
    pub text: String,
    /// The `suffix` field; empty when FIM tokens are embedded in `text`.
    pub request_suffix: String,
    /// The document text before the caret, without FIM tokens.
    pub document_prefix: String,
    /// The document's text after the caret, for removing an echoed suffix.
    pub document_suffix: String,
    pub path: String,
    pub language: String,
    /// Leading whitespace of the caret's line.
    pub indent: String,
}

pub fn build(doc: &Document, at: Position, cfg: &Config) -> Option<Prompt> {
    if doc.text.len() > MAX_FILE_BYTES {
        return None;
    }
    if !cfg.languages.is_empty()
        && !cfg
            .languages
            .iter()
            .any(|language| language == "*" || language.eq_ignore_ascii_case(&doc.language))
    {
        return None;
    }
    if should_skip(&doc.path, &cfg.skip_globs) {
        return None;
    }

    let at = text::offset(&doc.text, at)?;
    let (before, after) = doc.text.split_at(at);
    let rest_of_line = after.split('\n').next().unwrap_or("");

    if !trigger_allows(rest_of_line, cfg.trigger) {
        return None;
    }
    if cfg.trigger != Trigger::Always && in_the_middle_of_a_word(before, after) {
        return None;
    }

    let prefix = tail(before, cfg.prefix_chars);
    let suffix = head(after, cfg.suffix_chars);
    let (text, request_suffix) = apply_fim(prefix, suffix, cfg);

    Some(Prompt {
        text,
        request_suffix,
        document_prefix: prefix.to_owned(),
        document_suffix: suffix.to_owned(),
        path: doc.path.clone(),
        language: doc.language.clone(),
        indent: current_indent(before),
    })
}

fn current_indent(before: &str) -> String {
    before
        .rsplit('\n')
        .next()
        .unwrap_or("")
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

fn trigger_allows(rest_of_line: &str, trigger: Trigger) -> bool {
    let rest = rest_of_line.trim();
    let at_end = rest.is_empty();
    let only_closing = rest.chars().all(|c| ")]}>;,'\"`".contains(c));
    match trigger {
        Trigger::LineEnd => at_end,
        Trigger::BeforePunctuation => at_end || only_closing,
        Trigger::Always => true,
    }
}

fn in_the_middle_of_a_word(before: &str, after: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    matches!((before.chars().next_back(), after.chars().next()), (Some(a), Some(b)) if word(a) && word(b))
}

fn apply_fim(prefix: &str, suffix: &str, cfg: &Config) -> (String, String) {
    match cfg.fim.resolve(&cfg.model) {
        Fim::Qwen => (
            format!("<|fim_prefix|>{prefix}<|fim_suffix|>{suffix}<|fim_middle|>"),
            String::new(),
        ),
        Fim::CodeLlama => (format!("<PRE>{prefix}<SUF>{suffix}<MID>"), String::new()),
        Fim::None | Fim::Auto => (prefix.to_owned(), suffix.to_owned()),
    }
}

fn tail(s: &str, max: usize) -> &str {
    if max == 0 {
        return "";
    }
    match s.char_indices().rev().nth(max - 1) {
        Some((i, _)) if s.chars().count() > max => &s[i..],
        _ => s,
    }
}

fn head(s: &str, max: usize) -> &str {
    s.char_indices().nth(max).map_or(s, |(i, _)| &s[..i])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use openidea_plugin::providers::Document;

    fn cfg() -> Config {
        Config {
            trigger: Trigger::BeforePunctuation,
            fim: Fim::None,
            skip_globs: vec![".env".into(), "**/node_modules/**".into()],
            ..Config::default()
        }
    }

    fn doc(text: &str) -> Document {
        Document {
            path: "/p/a.rs".into(),
            language: "rust".into(),
            version: 1,
            text: text.into(),
        }
    }

    #[test]
    fn sends_prefix_and_suffix_at_the_end_of_a_line() {
        let p = build(
            &doc("fn add(a: i32, b: i32) -> i32 {\n    \n}\n"),
            Position::new(1, 4),
            &cfg(),
        )
        .unwrap();
        assert_eq!(p.text, "fn add(a: i32, b: i32) -> i32 {\n    ");
        assert_eq!(p.request_suffix, "\n}\n");
    }

    #[test]
    fn stops_mid_word_and_outside_the_trigger() {
        assert!(
            build(&doc("let abc = d;"), Position::new(0, 5), &cfg()).is_none(),
            "mid-word"
        );
        assert!(
            build(&doc("call(x)"), Position::new(0, 6), &cfg()).is_some(),
            "before `)`"
        );
        assert!(
            build(&doc("foo bar"), Position::new(0, 3), &cfg()).is_none(),
            "mid-line"
        );
        let mut line_end = cfg();
        line_end.trigger = Trigger::LineEnd;
        assert!(build(&doc("call(x)"), Position::new(0, 6), &line_end).is_none());
        assert!(build(&doc("call(x)\n"), Position::new(0, 7), &line_end).is_some());

        let mut always = cfg();
        always.trigger = Trigger::Always;
        assert!(
            build(&doc("let abc = d;"), Position::new(0, 5), &always).is_some(),
            "always may complete inside a word"
        );
    }

    #[test]
    fn never_sends_secret_or_generated_files() {
        let mut d = doc("let x = 1;\n");
        d.path = "/p/.env".into();
        assert!(build(&d, Position::new(1, 0), &cfg()).is_none());
        d.path = "/p/node_modules/a.js".into();
        assert!(build(&d, Position::new(1, 0), &cfg()).is_none());
        d.path = "/p/src/main.rs".into();
        assert!(build(&d, Position::new(1, 0), &cfg()).is_some());
    }

    #[test]
    fn fim_templates_embed_the_suffix_in_the_prompt() {
        let mut c = cfg();
        c.model = "qwen2.5-coder:1.5b".into();
        c.fim = Fim::Qwen;
        let p = build(&doc("let x = \n"), Position::new(0, 8), &c).unwrap();
        assert!(p.text.starts_with("<|fim_prefix|>let x = "));
        assert!(p.text.ends_with("<|fim_suffix|>\n<|fim_middle|>"));
        assert_eq!(p.request_suffix, "");
        assert_eq!(p.document_prefix, "let x = ");
    }

    #[test]
    fn the_language_filter_is_opt_in() {
        let mut c = cfg();
        c.languages = vec!["go".into()];
        assert!(build(&doc("let x = \n"), Position::new(1, 0), &c).is_none());
        c.languages = vec!["Rust".into()];
        assert!(build(&doc("let x = \n"), Position::new(1, 0), &c).is_some());
        c.languages.clear();
        assert!(build(&doc("let x = \n"), Position::new(1, 0), &c).is_some());
    }

    #[test]
    fn context_limits_are_honoured() {
        let mut c = cfg();
        c.trigger = Trigger::Always;
        c.prefix_chars = 5;
        c.suffix_chars = 2;
        let p = build(&doc("abcdefghij---"), Position::new(0, 10), &c).unwrap();
        assert_eq!(p.document_prefix, "fghij");
        assert_eq!(p.document_suffix, "--");
    }
}
