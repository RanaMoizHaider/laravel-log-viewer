//! Parses the framework's log files into entries.
//!
//! Two formats are understood, the ones `LOG_FORMAT` produces:
//!
//! * `text`: `2026-11-30T18:41:33.177Z  WARN request{id=ab method=GET}: my_app: message key=1`,
//!   where any line that doesn't start with a timestamp continues the previous entry.
//! * `json`: one JSON object per line.

use serde::Serialize;
use serde_json::Value;

/// Levels in ascending severity.
pub const LEVELS: [&str; 5] = ["trace", "debug", "info", "warning", "error"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    /// Position in the file, oldest first, starting at zero.
    pub index: usize,
    pub timestamp: String,
    /// One of [`LEVELS`].
    pub level: String,
    pub target: String,
    pub message: String,
    /// The request, job or span the entry was logged in, and its fields.
    pub context: String,
    pub request_id: Option<String>,
    /// The entry exactly as written, for searching and copying.
    pub text: String,
}

/// Parse a whole file's contents, oldest entry first.
#[must_use]
pub fn parse(contents: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();

    for line in contents.lines() {
        if let Some(mut entry) = parse_json_line(line).or_else(|| parse_text_line(line)) {
            entry.index = entries.len();
            entries.push(entry);
        } else if let Some(last) = entries.last_mut() {
            // A continuation line, such as the rest of a multi-line message.
            last.text.push('\n');
            last.text.push_str(line);
            last.message.push('\n');
            last.message.push_str(line);
        }
    }

    for entry in &mut entries {
        entry.message = entry.message.trim_end().to_owned();
    }

    entries
}

fn is_timestamp(word: &str) -> bool {
    let bytes = word.as_bytes();
    bytes.len() >= 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[..4].iter().all(u8::is_ascii_digit)
}

fn normalize_level(level: &str) -> Option<&'static str> {
    match level.to_ascii_lowercase().as_str() {
        "trace" => Some("trace"),
        "debug" => Some("debug"),
        "info" | "notice" => Some("info"),
        "warn" | "warning" => Some("warning"),
        "error" | "critical" | "alert" | "emergency" => Some("error"),
        _ => None,
    }
}

fn parse_text_line(line: &str) -> Option<Entry> {
    let (timestamp, rest) = line.split_once(' ')?;
    if !is_timestamp(timestamp) {
        return None;
    }
    let rest = rest.trim_start();
    let (level, rest) = rest.split_once(' ').unwrap_or((rest, ""));
    let level = normalize_level(level)?;

    let (context, rest) = split_spans(rest.trim_start());
    let (target, message) = split_target(rest);

    Some(Entry {
        index: 0,
        timestamp: timestamp.to_owned(),
        level: level.to_owned(),
        target: target.to_owned(),
        message: message.to_owned(),
        request_id: field(&context, "id"),
        context,
        text: line.to_owned(),
    })
}

/// Splits `request{id=1 path=/}: laravel::request: GET / 200` into the spans and what follows them.
fn split_spans(mut rest: &str) -> (String, &str) {
    let mut spans = Vec::new();

    // Each span is `name{fields}:`, and a name has no spaces or colons.
    while let Some(open) = rest.find('{') {
        let name = &rest[..open];
        if name.is_empty() || name.contains([' ', ':']) {
            break;
        }
        let Some(close) = closing_brace(rest, open) else {
            break;
        };
        let after = &rest[close + 1..];
        let Some(after) = after.strip_prefix(':') else {
            break;
        };

        spans.push(format!("{name}{{{}}}", &rest[open + 1..close]));
        rest = after.trim_start();
    }

    (spans.join(" "), rest)
}

/// The index of the `}` that closes the `{` at `open`, skipping braces inside quoted values.
fn closing_brace(text: &str, open: usize) -> Option<usize> {
    let mut quoted = false;
    let mut escaped = false;
    let mut depth = 0;

    for (offset, char) in text[open..].char_indices() {
        match char {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '{' if !quoted => depth += 1,
            '}' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + offset);
                }
            }
            _ => {}
        }
    }

    None
}

/// Splits `laravel::request: GET / 200` into the target and the message. A line with no target is all message.
fn split_target(rest: &str) -> (&str, &str) {
    if let Some((target, message)) = rest.split_once(": ") {
        let is_target = !target.is_empty()
            && target
                .chars()
                .all(|char| char.is_alphanumeric() || char == '_' || char == ':' || char == '-');
        if is_target {
            return (target, message);
        }
    }

    ("", rest)
}

/// Reads `key=value` from a span's fields, such as `id` from `request{id=ab method=GET}`.
fn field(context: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=");
    let start = context
        .match_indices(&needle)
        .find(|(at, _)| *at == 0 || matches!(context.as_bytes()[at - 1], b'{' | b' '))?
        .0
        + needle.len();
    let value = &context[start..];
    let value = if let Some(quoted) = value.strip_prefix('"') {
        quoted.split('"').next()?
    } else {
        value.split([' ', '}']).next()?
    };

    (!value.is_empty()).then(|| value.to_owned())
}

fn parse_json_line(line: &str) -> Option<Entry> {
    let line = line.trim();
    if !line.starts_with('{') {
        return None;
    }

    let Value::Object(object) = serde_json::from_str(line).ok()? else {
        return None;
    };

    let level = normalize_level(object.get("level")?.as_str()?)?;
    let text_of = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };

    let mut context = Vec::new();
    for key in [
        "request",
        "command",
        "job",
        "scheduled_task",
        "tick",
        "workflow",
        "error",
        "fields",
        "context",
    ] {
        if let Some(value) = object.get(key).filter(|value| !value.is_null()) {
            context.push(format!("{key}={value}"));
        }
    }

    let request_id = object
        .get("request")
        .and_then(|request| request.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned);

    Some(Entry {
        index: 0,
        timestamp: text_of("time"),
        level: level.to_owned(),
        target: text_of("target"),
        message: text_of("message"),
        context: context.join(" "),
        request_id,
        text: line.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
2026-11-30T18:41:33.177315Z DEBUG request{id=e2b4 method=GET path=/log route=\"/log\"}: explore_laravel_rust: debug line user_id=7
2026-11-30T18:41:33.177419Z  WARN request{id=e2b4 method=GET path=/log route=\"/log\"}: explore_laravel_rust: a warning
with a second line
2026-11-30T18:41:33.177456Z ERROR something without spans
2026-11-30T18:41:33.177873Z  INFO laravel::request: GET /log 200 2.7ms status=200
";

    #[test]
    fn parses_text_entries_with_continuation_lines() {
        let entries = parse(SAMPLE);

        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].level, "debug");
        assert_eq!(entries[0].target, "explore_laravel_rust");
        assert_eq!(entries[0].message, "debug line user_id=7");
        assert_eq!(entries[0].request_id.as_deref(), Some("e2b4"));
        assert!(entries[0].context.starts_with("request{id=e2b4"));

        assert_eq!(entries[1].level, "warning");
        assert_eq!(entries[1].message, "a warning\nwith a second line");
        assert!(entries[1].text.ends_with("with a second line"));

        assert_eq!(entries[2].message, "something without spans");
        assert_eq!(entries[2].context, "");
        assert_eq!(entries[3].target, "laravel::request");
        assert_eq!(entries[3].index, 3);
    }

    #[test]
    fn parses_json_entries() {
        let line = r#"{"time":"2026-11-26T01:34:45.210307Z","level":"error","message":"boom","target":"laravel::errors","request":{"id":"abc","method":"GET"},"fields":{"order_id":7}}"#;
        let entries = parse(line);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].level, "error");
        assert_eq!(entries[0].message, "boom");
        assert_eq!(entries[0].request_id.as_deref(), Some("abc"));
        assert!(entries[0].context.contains("order_id"));
    }

    #[test]
    fn ignores_text_before_the_first_entry() {
        assert!(parse("garbage\nmore garbage").is_empty());
    }
}
