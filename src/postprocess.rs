//! Cleans up what a model returns before it becomes ghost text.

/// `raw` is the `choices[0].text` value. `suffix` is the document text after
/// the caret: models sometimes echo its first line, which would duplicate code
/// (`}` after `}`). `indent` is the caret line's leading whitespace, applied to
/// continuation lines a model returned without it.
pub fn clean(raw: &str, suffix: &str, max_lines: u32, indent: &str) -> Option<String> {
    let mut text = strip_code_fence(raw.trim_end());

    if max_lines > 0 {
        text = first_lines(&text, max_lines as usize);
    }

    strip_suffix_echo(&mut text, suffix);
    let text = text.trim_end().to_owned();

    if text.trim().is_empty() {
        return None;
    }
    if !suffix.trim().is_empty() && text.trim() == suffix.trim() {
        return None;
    }
    Some(normalize_indent(&text, indent))
}

fn normalize_indent(text: &str, indent: &str) -> String {
    if indent.is_empty() || !text.contains('\n') {
        return text.to_owned();
    }
    let mut lines = text.split('\n');
    let mut out = lines.next().unwrap_or("").to_owned();
    for line in lines {
        out.push('\n');
        let starts_with_closing = matches!(line.trim_start().chars().next(), Some('}' | ')' | ']'));
        if !line.is_empty() && !line.starts_with([' ', '\t']) && !starts_with_closing {
            out.push_str(indent);
        }
        out.push_str(line);
    }
    out
}

fn first_lines(text: &str, max: usize) -> String {
    let mut out = String::new();
    for (i, line) in text.lines().enumerate() {
        if i >= max {
            break;
        }
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }
    out
}

fn strip_code_fence(text: &str) -> String {
    let trimmed = text.trim();
    if !trimmed.starts_with("```") {
        return text.to_owned();
    }
    let mut lines = trimmed.lines();
    lines.next();
    let body = lines.collect::<Vec<_>>().join("\n");
    let body = body.trim_end();
    body.strip_suffix("```")
        .map_or_else(|| body.to_owned(), |without| without.trim_end().to_owned())
}

/// Removes the longest suffix of `text` that is a prefix of `suffix`, but only
/// when the overlap starts at whitespace (a newline or indentation) so a normal
/// word ending is not clipped.
fn strip_suffix_echo(text: &mut String, suffix: &str) {
    let max = text.len().min(suffix.len());
    for n in (1..=max).rev() {
        if !suffix.is_char_boundary(n) || !text.ends_with(&suffix[..n]) {
            continue;
        }
        let cut = text.len() - n;
        let starts_at_boundary = cut == 0
            || text[..cut]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace)
            || suffix[..n].chars().next().is_some_and(char::is_whitespace);
        if starts_at_boundary {
            text.truncate(cut);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_an_echoed_closing_brace() {
        assert_eq!(clean("a + b\n}", "\n}\n", 2, "").as_deref(), Some("a + b"));
    }

    #[test]
    fn does_not_clip_a_word_that_happens_to_share_a_suffix() {
        assert_eq!(clean("foo", "oo\n", 2, "").as_deref(), Some("foo"));
    }

    #[test]
    fn strips_fences_and_limits_lines() {
        assert_eq!(
            clean("```rust\nfoo\n```", "", 5, "").as_deref(),
            Some("foo")
        );
        assert_eq!(clean("a\nb\nc", "", 2, "").as_deref(), Some("a\nb"));
        assert_eq!(clean("   \n", "", 2, ""), None);
    }

    #[test]
    fn indents_continuation_lines() {
        assert_eq!(
            clean("if x {\nreturn y;\n}", "", 5, "    ").as_deref(),
            Some("if x {\n    return y;\n}")
        );
        assert_eq!(
            clean("if x {\n    return y;\n}", "", 5, "    ").as_deref(),
            Some("if x {\n    return y;\n}")
        );
    }
}
