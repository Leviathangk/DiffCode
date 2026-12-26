//! A small JSON reader. It also takes `//` and `/* */` comments and trailing commas, as hand-edited files have them.

use crate::lang::l;
use crate::lf;

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    /// A JSON document's value. The error says what is wrong, for the person who wrote it.
    pub fn read(text: &str) -> Result<Json, String> {
        Parser { text: text.strip_prefix('\u{feff}').unwrap_or(text), at: 0 }.document()
    }

    /// The same, or None when it is not JSON.
    pub fn parse(text: &str) -> Option<Json> {
        Json::read(text).ok()
    }

    /// An object's value for `key`.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(s) => Some(s),
            _ => None,
        }
    }

    /// An object's text for `key`.
    pub fn text(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Json::as_str)
    }

    /// What an array holds; nothing for any other value.
    pub fn items(&self) -> &[Json] {
        match self {
            Json::Array(items) => items,
            _ => &[],
        }
    }
}

/// `text` as JSON writes it, in its quotation marks.
pub fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
}

impl Parser<'_> {
    fn document(&mut self) -> Result<Json, String> {
        let value = self.value(0)?;
        self.space()?;
        if self.at < self.text.len() {
            return Err(self.error(&l("more text after the end", "结尾后还有多余的内容")));
        }
        Ok(value)
    }

    fn error(&self, what: &str) -> String {
        let before = &self.text[..self.at.min(self.text.len())];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |s| s.chars().count()) + 1;
        lf!("Not valid JSON (line {line}, column {column}): {what}.", "不是有效的 JSON（第 {line} 行第 {column} 列）：{what}。")
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// Skips white space and comments.
    fn space(&mut self) -> Result<(), String> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.at += 1,
                Some(b'/') if self.text[self.at..].starts_with("//") => {
                    self.at = self.text[self.at..].find('\n').map_or(self.text.len(), |n| self.at + n);
                }
                Some(b'/') if self.text[self.at..].starts_with("/*") => match self.text[self.at + 2..].find("*/") {
                    Some(n) => self.at += n + 4,
                    None => return Err(self.error(&l("a comment that never ends", "注释没有结束"))),
                },
                _ => return Ok(()),
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > 64 {
            return Err(self.error(&l("nested too deeply", "嵌套太深")));
        }
        self.space()?;
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Json::String),
            Some(b't') if self.text[self.at..].starts_with("true") => {
                self.at += 4;
                Ok(Json::Bool(true))
            }
            Some(b'f') if self.text[self.at..].starts_with("false") => {
                self.at += 5;
                Ok(Json::Bool(false))
            }
            Some(b'n') if self.text[self.at..].starts_with("null") => {
                self.at += 4;
                Ok(Json::Null)
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.error(&l("unexpected character", "意外的字符"))),
            None => Err(self.error(&l("unexpected end", "意外结束"))),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, String> {
        self.at += 1;
        let mut entries = Vec::new();
        loop {
            self.space()?;
            match self.peek() {
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Json::Object(entries));
                }
                Some(b'"') => {}
                _ => return Err(self.error(&l("expected a quoted key or }", "这里应该是带引号的键或 }"))),
            }
            let key = self.string()?;
            self.space()?;
            if self.peek() != Some(b':') {
                return Err(self.error(&l("expected :", "这里应该是 :")));
            }
            self.at += 1;
            let value = self.value(depth + 1)?;
            entries.push((key, value));
            self.space()?;
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b'}') => {}
                _ => return Err(self.error(&l("expected , or }", "这里应该是 , 或 }"))),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json, String> {
        self.at += 1;
        let mut items = Vec::new();
        loop {
            self.space()?;
            if self.peek() == Some(b']') {
                self.at += 1;
                return Ok(Json::Array(items));
            }
            items.push(self.value(depth + 1)?);
            self.space()?;
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b']') => {}
                _ => return Err(self.error(&l("expected , or ]", "这里应该是 , 或 ]"))),
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.at += 1;
        let mut out = String::new();
        loop {
            // As far as there is nothing to look at closely.
            let plain = self.text.as_bytes()[self.at..].iter().position(|b| matches!(b, b'"' | b'\\' | 0..=0x1F));
            let end = plain.map_or(self.text.len(), |n| self.at + n);
            out.push_str(&self.text[self.at..end]);
            self.at = end;
            match self.peek() {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => out.push(self.escape()?),
                Some(_) => return Err(self.error(&l("a line break inside a string", "字符串里有换行"))),
                None => return Err(self.error(&l("a string that never ends", "字符串没有结束"))),
            }
        }
    }

    /// The character an escape stands for.
    fn escape(&mut self) -> Result<char, String> {
        self.at += 1;
        let Some(escaped) = self.text[self.at..].chars().next() else {
            return Err(self.error(&l("a string that never ends", "字符串没有结束")));
        };
        self.at += escaped.len_utf8();
        Ok(match escaped {
            '"' | '\\' | '/' => escaped,
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => {
                let high = self.hex4()?;
                let code = if (0xD800..0xDC00).contains(&high) && self.text[self.at..].starts_with("\\u") {
                    self.at += 2;
                    let low = self.hex4()?;
                    0x10000 + ((high - 0xD800) << 10) + (low.wrapping_sub(0xDC00) & 0x3FF)
                } else {
                    high
                };
                char::from_u32(code).unwrap_or('\u{fffd}')
            }
            _ => return Err(self.error(&l("an unknown escape", "未知的转义"))),
        })
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let digits = self.text.get(self.at..self.at + 4).filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()));
        let Some(digits) = digits else {
            return Err(self.error(&l("expected four hex digits", "这里应该是四位十六进制数")));
        };
        self.at += 4;
        Ok(u32::from_str_radix(digits, 16).unwrap_or(0xFFFD))
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.at;
        while matches!(self.peek(), Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')) {
            self.at += 1;
        }
        self.text[start..self.at].parse().map(Json::Number).map_err(|_| self.error(&l("not a number", "不是数字")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_of_every_kind_are_read() {
        let value = Json::parse("\u{feff} [\"🌙\", \"é\", -1.5e3, true, false, null, {}, /* one more */ {\"a\": {\"b\": \"c\",},}] // done").unwrap();
        let inner = Json::Object(vec![("b".into(), Json::String("c".into()))]);
        assert_eq!(
            value.items(),
            [
                Json::String("🌙".into()),
                Json::String("é".into()),
                Json::Number(-1500.0),
                Json::Bool(true),
                Json::Bool(false),
                Json::Null,
                Json::Object(vec![]),
                Json::Object(vec![("a".into(), inner)]),
            ]
        );
        assert_eq!(value.items()[7].get("a").and_then(|a| a.text("b")), Some("c"));
        assert!(value.get("a").is_none() && value.as_str().is_none() && Json::Null.items().is_empty());
    }

    #[test]
    fn strings_come_back_as_they_were_written() {
        for text in ["", "plain", "a \"quoted\" \\ word\n\ttab\r \u{1} ☾ 🌙", "\\", "C:\\new\\table"] {
            assert_eq!(Json::parse(&json_string(text)).unwrap().as_str(), Some(text));
        }
        assert_eq!(Json::parse(r#""\/\b\f\u0041\uD83C\uDF19\uD83C""#).unwrap().as_str(), Some("/\u{8}\u{c}A🌙\u{fffd}"));
    }

    /// An escape there is none of, and one cut off, wherever in a character that is.
    #[test]
    fn what_is_wrong_is_said() {
        for (text, says) in [(r#""\é""#, "unknown escape"), (r#""\"#, "never ends"), (r#""\u12é4""#, "four hex digits"), ("\"é", "never ends"), ("\"a\nb\"", "line break"), ("[1 2]", "expected , or ]"), ("{a: 1}", "quoted key")] {
            let error = Json::read(text).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
        assert!(Json::read("{\n \"a\": x}").unwrap_err().contains("line 2, column 7"));
        assert!(Json::read(&"[".repeat(100)).unwrap_err().contains("nested too deeply"));
    }
}
