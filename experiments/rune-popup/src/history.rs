//! Read-only access to the prototype database.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

pub enum Kind {
    Text(String),
    Image { hash: String, thumb: Vec<u8> },
}

pub struct Entry {
    pub id: i64,
    pub label: String,
    haystack: String,
    pub kind: Kind,
}

impl Entry {
    fn new(id: i64, description: Option<String>, kind: Kind) -> Self {
        let body = match &kind {
            Kind::Text(body) => body.as_str(),
            Kind::Image { .. } => "Image",
        };
        let description = description.unwrap_or_default();
        let shown = if description.is_empty() { body } else { &description };
        let label = shown.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
        let haystack = format!("{body}\n{description}").to_lowercase();
        Entry { id, label, haystack, kind }
    }
}

fn open(db: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

pub fn load(db: &Path) -> rusqlite::Result<Vec<Entry>> {
    let conn = open(db)?;
    let mut query = conn.prepare(
        "SELECT h.id, h.content_type, h.raw_content, h.description, b.thumb
         FROM history h LEFT JOIN blobs b ON h.content_type = 'image' AND b.hash = h.raw_content
         ORDER BY h.created_at DESC, h.id DESC",
    )?;
    let rows = query.query_map([], |r| {
        let content: String = r.get(2)?;
        let kind = if r.get::<_, String>(1)? == "image" {
            Kind::Image { hash: content, thumb: r.get::<_, Option<Vec<u8>>>(4)?.unwrap_or_default() }
        } else {
            Kind::Text(content)
        };
        Ok(Entry::new(r.get(0)?, r.get(3)?, kind))
    })?;
    rows.collect()
}

/// Full image bytes and their MIME type.
pub fn image(db: &Path, hash: &str) -> rusqlite::Result<(String, Vec<u8>)> {
    open(db)?.query_row("SELECT mime, data FROM blobs WHERE hash = ?1", [hash], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })
}

/// Indexes of the entries containing the query, ignoring case, in list order.
pub fn search(entries: &[Entry], query: &str) -> Vec<usize> {
    let needle = query.to_lowercase();
    (0..entries.len()).filter(|&i| entries[i].haystack.contains(&needle)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(id: i64, body: &str, description: Option<&str>) -> Entry {
        Entry::new(id, description.map(str::to_owned), Kind::Text(body.to_owned()))
    }

    #[test]
    fn search_matches_body_and_description_ignoring_case() {
        let entries = [text(1, "Hello World", None), text(2, "abc", Some("Server note"))];
        assert_eq!(search(&entries, "world"), [0]);
        assert_eq!(search(&entries, "SERVER"), [1]);
        assert_eq!(search(&entries, ""), [0, 1]);
        assert!(search(&entries, "missing").is_empty());
    }

    #[test]
    fn label_is_one_short_line_and_prefers_the_description() {
        assert_eq!(text(1, "a\n  b\tc", None).label, "a b c");
        assert_eq!(text(2, "secret body", Some("Title")).label, "Title");
        assert_eq!(text(3, &"x".repeat(200), None).label.chars().count(), 60);
    }
}
