//! Snippets: reusable text whose variables are filled in when it is copied.

use std::collections::HashMap;
use std::fmt::Write;

use regex::{Captures, Regex};

use crate::db::ClipboardDB;

/// The labels of the `{{input:Label}}` variables, to ask for: trimmed, once each, in order.
pub fn input_labels(body: &str) -> Vec<String> {
    let mut labels = Vec::new();
    let re = Regex::new(r"\{\{input:([^}]+)\}\}").expect("a valid pattern");
    for found in re.captures_iter(body) {
        let label = found[1].trim().to_owned();
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    labels
}

/// What `{{clipboard}}` stands for, as the app's window picks it: the first entry of the
/// whole history (pinned ones come first), or nothing when that one is sensitive.
pub fn clipboard_value(db: &ClipboardDB) -> String {
    let history = db.query_history(None, false, false).unwrap_or_default();
    history.into_iter().next().filter(|item| !item.is_sensitive).map(|item| item.raw_content).unwrap_or_default()
}

/// The text of a snippet with its variables filled in.
pub fn render(body: &str, clipboard: &str, inputs: &HashMap<String, String>) -> Result<String, String> {
    let now = chrono::Local::now();
    let mut s = body.to_owned();

    // {{input:Label}}: values collected from the user before rendering.
    for (label, value) in inputs {
        s = s.replace(&format!("{{{{input:{label}}}}}"), value);
    }

    // {{date:FORMAT}}: chrono strftime, e.g. {{date:%A, %d %b %Y}}.
    let re = Regex::new(r"\{\{date:([^}]+)\}\}").expect("a valid pattern");
    let mut bad = None;
    s = re
        .replace_all(&s, |caps: &Captures| {
            let mut out = String::new();
            // `to_string` would panic on an unknown specifier.
            if write!(out, "{}", now.format(&caps[1])).is_err() {
                bad = Some(caps[1].to_owned());
            }
            out
        })
        .into_owned();
    if let Some(format) = bad {
        return Err(format!("invalid date format: {format}"));
    }

    s = s
        .replace("{{date}}", &now.format("%Y-%m-%d").to_string())
        .replace("{{time}}", &now.format("%H:%M:%S").to_string())
        .replace("{{datetime}}", &now.format("%Y-%m-%d %H:%M:%S").to_string())
        .replace("{{clipboard}}", clipboard);

    // {{uuid}}: a fresh v4 UUID for each occurrence.
    while s.contains("{{uuid}}") {
        s = s.replacen("{{uuid}}", &uuid_v4(), 1);
    }

    // {{cursor}} is a paste-time marker; not meaningful for copy, so strip it.
    Ok(s.replace("{{cursor}}", ""))
}

/// A random v4 UUID.
fn uuid_v4() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::getrandom(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // variant
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_inputs_to_ask_for_are_listed_once_each() {
        let body = "{{input:Name}} {{input: Day }} {{input:Name}} {{date}}";
        assert_eq!(input_labels(body), ["Name", "Day"]);
    }

    #[test]
    fn every_variable_is_filled_in() {
        let inputs = HashMap::from([("Name".to_owned(), "Alice".to_owned())]);
        let body = "{{input:Name}}|{{clipboard}}|{{date:%Y}}|{{date}}|{{time}}|{{datetime}}|{{uuid}}|{{uuid}}|{{cursor}}";
        let out = render(body, "CLIP", &inputs).unwrap();
        let parts: Vec<&str> = out.split('|').collect();
        assert_eq!(parts[..2], ["Alice", "CLIP"]);
        assert_eq!(parts[2], chrono::Local::now().format("%Y").to_string());
        assert_eq!([parts[3].len(), parts[4].len(), parts[5].len()], [10, 8, 19]);
        assert_eq!([parts[6].len(), parts[7].len()], [36, 36]);
        assert_ne!(parts[6], parts[7]);
        assert_eq!(parts[8], "");
    }

    #[test]
    fn a_date_format_that_cannot_be_written_is_an_error() {
        assert!(render("{{date:%Q}}", "", &HashMap::new()).is_err());
    }
}
