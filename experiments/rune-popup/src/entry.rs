//! What a list row shows for a history item.

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use ortu_core::db::ClipboardItem;

#[derive(Default)]
pub struct Entry {
    pub id: i64,
    pub label: String,
    /// The content as a card shows it, with its line breaks; a mask when sensitive.
    pub content: String,
    /// Blob hash of an image entry.
    pub image: Option<String>,
    pub preview: Preview,
    pub description: Option<String>,
    /// What capture classified it as, which picks its icon.
    pub category: Option<String>,
    pub pinned: bool,
    pub groups: Vec<String>,
    /// When it was last copied, in local time.
    pub time: String,
    /// The same as stored, in UTC.
    pub created_at: String,
    /// A copied set of files: the preview holds one path per line.
    pub files: bool,
    /// Typed in by the user instead of copied.
    pub manual: bool,
    /// Neither an image nor files: it can be masked, transformed and rewritten.
    pub text: bool,
}

/// The hour for today's entries, the date as well for older ones. `created_at` is UTC.
fn when<Z: TimeZone>(created_at: &str, now: DateTime<Z>) -> String
where
    Z::Offset: std::fmt::Display,
{
    let Ok(utc) = NaiveDateTime::parse_from_str(created_at, "%Y-%m-%d %H:%M:%S") else { return String::new() };
    let local = utc.and_utc().with_timezone(&now.timezone());
    let format = if local.date_naive() == now.date_naive() { "%H:%M" } else { "%-d %b %H:%M" };
    local.format(format).to_string()
}

/// What the full preview of an entry shows.
#[derive(Clone, Default, PartialEq, Debug)]
pub enum Preview {
    /// A sensitive entry: nothing of its content is kept.
    #[default]
    Sealed,
    Image,
    Text(String),
}

/// A files entry stores a JSON array of paths.
fn file_paths(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_else(|_| vec![raw.to_owned()])
}

impl From<ClipboardItem> for Entry {
    fn from(item: ClipboardItem) -> Self {
        // Sensitive content is never shown, so none of it is kept.
        let preview = if item.is_sensitive {
            Preview::Sealed
        } else if item.content_type == "image" {
            Preview::Image
        } else if item.content_type == "files" {
            Preview::Text(file_paths(&item.raw_content).join("\n"))
        } else {
            Preview::Text(item.raw_content.clone())
        };
        let names = (item.content_type == "files").then(|| {
            let name = |path: &String| path.rsplit(['/', '\\']).next().unwrap_or_default().to_owned();
            file_paths(&item.raw_content).iter().map(name).collect::<Vec<_>>().join(", ")
        });
        let image = (preview == Preview::Image).then(|| item.raw_content.clone());
        let description = item.description.filter(|d| !d.is_empty());
        let shown = match (&description, &preview) {
            (Some(description), _) => description,
            (None, Preview::Sealed) => "••••••••",
            (None, Preview::Image) => "Image",
            (None, Preview::Text(text)) => names.as_deref().unwrap_or(text),
        };
        let line = shown.split_whitespace().collect::<Vec<_>>().join(" ");
        // From the preview, so that nothing sensitive can reach a card.
        let content = match &preview {
            Preview::Sealed => "••••••••".to_owned(),
            Preview::Image => "Image".to_owned(),
            Preview::Text(text) => names.as_deref().unwrap_or(text).trim().chars().take(400).collect(),
        };
        Entry {
            content,
            id: item.id,
            // More than a card fits, so that the cut shows as an ellipsis.
            label: line.chars().take(120).collect(),
            image,
            preview,
            description,
            category: item.category,
            pinned: item.is_permanent,
            groups: item.groups,
            time: when(&item.created_at, Local::now()),
            created_at: item.created_at,
            files: item.content_type == "files",
            manual: item.is_manual,
            text: item.content_type != "image" && item.content_type != "files",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_shows_the_hour_today_and_the_date_before_that() {
        use chrono::{TimeZone, Utc};
        let now = Utc.with_ymd_and_hms(2026, 3, 5, 18, 0, 0).unwrap();
        assert_eq!(when("2026-03-05 09:07:30", now), "09:07");
        assert_eq!(when("2026-03-04 23:59:00", now), "4 Mar 23:59");
        assert_eq!(when("", now), "");
    }

    #[test]
    fn file_entries_show_names_in_the_list_and_paths_in_the_preview() {
        let entry = Entry::from(item("files", r#"["/a/report.pdf","/b/photo.png"]"#, None, false));
        assert_eq!(entry.label, "report.pdf, photo.png");
        assert_eq!(entry.preview, Preview::Text("/a/report.pdf\n/b/photo.png".to_owned()));
    }

    fn item(content_type: &str, raw: &str, description: Option<&str>, sensitive: bool) -> ClipboardItem {
        ClipboardItem {
            id: 1,
            content_type: content_type.to_owned(),
            raw_content: raw.to_owned(),
            category: None,
            groups: Vec::new(),
            is_permanent: false,
            created_at: String::new(),
            description: description.map(str::to_owned),
            is_manual: false,
            is_sensitive: sensitive,
        }
    }

    fn label(item: ClipboardItem) -> String {
        Entry::from(item).label
    }

    #[test]
    fn label_is_one_short_line_and_prefers_the_description() {
        assert_eq!(label(item("text", "a\n  b\tc", None, false)), "a b c");
        assert_eq!(label(item("text", "body", Some("Title"), false)), "Title");
        assert_eq!(label(item("text", &"x".repeat(200), None, false)).chars().count(), 120);
    }

    #[test]
    fn sensitive_content_is_never_shown() {
        assert_eq!(label(item("text", "enc:v1:abc", None, true)), "••••••••");
        assert_eq!(label(item("text", "enc:v1:abc", Some("Bank"), true)), "Bank");
    }

    #[test]
    fn preview_holds_the_whole_text_and_nothing_sensitive() {
        let long = "line one\n".repeat(50);
        assert_eq!(Entry::from(item("text", &long, None, false)).preview, Preview::Text(long));
        assert_eq!(Entry::from(item("image", "hash", None, false)).preview, Preview::Image);
        assert_eq!(Entry::from(item("text", "enc:v1:abc", Some("Bank"), true)).preview, Preview::Sealed);
        let sealed = Entry::from(item("image", "hash", None, true));
        assert_eq!((sealed.preview, sealed.image, sealed.label.as_str()), (Preview::Sealed, None, "••••••••"));
    }

    #[test]
    fn entry_keeps_what_pin_and_delete_need() {
        let mut source = item("text", "body", Some("Title"), false);
        source.is_permanent = true;
        source.groups = vec!["Work".to_owned()];
        let entry = Entry::from(source);
        assert_eq!((entry.pinned, entry.groups, entry.description.as_deref()), (true, vec!["Work".to_owned()], Some("Title")));
    }

    #[test]
    fn images_carry_their_blob_hash() {
        let entry = Entry::from(item("image", "hash", None, false));
        assert_eq!((entry.label.as_str(), entry.image.as_deref()), ("Image", Some("hash")));
    }
}
