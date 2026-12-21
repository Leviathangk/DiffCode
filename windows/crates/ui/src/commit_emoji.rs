//! Expand GitHub shortcodes only for display. Git operations keep the original message.
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

static ALIASES: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    include_str!("../../../../emoji/gemoji.txt")
        .lines()
        .map(|line| line.split_once(' ').unwrap())
        .collect()
});

pub fn display(text: &str) -> Cow<'_, str> {
    let found = shortcodes(text);
    if found.is_empty() {
        return Cow::Borrowed(text);
    }
    let mut result = String::with_capacity(text.len());
    let mut copied = 0;
    for (range, emoji) in found {
        result.push_str(&text[copied..range.start]);
        result.push_str(emoji);
        copied = range.end;
    }
    result.push_str(&text[copied..]);
    Cow::Owned(result)
}

/// Where the shortcodes of `text` are, colons included, and the emoji each stands for, in order.
pub fn shortcodes(text: &str) -> Vec<(std::ops::Range<usize>, &'static str)> {
    let mut found = Vec::new();
    let mut colons = text.match_indices(':').map(|(i, _)| i);
    let mut open = colons.next();
    while let (Some(start), Some(end)) = (open, colons.next()) {
        if let Some(emoji) = ALIASES.get(&text[start + 1..end]) {
            found.push((start..end + 1, *emoji));
            open = colons.next();
        } else {
            // A punctuation colon may precede a real shortcode, e.g. "fix: :bug:".
            open = Some(end);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_alias_matches_the_embedded_table() {
        for line in include_str!("../../../../emoji/gemoji.txt").lines() {
            let (alias, emoji) = line.split_once(' ').unwrap();
            assert_eq!(display(&format!(":{alias}:")), emoji);
        }
    }

    #[test]
    fn renders_commit_shortcodes() {
        assert_eq!(display("fix: :bug::sparkles: 修复\n:+1: :heart: :technologist:"), "fix: 🐛✨ 修复\n👍 ❤️ 🧑‍💻");
        assert_eq!(display(":unknown: :thumbsup: :unfinished"), ":unknown: 👍 :unfinished");
        assert_eq!(display(":bug:bug:"), "🐛bug:");
        for raw in ["", "✨ 原文", "https://host:8080/a 12:34:56", ":unknown:", "a::missing_alias:"] {
            assert!(matches!(display(raw), Cow::Borrowed(s) if s == raw));
        }
    }
}
