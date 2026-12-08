//! Experimental Rune version of Ortu's quick popup, over `ortu-core`. Linux and macOS.
//!
//! `ortu-rune-popup [data-dir]` starts resident, records the clipboard and shows the popup;
//! `ortu-rune-popup --show` asks the running instance to show it again. On macOS Cmd+Ctrl+V does
//! the same.

mod capture;
mod entry;

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ortu_core::db::ClipboardDB;
use ortu_core::{crypto, paste};
use rune::tok::{self, type_};
use rune::{
    App, AppHandle, AppSpec, Color, Cx, El, GrowthSpec, Image, ImageCache, Key, KeyEvent, ScrollSpec,
    SurfaceFit, TextEdit, Tx, Waker, WindowOptions, WindowSpec, col, el, row, text, text_input,
};

use entry::Entry;

const ROW: f32 = 36.0;

struct Popup {
    data_dir: PathBuf,
    db: Arc<ClipboardDB>,
    entries: Vec<Entry>,
    thumbs: Vec<Option<Image>>,
    cache: Option<ImageCache>,
    query: TextEdit,
    picked: usize,
    me: AppHandle<Popup>,
}

impl Popup {
    /// Resets the search, as each opening of the popup does.
    fn refresh(&mut self) {
        self.query.clear();
        self.query.focused = true;
        self.search();
    }

    fn search(&mut self) {
        let query = Some(self.query.text.clone()).filter(|q| !q.is_empty());
        let items = self.db.get_history(query).unwrap_or_else(|e| {
            eprintln!("cannot read the history: {e}");
            Vec::new()
        });
        self.entries = items.into_iter().map(Entry::from).collect();
        self.thumbs = self
            .entries
            .iter()
            .map(|e| {
                let hash = e.image.as_ref()?;
                let thumb = self.db.get_blob_thumb(hash).ok()?;
                Some(self.cache.as_ref()?.load(thumb))
            })
            .collect();
        self.picked = 0;
    }

    fn step(&mut self, down: bool, tx: &mut Tx) {
        let last = self.entries.len().saturating_sub(1);
        self.picked = if down { (self.picked + 1).min(last) } else { self.picked.saturating_sub(1) };
        if let Some(entry) = self.entries.get(self.picked) {
            tx.scroll_into_view(row_key(entry.id));
        }
    }

    fn paste(&mut self, tx: &mut Tx) {
        let Some(entry) = self.entries.get(self.picked) else { return };
        let key = || crypto::get_or_create_key(&self.data_dir);
        if let Err(e) = paste::copy_item(&self.db, entry.id, key) {
            return eprintln!("cannot copy the entry: {e}");
        }
        tx.close_window();
        #[cfg(target_os = "macos")]
        paste::hide_application();
        #[cfg(target_os = "macos")]
        if !paste::accessibility_trusted() {
            return eprintln!(
                "copied, not pasted: allow this program in System Settings -> Privacy & Security -> Accessibility"
            );
        }
        let db = self.db.clone();
        std::thread::spawn(move || {
            // Give the system time to focus the previous window.
            std::thread::sleep(Duration::from_millis(if cfg!(target_os = "macos") { 200 } else { 80 }));
            if let Err(e) = paste::send_paste_shortcut(&db) {
                eprintln!("paste failed: {e}");
            }
        });
    }

    fn open(&mut self) {
        self.refresh();
        // `open` also activates the app, which stays hidden after a paste on macOS.
        self.me.open();
    }
}

fn row_key(id: i64) -> String {
    format!("row-{id}")
}

fn entry_row(s: &Popup, n: usize) -> El {
    let t = tok::theme(true);
    let entry = &s.entries[n];
    let on = n == s.picked;
    let ink = if on { Color::WHITE } else { t.text };
    let mut line = row()
        .key(row_key(entry.id))
        .w_full()
        .h(ROW)
        .px(12.0)
        .gap(10.0)
        .radius(8.0)
        .center_y()
        .fill(if on { tok::accent(0, true).alpha(0.85) } else { Color::TRANSPARENT });
    if let Some(Some(img)) = s.thumbs.get(n) {
        line = line.child(el().size(48.0, 30.0).pixels_fit(img.pixels(), SurfaceFit::Fit));
    }
    line.child(text(entry.label.clone()).font(type_::BODY).color(ink))
        .on_press_tx(move |s: &mut Popup, tx| {
            s.picked = n;
            s.paste(tx);
        })
}

fn view(s: &Popup, _: &mut Cx<Popup>) -> El {
    let t = tok::theme(true);
    let field = text_input(&s.query, type_::BODY.lh(26.0))
        .key("query")
        .label("Search clipboard")
        .single_line()
        .grow(1.0)
        .color(t.text)
        .placeholder("Search clipboard", t.text_secondary)
        .on_edit(|s: &mut Popup| &mut s.query)
        .on_input_key(|s: &mut Popup, ev: &KeyEvent, tx: &mut Tx| {
            match ev.key {
                Key::Down => s.step(true, tx),
                Key::Up => s.step(false, tx),
                Key::Escape => tx.close_window(),
                _ => return false,
            }
            true
        })
        .on_input_change(|s: &mut Popup, _| s.search())
        .on_submit(Popup::paste);
    let rows = col().key("rows").w_full().growth(GrowthSpec::default()).virtual_rows(
        s.entries.len(),
        ROW,
        |s: &Popup, n| row_key(s.entries[n].id).into(),
        entry_row,
    );
    col()
        .w_full()
        .h_full()
        .fill(t.card)
        .child(row().h(48.0).px(16.0).center_y().child(field))
        .child(el().h(1.0).w_full().fill(t.separator))
        .child(col().key("list").grow(1.0).w_full().padding(6.0).scroll(ScrollSpec::default()).child(rows))
}

fn default_data_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/ortu-rune-proto")
    } else {
        home.join(".local/share/ortu-rune-proto")
    }
}

fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    dir.join("ortu-rune-popup.sock")
}

fn listen(me: AppHandle<Popup>) {
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(e) => return eprintln!("cannot listen on {}: {e}", path.display()),
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            // A client that never writes must not block later requests.
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut command = String::new();
            if stream.take(16).read_to_string(&mut command).is_err() {
                continue;
            }
            let asked = Instant::now();
            me.update(move |s, _| {
                s.open();
                eprintln!("show: reloaded in {:?}", asked.elapsed());
            });
        }
    });
}

fn main() {
    let arg = std::env::args().nth(1);
    if arg.as_deref() == Some("--show") {
        if let Err(e) = UnixStream::connect(socket_path()).and_then(|mut s| s.write_all(b"show")) {
            eprintln!("no running instance: {e}");
            std::process::exit(1);
        }
        return;
    }
    // A second instance would record every copy twice and take over the socket.
    if UnixStream::connect(socket_path()).and_then(|mut s| s.write_all(b"show")).is_ok() {
        eprintln!("already running: asked it to show the popup");
        return;
    }
    let data_dir = arg.map(PathBuf::from).unwrap_or_else(default_data_dir);
    // Its own data, seeded by make-db.sh: never the live Ortu database.
    let db = match ClipboardDB::open(Some(&data_dir)) {
        Ok(db) => Arc::new(db),
        Err(e) => {
            eprintln!("cannot open {}: {e}", data_dir.display());
            std::process::exit(1);
        }
    };

    rune::run_windows(move |_| {
        let spec = AppSpec::<Popup> {
            setup: Some(|s: &mut Popup, waker: Waker| {
                s.cache = Some(ImageCache::new(waker));
                s.refresh();
                ortu_core::clipboard::start_listener(capture::Host {
                    db: s.db.clone(),
                    data_dir: s.data_dir.clone(),
                });
                listen(s.me.clone());
            }),
            ..AppSpec::new("Ortu Rune popup", (550.0, 450.0), || unreachable!(), view)
        };
        let app = App::new(spec).app_id("ortu-rune-popup").keep_running();
        let me = app.handle();
        let app = app
            .init(move || Popup {
                data_dir,
                db,
                entries: Vec::new(),
                thumbs: Vec::new(),
                cache: None,
                query: TextEdit::new(""),
                picked: 0,
                me,
            })
            .on_focus(|_, focused, tx| {
                if !focused {
                    tx.close_window();
                }
            });
        // On Linux the compositor binds the key and runs `--show`.
        #[cfg(target_os = "macos")]
        let app = app.global_shortcut("cmd+ctrl+v", |s, _| s.open());
        let options = WindowOptions {
            borderless: true,
            resizable: false,
            // A fixed size makes niri float the window without a window rule.
            min_size: Some((550.0, 450.0)),
            max_size: Some((550.0, 450.0)),
            ..Default::default()
        };
        let windows: Vec<rune::AnyWindowSpec> = vec![WindowSpec::from_app("popup", app).options(options).into()];
        windows
    });
}
