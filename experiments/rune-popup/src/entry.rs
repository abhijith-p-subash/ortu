//! What a list row shows for a history item.

use ortu_core::db::ClipboardItem;

pub struct Entry {
    pub id: i64,
    pub label: String,
    /// Blob hash of an image entry.
    pub image: Option<String>,
}

impl From<ClipboardItem> for Entry {
    fn from(item: ClipboardItem) -> Self {
        let image = (item.content_type == "image").then(|| item.raw_content.clone());
        let description = item.description.filter(|d| !d.is_empty());
        let shown = match description {
            Some(description) => description,
            None if item.is_sensitive => "••••••••".to_owned(),
            None if image.is_some() => "Image".to_owned(),
            None => item.raw_content,
        };
        let line = shown.split_whitespace().collect::<Vec<_>>().join(" ");
        Entry { id: item.id, label: line.chars().take(60).collect(), image }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(label(item("text", &"x".repeat(200), None, false)).chars().count(), 60);
    }

    #[test]
    fn sensitive_content_is_never_shown() {
        assert_eq!(label(item("text", "enc:v1:abc", None, true)), "••••••••");
        assert_eq!(label(item("text", "enc:v1:abc", Some("Bank"), true)), "Bank");
    }

    #[test]
    fn images_carry_their_blob_hash() {
        let entry = Entry::from(item("image", "hash", None, false));
        assert_eq!((entry.label.as_str(), entry.image.as_deref()), ("Image", Some("hash")));
    }
}
