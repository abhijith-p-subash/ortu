# Migrating from CopyQ

[`scripts/copyq-to-ortu.js`](../scripts/copyq-to-ortu.js) exports your CopyQ items
to a file that Ortu can import. It only reads from CopyQ.

## What is migrated

| CopyQ | Ortu |
|-------|------|
| Text items | Text entries |
| Notes and tags | Description (searchable) |
| Each tab | A group with the same name |
| Main clipboard tab | Ungrouped history |
| Images and other non-text items | **Not migrated** (they are counted and reported) |
| Dates | Not stored by CopyQ: order within each tab is kept, dates are the export time |

## Password tabs

The exported file is **plain text**. A tab called `Pass` is skipped by default and
never read. Edit `SKIP_TABS` at the top of the script to match your own password
tabs **before** running it. Entries imported into Ortu are not encrypted: mark
them as sensitive by hand if you decide to bring any over.

## Steps

1. Keep CopyQ running and download the script.
2. Run it:

   Linux and macOS:

   ```sh
   copyq eval - < copyq-to-ortu.js
   ```

   Windows (PowerShell):

   ```powershell
   Get-Content -Raw copyq-to-ortu.js | & "C:\Program Files\CopyQ\copyq.exe" eval -
   ```

   It writes `copyq-to-ortu.json` to your home folder.
3. In Ortu, open the main window, choose **Restore**, keep **Merge**, and select
   that file.
4. **Delete `copyq-to-ortu.json`.**

## Max items

Entries that came from a tab belong to a group, so Ortu never rotates them out.
Entries from the main clipboard tab are ordinary history: if **Settings → History →
Max items** is lower than their number, the oldest ones are removed on the next
copy. Leave it on **Unlimited** if you want to keep them all.

## Tested with

CopyQ 17.0.0 on Linux. The Windows and macOS commands have not been tested.
