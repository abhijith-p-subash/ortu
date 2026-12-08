//! Experimental Rune version of Ortu's quick popup. Linux (Wayland) only.
//!
//! `ortu-rune-popup [db]` starts resident and shows the popup; `ortu-rune-popup --show`
//! asks the running instance to show it again.

mod history;

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rune::tok::{self, type_};
use rune::{
    App, AppHandle, AppSpec, Color, Cx, El, GrowthSpec, Image, ImageCache, Key, KeyEvent, ScrollSpec,
    SurfaceFit, TextEdit, Tx, Waker, WindowOptions, WindowSpec, col, el, row, text, text_input,
};

use history::{Entry, Kind};

const ROW: f32 = 36.0;

struct Popup {
    db: PathBuf,
    entries: Vec<Entry>,
    found: Vec<usize>,
    thumbs: Vec<Option<Image>>,
    cache: Option<ImageCache>,
    query: TextEdit,
    picked: usize,
    me: AppHandle<Popup>,
}

impl Popup {
    /// Reloads the history and resets the search, as each opening of the popup does.
    fn refresh(&mut self) {
        self.entries = history::load(&self.db).unwrap_or_else(|e| {
            eprintln!("cannot read {}: {e}", self.db.display());
            Vec::new()
        });
        self.thumbs = self
            .entries
            .iter()
            .map(|e| match (&e.kind, &self.cache) {
                (Kind::Image { thumb, .. }, Some(cache)) => Some(cache.load(thumb.clone())),
                _ => None,
            })
            .collect();
        self.query.clear();
        self.query.focused = true;
        self.filter();
    }

    fn filter(&mut self) {
        self.found = history::search(&self.entries, &self.query.text);
        self.picked = 0;
    }

    fn step(&mut self, down: bool, tx: &mut Tx) {
        let last = self.found.len().saturating_sub(1);
        self.picked = if down { (self.picked + 1).min(last) } else { self.picked.saturating_sub(1) };
        if let Some(&i) = self.found.get(self.picked) {
            tx.scroll_into_view(row_key(self.entries[i].id));
        }
    }

    fn paste(&mut self, tx: &mut Tx) {
        let Some(&i) = self.found.get(self.picked) else { return };
        let (mime, bytes) = match &self.entries[i].kind {
            Kind::Text(body) => ("text/plain;charset=utf-8".to_owned(), body.clone().into_bytes()),
            Kind::Image { hash, .. } => match history::image(&self.db, hash) {
                Ok(found) => found,
                Err(e) => return eprintln!("cannot read image: {e}"),
            },
        };
        tx.close_window();
        std::thread::spawn(move || {
            if let Err(e) = copy_and_paste(&mime, &bytes) {
                eprintln!("paste failed: {e}");
            }
        });
    }
}

fn copy_and_paste(mime: &str, bytes: &[u8]) -> std::io::Result<()> {
    let mut copy = Command::new("wl-copy").args(["--type", mime]).stdin(Stdio::piped()).spawn()?;
    copy.stdin.take().expect("piped stdin").write_all(bytes)?;
    copy.wait()?;
    // Give the compositor time to focus the previous window.
    std::thread::sleep(Duration::from_millis(80));
    Command::new("wtype").args(["-M", "ctrl", "-k", "v", "-m", "ctrl"]).status()?;
    Ok(())
}

fn row_key(id: i64) -> String {
    format!("row-{id}")
}

fn entry_row(s: &Popup, n: usize) -> El {
    let t = tok::theme(true);
    let i = s.found[n];
    let entry = &s.entries[i];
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
    if let Some(Some(img)) = s.thumbs.get(i) {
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
        .on_input_change(|s: &mut Popup, _| s.filter())
        .on_submit(Popup::paste);
    let rows = col().key("rows").w_full().growth(GrowthSpec::default()).virtual_rows(
        s.found.len(),
        ROW,
        |s: &Popup, n| row_key(s.entries[s.found[n]].id).into(),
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
            let mut command = String::new();
            if stream.take(16).read_to_string(&mut command).is_err() {
                continue;
            }
            let asked = Instant::now();
            me.update(move |s, _| {
                s.refresh();
                eprintln!("show: reloaded in {:?}", asked.elapsed());
            });
            me.show();
            me.focus();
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
    let db = arg.map(PathBuf::from).unwrap_or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        home.join(".local/share/ortu-rune-proto/proto.db")
    });

    rune::run_windows(move |_| {
        let spec = AppSpec::<Popup> {
            setup: Some(|s: &mut Popup, waker: Waker| {
                s.cache = Some(ImageCache::new(waker));
                s.refresh();
                listen(s.me.clone());
            }),
            ..AppSpec::new("Ortu Rune popup", (550.0, 450.0), || unreachable!(), view)
        };
        let app = App::new(spec).app_id("ortu-rune-popup").keep_running();
        let me = app.handle();
        let app = app
            .init(move || Popup {
                db,
                entries: Vec::new(),
                found: Vec::new(),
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
