//! Desktop notification text, from the same `messages/{en,fr}.json` as the UI.
//!
//! Player, item and location names come from the AP server and notification servers may render
//! markup, so the order matters: each value is cleaned and capped, then placeholders are filled in
//! one pass, then the finished body (not the title, which is plain text) goes through
//! [`escape_body`].

use std::sync::LazyLock;

use serde_json::{Map, Value};

/// A remote name longer than this is cut.
const VALUE_MAX_CHARS: usize = 80;

static EN: LazyLock<Map<String, Value>> =
    LazyLock::new(|| parse(include_str!("../../messages/en.json")));
static FR: LazyLock<Map<String, Value>> =
    LazyLock::new(|| parse(include_str!("../../messages/fr.json")));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locale {
    En,
    Fr,
}

/// The message `key` with each `{name}` replaced by its cleaned value from `args`. Not escaped: see
/// [`escape_body`]. An unknown key gives the key itself.
pub fn text(locale: Locale, key: &str, args: &[(&str, &str)]) -> String {
    fill(message(locale, key).unwrap_or(key), args)
}

/// `value` on one line, at most [`VALUE_MAX_CHARS`] characters.
///
/// Control characters, line and paragraph separators and the bidi controls (marks, embeddings,
/// overrides, isolates) become spaces: a remote name could otherwise reorder the text around it.
/// Other format characters stay, since emoji and some scripts need the zero-width joiners.
pub fn clean(value: &str) -> String {
    value
        .chars()
        .take(VALUE_MAX_CHARS)
        .map(|c| match c {
            '\u{61c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

/// Escapes the markup of a finished notification body. Linux only: the plugin passes the body
/// through there, and its Windows backend already escapes.
pub fn escape_body(body: &str) -> String {
    if cfg!(target_os = "linux") {
        body.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    } else {
        body.to_owned()
    }
}

fn parse(json: &str) -> Map<String, Value> {
    serde_json::from_str(json).expect("the embedded messages are a JSON object")
}

fn message(locale: Locale, key: &str) -> Option<&'static str> {
    let messages = match locale {
        Locale::En => &EN,
        Locale::Fr => &FR,
    };
    messages.get(key)?.as_str()
}

/// One pass over `template`, so a value containing `{other}` is never expanded. A placeholder
/// without an argument stays as it is.
fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let hit = after.split_once('}').and_then(|(name, tail)| {
            let (_, value) = args.iter().find(|(k, _)| *k == name)?;
            Some((value, tail))
        });
        if let Some((value, tail)) = hit {
            out.push_str(&clean(value));
            rest = tail;
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_follows_the_locale() {
        assert_eq!(text(Locale::En, "notify_goal_reached", &[]), "Goal reached");
        assert_eq!(
            text(Locale::Fr, "notify_goal_reached", &[]),
            "Objectif atteint"
        );
    }

    #[test]
    fn text_fills_the_placeholders_of_a_message() {
        let args = [("name", "Lab\nroom")];
        assert_eq!(text(Locale::En, "rooms_open_room", &args), "Open Lab room");
        assert_eq!(
            text(Locale::Fr, "rooms_open_room", &args),
            "Ouvrir Lab room"
        );
    }

    /// Reads this file, so a key added later is checked without being listed here.
    #[test]
    fn every_notification_key_is_a_plain_string_in_both_languages() {
        let keys: Vec<&str> = include_str!("notify.rs")
            .split('"')
            .filter(|s| s.strip_prefix("notify_").is_some_and(|k| !k.is_empty()))
            .collect();
        assert!(keys.contains(&"notify_goal_reached"));
        for key in keys {
            for locale in [Locale::En, Locale::Fr] {
                assert!(
                    message(locale, key).is_some_and(|m| !m.is_empty()),
                    "{key} in {locale:?}"
                );
            }
        }
    }

    #[test]
    fn a_value_that_looks_like_a_placeholder_is_not_expanded() {
        let args = [("player", "{item}"), ("item", "{player}")];
        assert_eq!(
            fill("{player} found {item}, {item}!", &args),
            "{item} found {player}, {player}!"
        );
    }

    #[test]
    fn braces_that_match_no_argument_stay() {
        assert_eq!(fill("{a} {b {n} {", &[("n", "1")]), "{a} {b 1 {");
    }

    #[test]
    fn filled_values_are_cleaned() {
        let long = "é".repeat(500);
        assert_eq!(
            fill("<{n}>", &[("n", &long)]),
            format!("<{}>", "é".repeat(80))
        );
    }

    #[test]
    fn clean_keeps_a_value_on_one_line() {
        assert_eq!(
            clean("a\nb\tc\u{1b}d\u{85}e\u{2028}f\u{2029}g"),
            "a b c d e f g"
        );
    }

    #[test]
    fn clean_neutralises_bidi_controls() {
        for c in "\u{61c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}".chars() {
            assert_eq!(clean(&format!("a{c}b")), "a b", "U+{:04X}", c as u32);
        }
    }

    #[test]
    fn clean_keeps_ordinary_names() {
        // The family emoji is held together by zero-width joiners.
        for name in ["Zoé & <Max>", "שלום", "👨\u{200d}👩\u{200d}👧"] {
            assert_eq!(clean(name), name);
        }
    }

    #[test]
    fn clean_caps_characters_not_bytes() {
        assert_eq!(clean(&"é".repeat(80)), "é".repeat(80));
        assert_eq!(clean(&"é".repeat(81)), "é".repeat(80));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_body_is_escaped_on_linux() {
        assert_eq!(
            escape_body(r#"<a href="x">A & B</a>"#),
            r#"&lt;a href="x"&gt;A &amp; B&lt;/a&gt;"#
        );
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_body_is_left_to_the_backend_elsewhere() {
        assert_eq!(escape_body("<b>A & B</b>"), "<b>A & B</b>");
    }

    /// A title is the output of `text` or `clean`, never of `escape_body`.
    #[test]
    fn a_title_is_not_escaped() {
        assert_eq!(
            fill("{slot} · new", &[("slot", "<b>A & B</b>")]),
            "<b>A & B</b> · new"
        );
    }

    /// Capping comes first, so it can't cut `&amp;` in half.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_capped_value_is_escaped_whole() {
        assert_eq!(
            escape_body(&fill("{n}", &[("n", &"&".repeat(500))])),
            "&amp;".repeat(80)
        );
    }
}
