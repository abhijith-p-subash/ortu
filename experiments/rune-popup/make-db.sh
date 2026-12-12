#!/bin/sh
# Builds the prototype data directory from the live database, opened read-only.
# Sensitive entries and members of secure groups are removed from the copy.
set -eu
case "$(uname)" in
  Darwin) data="$HOME/Library/Application Support" ;;
  *) data="$HOME/.local/share" ;;
esac
# Takes no arguments: the output is deleted first, so its path must never come from outside.
live="$data/com.ortu.clipboard/ortu.db"
dir="$data/ortu-rune-proto"
out="$dir/ortu.db"
umask 077
mkdir -p "$dir"
chmod 700 "$dir"
# Filter a temporary file and rename it only on success, so an unfiltered copy
# is never left where the popup reads.
tmp="$dir/ortu.db.tmp"
trap 'rm -f "$tmp" "$tmp-journal" "$tmp-wal" "$tmp-shm"' EXIT
rm -f "$tmp" "$out" "$out-wal" "$out-shm"
sqlite3 -readonly "$live" "VACUUM INTO '$(printf %s "$tmp" | sed "s/'/''/g")'"
sqlite3 -bail "$tmp" >/dev/null <<'SQL'
PRAGMA secure_delete = ON;
PRAGMA foreign_keys = ON;
DELETE FROM history WHERE COALESCE(is_sensitive, 0) = 1
  OR id IN (SELECT ig.item_id FROM item_groups ig
            JOIN groups g ON g.id = ig.group_id WHERE g.is_secure = 1);
DELETE FROM blobs
  WHERE hash NOT IN (SELECT raw_content FROM history WHERE content_type = 'image');
-- Deleted text stays in the search index until it is rebuilt.
INSERT INTO history_fts(history_fts) VALUES ('rebuild');
VACUUM;
SQL
mv "$tmp" "$out"
printf '%s entries copied to %s\n' "$(sqlite3 "$out" 'SELECT COUNT(*) FROM history')" "$out"
