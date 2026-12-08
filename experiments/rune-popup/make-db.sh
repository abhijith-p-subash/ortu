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
rm -f "$out" "$out-wal" "$out-shm"
sqlite3 -readonly "$live" "VACUUM INTO '$(printf %s "$out" | sed "s/'/''/g")'"
sqlite3 "$out" <<'SQL'
PRAGMA secure_delete = ON;
PRAGMA foreign_keys = ON;
DELETE FROM history WHERE COALESCE(is_sensitive, 0) = 1
  OR id IN (SELECT ig.item_id FROM item_groups ig
            JOIN groups g ON g.id = ig.group_id WHERE g.is_secure = 1);
DELETE FROM blobs
  WHERE hash NOT IN (SELECT raw_content FROM history WHERE content_type = 'image');
VACUUM;
SQL
printf '%s entries copied to %s\n' "$(sqlite3 "$out" 'SELECT COUNT(*) FROM history')" "$out"
