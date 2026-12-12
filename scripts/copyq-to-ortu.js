// Exports CopyQ history to an Ortu backup file. See docs/MIGRATING_FROM_COPYQ.md.
//   copyq eval - < copyq-to-ortu.js

// Tabs that are never read. Keep password tabs here.
var SKIP_TABS = ['Pass'];

// Tabs imported as secure groups: Ortu encrypts them on import. To bring a
// password tab over, move it from SKIP_TABS to this list. The exported file
// still holds it in clear, so delete the file right after importing.
var SECURE_TABS = [];

// CopyQ's main history tab: its items stay ungrouped.
var HISTORY_TAB = '&clipboard';

var NOTES = 'application/x-copyq-item-notes';
var TAGS = 'application/x-copyq-tags';

// CopyQ keeps no timestamps, so dates are made up to preserve each tab's order.
function timestamp(secondsAgo) {
    return new Date(Date.now() - secondsAgo * 1000)
        .toISOString().replace('T', ' ').slice(0, 19);
}

var history = [];
var groups = [];
var skipped = 0;
var tabs = tab();

for (var t = 0; t < tabs.length; ++t) {
    var name = tabs[t];
    if (SKIP_TABS.indexOf(name) !== -1)
        continue;

    var group = name === HISTORY_TAB ? null : name.replace(/&/g, '');
    if (group)
        groups.push({
            id: 0, name: group, is_system: false,
            is_secure: SECURE_TABS.indexOf(name) !== -1
        });

    tab(name);
    for (var row = 0; row < size(); ++row) {
        var text = str(read('text/plain', row));
        if (!text.trim()) {
            ++skipped; // images and other non-text items
            continue;
        }

        var label = [str(read(NOTES, row)), str(read(TAGS, row))]
            .filter(function (part) { return part.trim() !== ''; })
            .join(' ');

        history.push({
            id: 0,
            content_type: 'text',
            raw_content: text,
            category: null,
            groups: group ? [group] : [],
            is_permanent: false,
            created_at: timestamp(history.length),
            description: label || null,
            is_manual: false,
            is_sensitive: false
        });
    }
}

var path = Dir().homePath() + '/copyq-to-ortu.json';
var file = new File(path);
if (!file.openWriteOnly())
    throw 'Cannot write ' + path;
file.write(JSON.stringify({ history: history, groups: groups, exported_at: timestamp(0) }));
file.close();

print(history.length + ' entries written to ' + path + ' (' + skipped + ' non-text skipped)\n');
