#!/bin/sh
# Builds the prototype database from the live one, opened read-only.
# Sensitive entries and members of secure groups are never copied.
set -eu
# Takes no arguments: the output is deleted first, so its path must never come from outside.
live="$HOME/.local/share/com.ortu.clipboard/ortu.db"
out="$HOME/.local/share/ortu-rune-proto/proto.db"
mkdir -p "$(dirname "$out")"
chmod 700 "$(dirname "$out")"
rm -f "$out"
umask 077
sqlite3 "$out" <<SQL
ATTACH 'file:$live?mode=ro' AS live;
CREATE TABLE history AS SELECT id, content_type, raw_content, description, created_at
  FROM live.history
  WHERE COALESCE(is_sensitive, 0) = 0
    AND id NOT IN (SELECT ig.item_id FROM live.item_groups ig
                   JOIN live.groups g ON g.id = ig.group_id WHERE g.is_secure = 1);
CREATE TABLE blobs AS SELECT hash, mime, data, thumb FROM live.blobs
  WHERE hash IN (SELECT raw_content FROM history WHERE content_type = 'image');
SQL
sqlite3 "$out" "SELECT COUNT(*) || ' entries copied to $out' FROM history"
