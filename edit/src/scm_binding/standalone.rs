//! **The standalone program's Scheme session** (docs/editor-crate-plan.md,
//! E4): the kernel prims the shell asks a host for (00-base.scm's list),
//! answered from `crate::app`'s three panes, and the session that boots the
//! shell and takes the window's events. Here because it names the VM; the
//! window (`bin/edit.rs`) and the layout (`app.rs`) do not.

use scm::Val;

use super::{val_num, val_text};
use crate::app;

/// The host's Scheme: ray's helpers (`host/prelude.scm`) before the shell,
/// the program's hooks (`host/standalone.scm`) after it.
const HOST_PRELUDE: &str = "host/prelude";
const HOST_SETUP: &str = "host/standalone";
/// Its colours (`set-color`, M-x load-theme), and the themes it ships, each
/// a `define-theme` in `edit/scm/themes/`.
const HOST_THEMES: &str = "host/themes";
const THEMES: &[&str] = &["themes/one-dark", "themes/doom-one", "themes/dracula", "themes/nano-light", "themes/nano-dark"];

fn os_stat(path: &str) -> Val {
    let Ok(md) = std::fs::metadata(path) else { return Val::Bool(false) };
    let modified = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64());
    let entry = |k: &str, v: Val| Val::Pair(Box::new(Val::Keyword(k.into())), Box::new(v));
    Val::List(vec![
        entry("mode", Val::Keyword(if md.is_dir() { "directory" } else { "file" }.into())),
        entry("size", Val::Int(md.len() as i64)),
        entry("modified", Val::Float(modified)),
    ])
}

/// The kernel prims, as the modeler's `script/panes.rs` and ray's binding
/// answer them, over `app`'s panes and the file system.
fn install_host_prims(interp: &mut scm::Interp) -> Result<(), scm::EmbedError> {
    let id = |args: &[Val]| val_num(args, 0) as u32;
    interp.define_fn("%focused-pane", |_| Ok(Val::Int(app::focused() as i64)))?;
    interp.define_fn("%typing-pane", |_| Ok(app::typing().map_or(Val::Bool(false), |t| Val::Int(t as i64))))?;
    interp.define_fn("%focus-pane", move |args| {
        app::focus(id(args));
        Ok(Val::Bool(false))
    })?;
    interp.define_fn("%hold-typing", move |args| {
        app::hold_typing(id(args));
        Ok(Val::Bool(false))
    })?;
    interp.define_fn("%release-typing", |_| {
        app::release_typing();
        Ok(Val::Bool(false))
    })?;
    interp.define_fn("%pane-at", |args| {
        Ok(match app::pane_at(val_num(args, 0), val_num(args, 1)) {
            Some(id) => Val::List(vec![Val::Int(id as i64), Val::Str(app::kind_name(id).unwrap_or("text").into())]),
            None => Val::Bool(false),
        })
    })?;
    interp.define_fn("%pane-rect", move |args| {
        Ok(match app::rect(id(args)) {
            Some(r) => Val::List(vec![Val::Int(r.x as i64), Val::Int(r.y as i64), Val::Int(r.w as i64), Val::Int(r.h as i64)]),
            None => Val::Bool(false),
        })
    })?;
    interp.define_fn("%set-pie-delay", |args| {
        app::set_pie_delay(val_num(args, 0).max(0.0) as u64);
        Ok(Val::Bool(false))
    })?;
    // `(%show-panel :terminal / :repl / #f)` — what the bottom panel shows,
    // or hide it; `(%panel)` answers which, or #f.
    interp.define_fn("%show-panel", |args| {
        app::show_panel(match val_text(args, 0).as_deref() {
            Some("terminal") => Some(app::Panel::Terminal),
            Some("repl") => Some(app::Panel::Repl),
            _ => None,
        });
        Ok(Val::Bool(false))
    })?;
    interp.define_fn("%panel", |_| {
        Ok(match app::panel() {
            Some(app::Panel::Terminal) => Val::Keyword("terminal".into()),
            Some(app::Panel::Repl) => Val::Keyword("repl".into()),
            None => Val::Bool(false),
        })
    })?;
    // `(%set-color :slot 0xRRGGBB)` / `(%get-color :slot)` — the colours,
    // by the modeler's slot names (host/themes.scm). An unknown slot sets
    // nothing and answers #f.
    interp.define_fn("%set-color", |args| {
        let set = val_text(args, 0).is_some_and(|name| app::set_color(&name, val_num(args, 1) as u32));
        Ok(Val::Bool(set))
    })?;
    interp.define_fn("%get-color", |args| {
        Ok(val_text(args, 0).and_then(|name| app::color(&name)).map_or(Val::Bool(false), |c| Val::Int(c as i64)))
    })?;
    // `(%snapshot NAME)` → the path of a PNG of the window as it would be
    // drawn now, at half size, in a folder of this run's under the system's
    // temporary one (view-themes' pictures). Each call a new file, so a page
    // showing an older one reads the new one afresh.
    interp.define_fn("%snapshot", |args| {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let name: String = val_text(args, 0).unwrap_or_default().chars().filter(|c| c.is_alphanumeric() || *c == '-').collect();
        let dir = std::env::temp_dir().join(format!("edit-shots-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = dir.join(format!("{name}-{n}.png"));
        app::snapshot(&path)?;
        Ok(Val::Str(path.to_string_lossy().into_owned()))
    })?;
    // `(%show-files on)` / `(%files-shown?)` — the file tree's column.
    interp.define_fn("%show-files", |args| {
        app::show_files(!matches!(args.first(), Some(Val::Bool(false)) | None));
        Ok(Val::Bool(false))
    })?;
    interp.define_fn("%files-shown?", |_| Ok(Val::Bool(app::files_shown())))?;
    // `(%show-agent on)` / `(%agent-shown?)` — the agent's column.
    interp.define_fn("%show-agent", |args| {
        app::show_agent(!matches!(args.first(), Some(Val::Bool(false)) | None));
        Ok(Val::Bool(false))
    })?;
    interp.define_fn("%agent-shown?", |_| Ok(Val::Bool(app::agent_shown())))?;
    // `(%suggest-mark on)` — light or dim the strip's suggestions mark.
    interp.define_fn("%suggest-mark", |args| {
        app::set_suggest(!matches!(args.first(), Some(Val::Bool(false)) | None));
        Ok(Val::Bool(false))
    })?;
    // `(%git-ignored dir)` — what git ignores under DIR, relative to it, an
    // ignored directory once with a trailing `/` (ray's prim of the same
    // name, which a standalone without ray answers itself); () outside git.
    interp.define_fn("%git-ignored", |args| {
        let Some(dir) = val_text(args, 0) else { return Ok(Val::List(Vec::new())) };
        let out = std::process::Command::new("git")
            .args(["-C", &dir, "ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"])
            .stderr(std::process::Stdio::null())
            .output();
        Ok(Val::List(match out {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
                .split('\0')
                .filter(|p| !p.is_empty())
                .map(|p| Val::Str(p.to_string()))
                .collect(),
            _ => Vec::new(),
        }))
    })?;
    // `(%read-status text)` — complete, incomplete or invalid, by scm's
    // reader: whether the REPL's RET submits or continues the form.
    interp.define_fn("%read-status", |args| {
        Ok(Val::Sym(
            match scm::parse_status(&val_text(args, 0).unwrap_or_default()) {
                scm::ParseStatus::Complete => "complete",
                scm::ParseStatus::Incomplete => "incomplete",
                scm::ParseStatus::Invalid(_) => "invalid",
            }
            .into(),
        ))
    })?;
    interp.define_fn("%quit", |_| {
        app::request_quit();
        Ok(Val::Bool(false))
    })?;
    interp.define_fn("%os-clock", |_| {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        Ok(Val::Float(START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()))
    })?;
    interp.define_fn("%os-stat", |args| Ok(val_text(args, 0).map_or(Val::Bool(false), |p| os_stat(&p))))?;
    interp.define_fn("%os-dir", |args| {
        let Some(path) = val_text(args, 0) else { return Ok(Val::Bool(false)) };
        let Ok(entries) = std::fs::read_dir(&path) else { return Ok(Val::Bool(false)) };
        Ok(Val::List(entries.flatten().map(|e| Val::Str(e.file_name().to_string_lossy().into_owned())).collect()))
    })?;
    // `(%os-mkdir path)` — make the directory PATH and any missing above it.
    interp.define_fn("%os-mkdir", |args| {
        let Some(path) = val_text(args, 0) else { return Err("%os-mkdir: a path".into()) };
        std::fs::create_dir_all(&path).map_err(|e| format!("{path}: {e}"))?;
        Ok(Val::Bool(true))
    })?;
    interp.define_fn("%os-realpath", |args| {
        Ok(val_text(args, 0)
            .and_then(|p| std::fs::canonicalize(p).ok())
            .map_or(Val::Bool(false), |p| Val::Str(p.to_string_lossy().into_owned())))
    })?;
    Ok(())
}

/// A string as a Scheme literal.
fn lit(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn bool_lit(b: bool) -> &'static str {
    if b { "#t" } else { "#f" }
}

/// The standalone editor's image: the shell, its hooks, the user's init.
pub struct Session {
    interp: scm::Interp,
}

impl Session {
    /// Boot: the editor's prims and the host's, ray's helpers, the shell,
    /// the program's hooks — then `init` (the user's file, if it exists) —
    /// then each of `files` opened as a buffer. An error in `init` or a
    /// file is reported in the transcript, not fatal: the editor is how
    /// you fix a broken init.
    pub fn boot(init: Option<&std::path::Path>, files: &[String]) -> Result<Session, String> {
        app::install_host();
        let mut interp = scm::Interp::new().map_err(|e| e.to_string())?;
        super::install(&mut interp, &mut |_| {}).map_err(|e| e.to_string())?;
        install_host_prims(&mut interp).map_err(|e| e.to_string())?;
        let load = |interp: &mut scm::Interp, name: &str| -> Result<(), String> {
            let (src, path) = super::shell_source(name)?;
            interp.eval_named(&src, &path).map(|_| ()).map_err(|e| format!("{name}: {e}"))
        };
        load(&mut interp, HOST_PRELUDE)?;
        for name in super::SHELL {
            load(&mut interp, name)?;
        }
        load(&mut interp, HOST_SETUP)?;
        load(&mut interp, HOST_THEMES)?;
        for name in THEMES {
            load(&mut interp, name)?;
        }
        let mut session = Session { interp };
        session.call("(edit-greeting)");
        // The user's themes and the last M-x load-theme, before init.
        session.call("(themes-boot)");
        if let Some(init) = init.filter(|p| p.exists()) {
            let path = init.to_string_lossy();
            session.call(&format!(
                "(guard (e (#t (*transcript-append* (string-append \"init: \" (if (string? e) e (*show-value* e))) :error))) \
                   (load {}))",
                lit(&path)
            ));
        }
        // The tests answer no backend question unless they ask for one.
        if cfg!(test) {
            session.call("(set! *ask-backend-on-send* #f)");
        }
        for f in files {
            session.call(&format!("(open-path {})", lit(f)));
        }
        let names: Vec<String> = files.iter().map(|f| lit(f)).collect();
        session.call(&format!("(edit-open-files (list {}))", names.join(" ")));
        // The strip's suggestions mark, for the project that file is in.
        session.call("(suggest-on?)");
        session.call("(focus-scene-editor)");
        Ok(session)
    }

    /// Evaluate `src` in the image; an error goes to the transcript (a
    /// command's own errors reach the echo through run-command first).
    pub fn call(&mut self, src: &str) {
        if let Err(e) = self.interp.eval(src) {
            let line = format!("error: {e}");
            crate::textpane::append(app::TRANSCRIPT, crate::textpane::Style::Error, &line);
            app::mark_dirty();
        }
    }

    pub fn key(&mut self, desc: &str) {
        self.call(&format!("(on-key {})", lit(desc)));
    }

    pub fn text(&mut self, text: &str) {
        self.call(&format!("(on-text {})", lit(text)));
    }

    pub fn click(&mut self, x: f64, y: f64, shift: bool, ctrl: bool) {
        self.call(&format!("(on-click {x:.1} {y:.1} {} {})", bool_lit(shift), bool_lit(ctrl)));
    }

    pub fn drag(&mut self, dx: f64, dy: f64, alt: bool, shift: bool) {
        self.call(&format!("(on-mouse-drag :left {dx:.1} {dy:.1} {} {})", bool_lit(alt), bool_lit(shift)));
    }

    pub fn release(&mut self, x: f64, y: f64) {
        self.call(&format!("(on-release {x:.1} {y:.1})"));
    }

    pub fn wheel(&mut self, d: f64, x: f64, y: f64, alt: bool, shift: bool) {
        self.call(&format!("(on-wheel {d:.3} {x:.1} {y:.1} {} {})", bool_lit(alt), bool_lit(shift)));
    }

    pub fn cursor_move(&mut self, x: f64, y: f64) {
        self.call(&format!("(on-cursor-move {x:.1} {y:.1})"));
    }

    pub fn menu_press(&mut self, x: f64, y: f64, shift: bool) {
        self.call(&format!("(on-menu-press {x:.1} {y:.1} {})", bool_lit(shift)));
    }

    pub fn menu_hold(&mut self) {
        self.call("(on-menu-hold)");
    }

    pub fn menu_drag(&mut self, x: f64, y: f64) {
        self.call(&format!("(on-menu-drag {x:.1} {y:.1})"));
    }

    pub fn menu_release(&mut self, x: f64, y: f64) {
        self.call(&format!("(on-menu-release {x:.1} {y:.1})"));
    }

    /// Escape, by the modeler's ladder: an open completion closes, then a vi
    /// editor leaves its mode, then an open menu closes, then a typing pane
    /// lets go of the keyboard. Answers whether anything took it.
    pub fn escape(&mut self) -> bool {
        // A value's field open on a page (29-settings): Escape puts the old
        // value back and that is all it does.
        if crate::valuefield::active() {
            self.call("(%value-edit-cancel)");
            return true;
        }
        let typing = app::typing();
        // A terminal's program gets Escape, as every other key (D4): vi in a
        // terminal needs it. C-x o is how the keyboard leaves.
        if let Some(t) = typing.filter(|&t| crate::termpane::is_open(t)) {
            return crate::termpane::key(t, "escape");
        }
        if crate::textpane::overlay_active() {
            crate::textpane::clear_completions();
            self.call("(begin (editor-comp-cancel) (on-menu-cancel))");
            return true;
        }
        // A query-replace running stops, and a search's single keys end:
        // Escape is one of their quit keys, ahead of vi's own use of it (an
        // open ? menu closes first, above).
        if self.eval_to_string("(if (search-escape) 1 0)").as_deref() == Ok("1") {
            return true;
        }
        // A suggestion showing, or one asked for, is dropped — and Escape
        // then does what Escape does (28-suggest).
        if typing == Some(app::EDITOR) {
            self.call("(suggest-dismiss)");
        }
        if typing == Some(app::EDITOR) && crate::editorpane::vi_escape(app::EDITOR) {
            return true;
        }
        // The agent, working: Escape at its prompt interrupts the turn and
        // KEEPS the keyboard there — the next thing typed is likely what it
        // should do instead. Here rather than on the Scheme chain, which
        // this function returns before reaching (the modeler's lesson: its
        // handler there took two presses). Idle, Escape leaves, as below.
        if typing == Some(app::AGENT) && crate::agent::busy() {
            self.call("(agent-interrupt)");
            return true;
        }
        if typing.is_some() && typing != Some(app::EDITOR) {
            self.call("(on-escape)");
            app::release_typing();
            self.call("(on-typing-released)");
            self.call("(focus-scene-editor)");
            return true;
        }
        false
    }

    /// Deliver the answers async sends are owed — what the window does when
    /// a connection's reader wakes it.
    pub fn poll(&mut self) {
        self.call("(remote-poll)");
    }

    /// Poll until every async send has its answer, for at most `secs` —
    /// what a test does instead of a window's loop.
    pub fn settle(&mut self, secs: f64) -> bool {
        let t0 = std::time::Instant::now();
        loop {
            self.poll();
            // Swank's (30-swank): a send or line not yet answered, or one
            // whose break was left and whose late answer is on its way.
            if self.eval_to_string("(and (zero? (hash-table-size *remote-callbacks*)) (zero? (swank-owed)))").as_deref() == Ok("#t") {
                return true;
            }
            if t0.elapsed().as_secs_f64() > secs {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Take orders from a film script (`crate::film`): input to inject,
    /// frames to save, captions.
    pub fn film(&mut self) -> Result<(), String> {
        super::film::install(&mut self.interp).map_err(|e| e.to_string())
    }

    /// The value of `src`, written — for tests.
    pub fn eval_to_string(&mut self, src: &str) -> Result<String, String> {
        let v = self.interp.eval(src).map_err(|e| e.to_string())?;
        self.interp.write(&v).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // That host/prelude.scm's copies of ray's helpers are still ray's text
    // is checked in ray (the modeler's tests), which has both files.

    /// The centres of the strip's REPL and terminal icons, after a draw.
    fn icons() -> ((f64, f64), (f64, f64), (f64, f64)) {
        let mut fb = crate::framebuffer::Framebuffer::new(800, 600);
        app::draw(&mut fb);
        // Where they were drawn — the agent's and the suggestions button
        // are to their right.
        let centre = |which: app::Icon| {
            let (_, r) = app::icon_rects().into_iter().find(|(i, _)| *i == which).unwrap();
            (r.x as f64 + r.w as f64 / 2.0, r.y as f64 + r.h as f64 / 2.0)
        };
        (centre(app::Icon::Files), centre(app::Icon::Repl), centre(app::Icon::Terminal))
    }

    /// The window's opening size (Kevin, 2026-11-14): 1920×1080 on the Mac's
    /// 2560×1440, kept inside a smaller screen, a default with none; and
    /// maximized only on Linux.
    #[test]
    fn the_window_opens_at_blenders_size_inside_the_screen() {
        assert_eq!(app::start_window_size(Some((2560.0, 1440.0))), (1920.0, 1080.0));
        assert_eq!(app::start_window_size(Some((1440.0, 900.0))), (1354.0, 810.0));
        assert_eq!(app::start_window_size(None), (1600.0, 900.0));
        assert_eq!(app::START_MAXIMIZED, cfg!(target_os = "linux"));
    }

    /// The program without its window: boot the shell over the three panes,
    /// type a form, send it, save the buffer, and draw.
    /// The structural keys reach their commands through the keymap, on the
    /// editor, in vi's NORMAL mode as in Emacs typing.
    #[test]
    fn structural_keys_run_their_commands() {
        app::resize(800, 600, 1.0);
        let mut s = Session::boot(None, &[]).expect("boots");
        s.call("(focus-scene-editor)");
        for vi in [false, true] {
            crate::editorpane::set_vi(vi);
            s.call("(%editor-set-text 1 \"(a b) c\")");
            s.call("(%editor-act 1 \"buffer-start\")");
            s.key("C-M-d");
            s.key("C-S-0");
            assert_eq!(crate::editorpane::text(1), "(a b c)", "C-M-d then C-) (vi {vi})");
            s.key("M-;");
            assert_eq!(crate::editorpane::text(1), ";; (a b c)", "M-; (vi {vi})");
        }
        crate::editorpane::set_vi(false);
    }

    /// Macroexpand at the point asks the buffer's backend and prints the
    /// expansion in the REPL; a top-level rename reaches another file of the
    /// checkout, opened as a buffer and left unsaved until C-x s.
    #[test]
    fn macroexpand_and_rename_across_files() {
        app::resize(800, 600, 1.0);
        crate::editorpane::set_vi(false);
        let dir = std::env::temp_dir().join(format!("edit-refactor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.scm"), dir.join("b.scm"));
        std::fs::write(&a, "(define (slab w) (* w 2))\n(slab 1)\n").unwrap();
        std::fs::write(&b, "(display (slab 3))\n(let ((slab 0)) slab)\n").unwrap();
        let (a, b) = (a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned());
        let mut s = Session::boot(None, std::slice::from_ref(&a)).expect("boots");
        s.call("(run-in-editor-image)");
        s.call(&format!("(%xref-index (list {}))", lit(&dir.to_string_lossy())));

        // Macroexpand: a macro this image knows, the point on its call.
        s.call("(define-syntax swap! (syntax-rules () ((_ x y) (let ((tmp x)) (set! x y) (set! y tmp)))))");
        s.call("(%editor-set-text 1 \"(swap! p q)\")");
        s.call("(%editor-act 1 \"buffer-start\")");
        s.call("(macroexpand-1-at-point)");
        let transcript: Vec<String> = crate::textpane::lines(app::TRANSCRIPT).into_iter().map(|(_, l)| l).collect();
        assert!(transcript.iter().any(|l| l.contains("(let ((tmp p)) (set! p q) (set! q tmp))")), "{transcript:?}");

        // Rename across files: a.scm's slab, the point on its definition.
        s.call(&format!("(%editor-set-text 1 {})", lit(&std::fs::read_to_string(&a).unwrap())));
        s.call("(%editor-act 1 \"buffer-start\")");
        for _ in 0..9 {
            s.call("(%editor-act 1 \"right\")");
        }
        s.call("(rename-top-level \"slab\" \"plate\")");
        s.text("y");
        s.key("return");
        assert_eq!(crate::editorpane::text(1), "(define (plate w) (* w 2))\n(plate 1)\n");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "(display (slab 3))\n(let ((slab 0)) slab)\n", "unsaved until asked");
        s.call("(save-some-buffers)");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "(display (plate 3))\n(let ((slab 0)) slab)\n", "the shadowing let kept its own");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The bundled themes load at boot and paint the host's colours: a
    /// named one, painted over :one-dark, and an unknown name changes nothing.
    #[test]
    fn load_theme_paints_the_colours() {
        let mut s = Session::boot(None, &[]).expect("boots");
        s.call("(load-theme :one-dark)");
        assert_eq!(app::color("editor-bg"), Some(crate::theme::Theme::default().editor_bg));
        s.call("(load-theme :dracula)");
        assert_eq!(app::color("editor-bg"), Some(0x0019_1a21));
        assert_eq!(app::color("code-keyword"), Some(0x00ff_79c6));
        s.call("(load-theme :no-such-theme)");
        assert_eq!(app::color("editor-bg"), Some(0x0019_1a21));
        s.call("(define-theme :tweak \"one slot\" '((:code-string . #x123456)))");
        s.call("(load-theme \"tweak\")");
        assert_eq!(app::color("code-string"), Some(0x0012_3456));
        assert_eq!(app::color("editor-bg"), Some(crate::theme::Theme::default().editor_bg), "painted over :one-dark");
        assert_eq!(app::color("viewport-bg"), None);
    }

    /// The editor's own settings are a page whose values a click changes
    /// (29-settings): the theme, the line numbers, vi keys. By verb here —
    /// the click is the same call — and never the theme, whose setting
    /// writes the user's ~/.config/edit/theme.scm.
    #[test]
    fn the_editors_settings_are_a_page_of_values_to_change() {
        let mut s = Session::boot(None, &[]).expect("boots");
        let page = |s: &mut Session| s.eval_to_string("(editor-settings-markdown)").unwrap();
        let first = page(&mut s);
        for said in ["](setting:theme)", "[absolute](setting:line-numbers)", "[on](setting:vi-keys)"] {
            assert!(first.contains(said), "{said} is not on the page:\n{first}");
        }
        assert_eq!(s.eval_to_string("(equal? ((%state-ref (setting \"theme\") :choices)) (theme-names))").unwrap(), "#t");
        s.call("(set-setting \"line-numbers\" :relative)");
        assert_eq!(s.eval_to_string("*line-numbers*").unwrap(), ":relative");
        s.call("(set-setting \"line-numbers\" \"off\")");
        assert_eq!(s.eval_to_string("*line-numbers*").unwrap(), "#f");
        s.call("(set-setting \"vi-keys\" \"off\")");
        assert!(!crate::editorpane::vi_on());
        let after = page(&mut s);
        assert!(after.contains("[off](setting:line-numbers)") && after.contains("[off](setting:vi-keys)"), "{after}");
        s.call("(begin (set-setting \"vi-keys\" #t) (set-setting \"line-numbers\" :absolute))");
        assert!(crate::editorpane::vi_on());
        // it opens as a page of its own
        s.call("(view-editor-settings)");
        assert_eq!(s.eval_to_string("(buffer-name (%editor-active-buffer 1))").unwrap(), "\"*editor-settings*\"");
    }

    /// view-themes (Kevin, 2026-12-12): a page with every theme, a picture
    /// of the window in each, and a link under it that changes to it and
    /// remembers it; the theme in force is put back after the pictures.
    #[test]
    fn the_themes_page_shows_each_theme_and_a_click_changes_to_one() {
        let dir = std::env::temp_dir().join(format!("edit-themes-page-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.scm").to_string_lossy().into_owned();
        std::fs::write(&file, "(define (sq x)\n  (* x x))\n").unwrap();
        app::resize(900, 1800, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&file)).expect("boot");
        let saved = dir.join("theme.scm").to_string_lossy().into_owned();
        s.call(&format!("(set! *theme-file* \"{saved}\") (load-theme :one-dark)"));
        let bg = s.eval_to_string("(get-color :editor-bg)").unwrap();
        s.call("(view-themes)");
        assert_eq!(s.eval_to_string("(buffer-name (%editor-active-buffer 1))").unwrap(), "\"*themes*\"");
        assert_eq!(s.eval_to_string("*theme*").unwrap(), ":one-dark", "put back after the pictures");
        assert_eq!(s.eval_to_string("(get-color :editor-bg)").unwrap(), bg);
        let page = s.eval_to_string("(themes-markdown)").unwrap();
        for name in ["doom-one", "dracula", "nano-dark", "nano-light", "one-dark"] {
            assert!(page.contains(&format!("## {name}")), "{name}: {page}");
        }
        assert!(page.contains("](theme:dracula)") && !page.contains("](theme:one-dark)"), "the one in use has no link: {page}");
        // Each picture is there, and they differ.
        let shots: Vec<String> = s
            .eval_to_string("(map cdr *theme-shots*)")
            .unwrap()
            .trim_matches(|c| c == '(' || c == ')')
            .split('"')
            .filter(|p| p.ends_with(".png"))
            .map(str::to_string)
            .collect();
        assert_eq!(shots.len(), 5, "{shots:?}");
        let bytes: Vec<Vec<u8>> = shots.iter().map(|p| std::fs::read(p).expect("a picture")).collect();
        assert_ne!(bytes[0], bytes[1], "doom-one and dracula look different");
        // Asked again from the page, the pictures are kept.
        s.call("(view-themes)");
        assert_eq!(s.eval_to_string("(length *theme-shots*)").unwrap(), "5");
        assert_eq!(s.eval_to_string("(map cdr *theme-shots*)").unwrap().matches(".png").count(), 5);
        assert!(s.eval_to_string("(map cdr *theme-shots*)").unwrap().contains(&shots[0]), "the same pictures");
        if let Ok(out) = std::env::var("EDIT_THEMES_SHOT") {
            let mut fb = crate::framebuffer::Framebuffer::new(900, 1800);
            app::draw(&mut fb);
            fb.save_png(&out).expect("saved");
        }

        // A click on the first "use this theme" changes to doom-one, and
        // remembers it.
        let r = app::rect(app::EDITOR).unwrap();
        // From below the tab bar: a press on a tab would show another buffer.
        let mut y = r.y as f64 + crate::editorpane::tab_bar_height(crate::host::ui_scale()) as f64 + 4.0;
        while y < (r.y + r.h) as f64 && s.eval_to_string("*theme*").unwrap() == ":one-dark" {
            s.click(r.x as f64 + 40.0, y, false, false);
            y += 4.0;
        }
        assert_eq!(s.eval_to_string("*theme*").unwrap(), ":doom-one");
        assert!(std::fs::read_to_string(&saved).unwrap().contains("(load-theme :doom-one)"));
        let page = s.eval_to_string("(themes-markdown)").unwrap();
        assert!(page.contains("## doom-one — in use") && page.contains("](theme:one-dark)"), "{page}");
        s.call("(apply-theme :one-dark)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The ghost from Scheme (docs/suggest-plan.md, G1): set, read back,
    /// not in the buffer's text, and gone at the next act.
    #[test]
    fn a_ghost_is_set_and_read_from_scheme() {
        crate::editorpane::set_vi(false);
        let mut s = Session::boot(None, &[]).expect("boots");
        s.call("(%editor-set-text 1 \"(define (f x)\")");
        s.call("(%editor-act 1 \"buffer-end\")");
        assert_eq!(s.eval_to_string("(%editor-ghost 1)").unwrap(), "#f");
        s.call("(%editor-set-ghost 1 \"\\n  (* x x))\")");
        assert_eq!(s.eval_to_string("(%editor-ghost 1)").unwrap(), "\"\\n  (* x x))\"");
        assert_eq!(s.eval_to_string("(%editor-text 1)").unwrap(), "\"(define (f x)\"");
        s.call("(%editor-act 1 \"left\")");
        assert_eq!(s.eval_to_string("(%editor-ghost 1)").unwrap(), "#f");
        s.call("(%editor-set-ghost 1 \"a\")");
        s.call("(%editor-set-ghost 1)");
        assert_eq!(s.eval_to_string("(%editor-ghost 1)").unwrap(), "#f", "no text takes it away");
    }

    /// At the REPL's line, as in a buffer (Kevin, 2026-12-12: "is completion
    /// and suggestor available in the repl?"): the argument hint of the form
    /// being typed shows in the echo area; a suggestion is asked for at the
    /// line's end, with the earlier lines, and shown dimmed after it; typing
    /// what it says keeps the rest; TAB takes it and asks nothing more; C-g
    /// drops it and keeps the line; off, nothing is asked.
    #[test]
    fn the_repl_line_has_the_hint_and_suggestions() {
        let dir = std::env::temp_dir().join(format!("edit-repl-suggest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.to_string_lossy().replace('\\', "/");
        let file = format!("{dir}/a.scm");
        std::fs::write(&file, "(define (f x) x)\n").unwrap();
        crate::editorpane::set_vi(false);
        app::resize(900, 600, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&file)).expect("boot");
        s.call(&format!(
            r#"(set! *suggest-file* "{dir}/suggest.scm")
               (set! *suggest-log-file* #f)
               (set! *suggest-read* #f)
               (set! *suggest-states* (make-hash-table equal?))
               (define asked '())
               (define answer " 2)")
               (set! *suggest-source*
                 (lambda (op . args)
                   (case op
                     ((:ask) (set! asked (cons (car args) asked))
                             (suggest-answer (cdr (assq :key (car args))) answer))
                     (else #f))))
               (define (sq x) "(sq x)  ->  X times X" (* x x))"#
        ));
        let n = |s: &mut Session, what: &str| s.eval_to_string(what).unwrap();
        let ghost = |s: &mut Session| s.eval_to_string("(%pane-ghost 2)").unwrap();
        let line = |_: &mut Session| crate::textpane::input(2).0;
        let echo = || crate::textpane::lines(crate::app::MINIBUFFER).last().map(|(_, l)| l.clone()).unwrap_or_default();
        let typed = |s: &mut Session, text: &str| {
            for c in text.chars() {
                s.text(&c.to_string());
            }
        };
        s.call("(repl)");
        assert_eq!(n(&mut s, "(*at-repl?*)"), "#t");

        // The hint: the form's head, as the REPL's image has it.
        typed(&mut s, "(sq ");
        assert_eq!(echo(), "(sq x)  ->  X times X");
        assert_eq!(n(&mut s, "(length asked)"), "0", "nothing is asked while the mode is off");
        assert_eq!(ghost(&mut s), "#f");
        s.key("C-g");
        assert_eq!(line(&mut s), "", "C-g with no suggestion clears the line, as before");

        // On, an earlier line, then a line ending: asked, with the earlier
        // line before it, for one line, and shown after the line.
        s.call("(suggest-mode #t)");
        s.call("(set! *repl-history* (list \"(define y 1)\"))");
        typed(&mut s, "(+ 1");
        let asked = n(&mut s, "(length asked)").parse::<u32>().unwrap();
        assert!(asked >= 1);
        assert_eq!(n(&mut s, "(cdr (assq :before (car asked)))"), "\"(define y 1)\\n(+ 1\"");
        assert_eq!(n(&mut s, "(cdr (assq :repl (car asked)))"), "#t");
        assert!(n(&mut s, "(suggest-prompt (car asked))").contains("file: the REPL (scheme)"));
        assert_eq!(ghost(&mut s), "\" 2)\"");
        // Typing what it says keeps the rest, and asks nothing.
        typed(&mut s, " ");
        assert_eq!(ghost(&mut s), "\"2)\"");
        assert_eq!(n(&mut s, "(length asked)").parse::<u32>().unwrap(), asked);
        // TAB takes it, and asks nothing more.
        s.key("tab");
        assert_eq!(line(&mut s), "(+ 1 2)");
        assert_eq!(ghost(&mut s), "#f");
        assert_eq!(n(&mut s, "(length asked)").parse::<u32>().unwrap(), asked);
        // Something else typed asks again; C-g drops what shows, line kept.
        s.key("backspace");
        assert_eq!(ghost(&mut s), "\" 2)\"", "asked again, and an answer of several lines would show as one");
        s.key("C-g");
        assert_eq!(ghost(&mut s), "#f");
        assert_eq!(line(&mut s), "(+ 1 2", "C-g dropped only the suggestion");
        // An answer over lines shows on one.
        s.call("(set! answer \"\\n   2\\n   3)\")");
        typed(&mut s, " ");
        assert_eq!(ghost(&mut s), "\" 2 3)\"");
        // Return runs the line; the next prompt starts with no suggestion.
        s.key("C-g");
        s.call("(set! answer \")\")");
        typed(&mut s, ")");
        s.key("return");
        assert_eq!(ghost(&mut s), "#f");
        assert_eq!(line(&mut s), "");
        // History: up is the line entered last; walked back and cleared with
        // C-g, up starts from the last again (it kept its place, and showed
        // the line before the one walked to).
        s.call("(suggest-mode #f)");
        s.call("(set! *repl-history* (list \"(c)\" \"(b)\" \"(a)\"))");
        s.key("up");
        assert_eq!(line(&mut s), "(c)");
        s.key("up");
        s.key("up");
        assert_eq!(line(&mut s), "(a)");
        s.key("C-g");
        assert_eq!(line(&mut s), "");
        s.key("up");
        assert_eq!(line(&mut s), "(c)", "after C-g, up starts from the line entered last");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Suggestions as you type, round a source that answers at once
    /// (docs/suggest-plan.md, G2): the switch and where it is kept, when a
    /// suggestion is asked for and when it is not, typing through one, and
    /// TAB, C-g and Escape.
    #[test]
    fn suggestions_are_asked_for_shown_typed_through_and_taken() {
        let dir = std::env::temp_dir().join(format!("edit-suggest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.to_string_lossy().replace('\\', "/");
        let file = format!("{dir}/a.scm");
        std::fs::write(&file, "(define (f x)\n(g x))\n").unwrap();
std::fs::write(format!("{dir}/m.rs"), "fn main() {\n}\n").unwrap();
        std::fs::write(format!("{dir}/l.lisp"), "(defun f (x)\n  (g x))\n").unwrap();
        crate::editorpane::set_vi(false);
        app::resize(900, 600, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&file)).expect("boot");
        s.call(&format!(
            r#"(set! *suggest-file* "{dir}/suggest.scm")
               (set! *suggest-log-file* #f)
               (set! *suggest-read* #f)
               (set! *suggest-states* (make-hash-table equal?))
               (define asked '()) (define cancels 0) (define stops 0)
               (define answer "abcdef")
               (define held #f)       ; a key kept unanswered, when the source is told to wait
               (define wait #f)
               (set! *suggest-source*
                 (lambda (op . args)
                   (case op
                     ((:ask) (set! asked (cons (car args) asked))
                             (let ((key (cdr (assq :key (car args)))))
                               (if wait (set! held key) (suggest-answer key answer))))
                     ((:cancel) (set! cancels (+ cancels 1)))
                     ((:stop) (set! stops (+ stops 1)))
                     (else #f))))"#
        ));
        let n = |s: &mut Session, what: &str| s.eval_to_string(what).unwrap();
        let ghost = |s: &mut Session| s.eval_to_string("(%editor-ghost 1)").unwrap();
        let text = |_: &mut Session| crate::editorpane::text(app::EDITOR);
        let end_of_first_line = |s: &mut Session| s.call("(begin (%editor-goto-line 1 0) (%editor-act 1 \"end\"))");

        // Off, as it starts: typing asks nothing, and TAB is what it was —
        // at a line's start it indents.
        assert_eq!(n(&mut s, "(suggest-on?)"), "#f");
        assert!(!app::suggest_on());
        end_of_first_line(&mut s);
        s.text(" ");
        assert_eq!(n(&mut s, "(length asked)"), "0", "nothing is asked while the mode is off");
        s.call("(%editor-goto-line 1 1)");
        s.key("tab");
        assert_eq!(text(&mut s), "(define (f x) \n  (g x))\n", "TAB with no ghost still indents");

        // On: M-i. The strip's mark lights and the project is filed.
        s.key("M-i");
        assert_eq!(n(&mut s, "(suggest-on?)"), "#t");
        assert!(app::suggest_on(), "the mark on the strip");
        let filed = std::fs::read_to_string(format!("{dir}/suggest.scm")).unwrap();
        assert!(filed.contains("edit-suggest-"), "{filed}");

        // An insert at a line's end asks, with the text either side of the
        // cursor, and the answer shows as a ghost.
        end_of_first_line(&mut s);
        s.text("(");
        assert_eq!(n(&mut s, "(length asked)"), "1");
        assert_eq!(n(&mut s, "(cdr (assq :language (car asked)))"), "\"scheme\"");
        assert!(n(&mut s, "(cdr (assq :file (car asked)))").ends_with("/a.scm\""));
        let before = n(&mut s, "(cdr (assq :before (car asked)))");
        assert!(before.ends_with("(define (f x) (\""), "{before}");
        assert!(n(&mut s, "(cdr (assq :after (car asked)))").contains("(g x))"));
        assert_eq!(ghost(&mut s), "\"abcdef\"");
        let shown = text(&mut s);

        // Typing what it says keeps the rest, and asks nothing.
        for c in ["a", "b", "c"] {
            s.text(c);
        }
        assert_eq!(ghost(&mut s), "\"def\"", "three characters typed through");
        assert_eq!(n(&mut s, "(length asked)"), "1", "typing through asks nothing");
        // TAB takes it: in the buffer, as one undo step, and nothing asked.
        s.key("tab");
        assert_eq!(ghost(&mut s), "#f");
        assert!(text(&mut s).starts_with("(define (f x) (abcdef"), "{}", text(&mut s));
        assert_eq!(n(&mut s, "(length asked)"), "1");
        s.call("(%editor-undo 1)");
        assert!(text(&mut s).starts_with("(define (f x) (abc\n") || text(&mut s).starts_with("(define (f x) (abc)\n"), "one undo takes the ghost and no more: {}", text(&mut s));
        assert_ne!(text(&mut s), shown);

        // Anything else typed replaces it: a new request, the old ghost gone.
        s.text("z");
        assert_eq!(n(&mut s, "(length asked)"), "2");
        assert_eq!(ghost(&mut s), "\"abcdef\"", "the new answer");
        // C-g drops it and asks nothing.
        s.key("C-g");
        assert_eq!(ghost(&mut s), "#f");
        assert_eq!(n(&mut s, "(length asked)"), "2");

        // Not asked: in the middle of a line.
        s.call("(begin (%editor-goto-line 1 0) (%editor-act 1 \"home\"))");
        s.text("q");
        assert_eq!(n(&mut s, "(length asked)"), "2", "text follows the cursor");
        // Not asked: a completion popup is up. (The source answers nothing
        // while TAB opens it, or TAB would take the answer.)
        s.call("(set! answer \"\")");
        end_of_first_line(&mut s);
        s.call("(%editor-act 1 \"enter\")");
        for c in ["(", "s", "t", "r"] {
            s.text(c);
        }
        let so_far = n(&mut s, "(length asked)");
        s.key("tab");
        assert_eq!(n(&mut s, "(if *editor-comp* 1 0)"), "1", "TAB with no ghost still completes");
        s.call("(set! answer \"zz\")");
        s.text("i");
        assert_eq!(n(&mut s, "(if *editor-comp* 1 0)"), "1");
        assert_eq!(n(&mut s, "(length asked)"), so_far, "nothing is asked under the popup");
        assert_eq!(ghost(&mut s), "#f");
        s.key("C-g");
        // Not asked: vi's normal mode, where a typed character is a command
        // — the `a` that enters insert mode among them.
        crate::editorpane::set_vi(true);
        s.escape();
        let so_far = n(&mut s, "(length asked)");
        s.text("x");
        s.text("A");
        assert_eq!(n(&mut s, "(length asked)"), so_far, "a vi command is not an insert");
        s.text("y"); // …and in insert mode it is one
        assert_eq!(n(&mut s, "(length asked)").parse::<u32>().unwrap(), so_far.parse::<u32>().unwrap() + 1);
        assert_eq!(ghost(&mut s), "\"zz\"");
        // Escape drops the ghost and still leaves insert mode, on one press.
        s.escape();
        assert_eq!(ghost(&mut s), "#f");
        assert_eq!(n(&mut s, "(%text (%editor-vi-mode 1))"), "\"NORMAL\"");
        crate::editorpane::set_vi(false);
        // Not asked: a buffer in a language the mode does not apply in.
        s.call("(guile-mode)");
        let so_far = n(&mut s, "(length asked)");
        end_of_first_line(&mut s);
        s.text("x");
        assert_eq!(n(&mut s, "(length asked)"), so_far, "a Guile buffer");
        s.call("(scheme-mode)");
        assert_eq!(n(&mut s, "(suggest-language)"), "\"scheme\"");
        // (A Rust file that only MENTIONS a Guile form is not Guile.)
        assert_eq!(n(&mut s, "(list (and (guile-text? \"a.scm\" \"(use-modules (m))\") #t) (guile-text? \"a.rs\" \"// (use-modules (m))\"))"), "(#t #f)");
        // …and asked in Rust, which it does (G6), with Rust's own prompt
        // for how far to go: what is shown is shaped as Rust is — here,
        // without the brace the buffer has a line below.
        s.call(&format!("(open-path \"{dir}/m.rs\")"));
        s.call("(set! answer \"\\n  let x = 1;\\nprintln!(\\\"{x}\\\");\\n}\")");
        s.call("(begin (%editor-goto-line 1 0) (%editor-act 1 \"end\"))");
        s.text(" ");
        assert_eq!(n(&mut s, "(length asked)").parse::<u32>().unwrap(), so_far.parse::<u32>().unwrap() + 1, "a Rust buffer");
        assert_eq!(n(&mut s, "(cdr (assq :language (car asked)))"), "\"rust\"");
        assert!(n(&mut s, "(suggest-prompt (car asked))").contains("m.rs (rust)\\nThis is Rust."), "{}", n(&mut s, "(suggest-prompt (car asked))"));
        assert!(n(&mut s, "(suggest-system \"rust\")").contains("Complete the statement the cursor is in"));
        assert_eq!(n(&mut s, "(equal? (suggest-system \"lisp\") *suggest-system*)"), "#t", "the Lisps' prompt is as it was");
        assert_eq!(ghost(&mut s), "\"\\n    let x = 1;\\n    println!(\\\"{x}\\\");\"");
        s.key("C-g");
        s.call("(set! answer \"zz\")");
        let so_far = n(&mut s, "(length asked)");
        // …and asked in Common Lisp, which it does (G6): the request says
        // which language, and the prompt what to hold to in it.
        s.call(&format!("(open-path \"{dir}/l.lisp\")"));
        s.call("(begin (%editor-goto-line 1 0) (%editor-act 1 \"end\"))");
        s.text(" ");
        assert_eq!(n(&mut s, "(length asked)").parse::<u32>().unwrap(), so_far.parse::<u32>().unwrap() + 1, "a Lisp buffer");
        assert_eq!(n(&mut s, "(cdr (assq :language (car asked)))"), "\"lisp\"");
        assert!(n(&mut s, "(suggest-prompt (car asked))").contains("l.lisp (lisp)\\nThis is Common Lisp, for SBCL."), "{}", n(&mut s, "(suggest-prompt (car asked))"));
        assert_eq!(ghost(&mut s), "\"zz\"");
        s.key("C-g");
        s.call(&format!("(open-path \"{file}\")"));

        // Enter is typing too: the new line is asked for, and what was
        // asked on the line above is told it is out of date.
        end_of_first_line(&mut s);
        let (so_far, cancelled) = (n(&mut s, "(length asked)").parse::<u32>().unwrap(), n(&mut s, "cancels").parse::<u32>().unwrap());
        s.call("(set! wait #t)");
        s.text(" ");
        s.key("return");
        s.call("(set! wait #f)");
        assert_eq!(n(&mut s, "(length asked)").parse::<u32>().unwrap(), so_far + 2, "the space, then the new line");
        assert!(n(&mut s, "cancels").parse::<u32>().unwrap() > cancelled);
        assert!(n(&mut s, "(cdr (assq :before (car asked)))").contains("x \\n  "), "asked on the new line, indented: {}", n(&mut s, "(cdr (assq :before (car asked)))"));
        assert_eq!(n(&mut s, "(suggest-answer held \"late\")"), "#t", "and its answer shows there");
        s.key("C-g");
        s.call("(%editor-undo 1)");

        // All of one taken before the closers pairing put there: the
        // cursor ends past them, so Return does not break the form — and
        // it stays where the suggestion ends when told to.
        s.call("(%editor-set-text 1 \"(define (add-one n)\\n  )\")");
        s.call("(begin (set! answer \"(+ n 1)\") (%editor-goto-line 1 1) (%editor-act 1 \"end\") (%editor-act 1 \"left\"))");
        s.text(" ");
        assert_eq!(ghost(&mut s), "\"(+ n 1)\"");
        s.key("tab");
        s.key("return");
        assert_eq!(text(&mut s), "(define (add-one n)\n   (+ n 1))\n");
        s.call("(%editor-set-text 1 \"(list [a ] )\")");
        s.call("(begin (set! answer \"b\") (set! *suggest-pass-closers* #f) (%editor-goto-line 1 0) (%editor-act 1 \"end\"))");
        for _ in 0..3 {
            s.call("(%editor-act 1 \"left\")");
        }
        s.text(" ");
        s.key("tab");
        s.text("!");
        assert_eq!(text(&mut s), "(list [a  b!] )", "left where it ends");
        s.call("(begin (set! *suggest-pass-closers* #t) (%editor-undo 1) (%editor-undo 1))");
        s.text(" ");
        s.key("tab");
        s.text("!");
        assert!(text(&mut s).ends_with("] )!"), "past the closers and the blank among them: {}", text(&mut s));
        s.call("(begin (set! answer \"zz\") (%editor-set-text 1 \"(define (f x)\\n  (g x))\\n\"))");

        // Asked in *scratch*, which has no file — its project is where the
        // editor runs, and the mode is that project's — and in no other
        // buffer without one.
        s.call("(fresh-scratch)");
        assert_eq!(n(&mut s, "(buffer-name (%editor-active-buffer 1))"), "\"*scratch*\"");
        s.call("(suggest-mode #t)");
        let so_far = n(&mut s, "(length asked)").parse::<u32>().unwrap();
        s.text("(");
        assert_eq!(n(&mut s, "(length asked)").parse::<u32>().unwrap(), so_far + 1, "*scratch*");
        assert_eq!(n(&mut s, "(cdr (assq :file (car asked)))"), "\"*scratch*\"");
        assert_eq!(ghost(&mut s), "\"zz\"");
        s.key("C-g");
        assert_eq!(n(&mut s, "(list (suggest-scratch? (%editor-active-buffer 1)) (string-prefix? \"*scratch*\" \"*Messages*\"))"), "(#t #f)");
        s.call(&format!("(open-path \"{file}\")"));

        // An answer that comes late is shown only where it was asked: a
        // movement since, and it is dropped.
        s.call("(set! wait #t)");
        end_of_first_line(&mut s);
        s.text(" ");
        assert_eq!(ghost(&mut s), "#f", "asked, not yet answered");
        assert_eq!(n(&mut s, "(suggest-answer held \"late\")"), "#t", "the cursor has not moved");
        assert_eq!(ghost(&mut s), "\"late\"");
        s.text(" ");
        s.call("(%editor-act 1 \"left\")");
        s.call("(%editor-act 1 \"right\")");
        assert_eq!(n(&mut s, "(suggest-answer held \"late\")"), "#f", "there and back is still a movement");
        assert_eq!(ghost(&mut s), "#f");
        // Escape with one asked for: the source is told, and the answer dropped.
        s.text(" ");
        let cancelled = n(&mut s, "cancels").parse::<u32>().unwrap();
        s.escape();
        assert_eq!(n(&mut s, "cancels").parse::<u32>().unwrap(), cancelled + 1);
        assert_eq!(n(&mut s, "(suggest-answer held \"late\")"), "#f");
        s.call("(set! wait #f)");

        // Off with a ghost showing: it goes at once, and the source stops.
        s.text(" ");
        assert_eq!(ghost(&mut s), "\"zz\"");
        s.call("(suggest-mode)");
        assert_eq!(ghost(&mut s), "#f");
        assert_eq!(n(&mut s, "stops"), "1");
        assert!(!app::suggest_on());
        let so_far = n(&mut s, "(length asked)");
        s.text(" ");
        assert_eq!(n(&mut s, "(length asked)"), so_far);
        assert!(!std::fs::read_to_string(format!("{dir}/suggest.scm")).unwrap().contains("edit-suggest-"), "off is filed too");

        // The choice survives a restart: on, then everything forgotten but
        // the file.
        s.call("(suggest-mode #t)");
        s.call("(begin (set! *suggest-read* #f) (set! *suggest-states* (make-hash-table equal?)) (set! *suggest-marked* 'unset))");
        app::set_suggest(false);
        assert_eq!(n(&mut s, "(suggest-on?)"), "#t", "read back from the file");
        assert!(app::suggest_on());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// G5: a word or a line of a suggestion is taken and the rest stays;
    /// and a suggestion that calls a name nothing defines is said to, or
    /// not shown, as the buffer's own warnings would judge it once taken.
    #[test]
    fn part_of_a_suggestion_is_taken_and_a_name_nothing_defines_is_said() {
        let dir = std::env::temp_dir().join(format!("edit-suggest-g5-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.to_string_lossy().replace('\\', "/");
        let file = format!("{dir}/a.scm");
        std::fs::write(&file, "(define (f x)\n  (g x))\n(define (g y) y)\n").unwrap();
        crate::editorpane::set_vi(false);
        app::resize(900, 600, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&file)).expect("boot");
        s.call(&format!(
            r#"(set! *suggest-file* "{dir}/suggest.scm")
               (set! *suggest-log-file* "{dir}/log.txt")
               (set! *suggest-read* #f)
               (set! *suggest-states* (make-hash-table equal?))
               (define answer "")
               (set! *suggest-source*
                 (lambda (op . args)
                   (case op
                     ((:ask) (suggest-answer (cdr (assq :key (car args))) answer))
                     (else #f))))
               (suggest-mode #t)"#
        ));
        let ghost = |s: &mut Session| s.eval_to_string("(%editor-ghost 1)").unwrap();
        let text = |_: &mut Session| crate::editorpane::text(app::EDITOR);
        let ask_with = |s: &mut Session, answer: &str| {
            s.call(&format!("(set! answer {})", lit(answer)));
            s.call("(begin (%editor-goto-line 1 1) (%editor-act 1 \"end\"))");
            s.text(" ");
        };

        // A word at a time: its blanks with it, an opening bracket with the
        // word it opens, closing brackets together.
        s.call("(%editor-set-text 1 \"(define (f x)\\n  (g x)\")");
        ask_with(&mut s, "(list 'a x)\n  (car x))");
        assert_eq!(ghost(&mut s), lit("(list 'a x)\n  (car x))"));
        s.key("M-right");
        assert_eq!(ghost(&mut s), lit(" 'a x)\n  (car x))"), "the word, and its bracket");
        assert!(text(&mut s).ends_with("(g x) (list"), "{}", text(&mut s));
        s.key("M-right");
        assert_eq!(ghost(&mut s), lit(" x)\n  (car x))"), "a quote goes with its datum");
        s.key("M-right");
        s.key("M-right");
        assert_eq!(ghost(&mut s), lit("\n  (car x))"), "a closing bracket is a word of its own");
        // The rest of it by the line, and then nothing is left.
        s.key("M-down");
        assert_eq!(ghost(&mut s), "#f");
        assert!(text(&mut s).ends_with("(g x) (list 'a x)\n  (car x))"), "{}", text(&mut s));
        // Each was one undo step.
        s.call("(%editor-undo 1)");
        assert!(text(&mut s).ends_with("(g x) (list 'a x)"), "{}", text(&mut s));
        s.call("(%editor-undo 1)");
        assert!(text(&mut s).ends_with("(g x) (list 'a x"), "{}", text(&mut s));
        // A line at a time from the start; the newline it starts with is its own.
        s.call("(%editor-set-text 1 \"(define (f x)\\n  (g x)\")");
        ask_with(&mut s, "\n  (car x)\n  (cdr x))");
        s.key("M-down");
        assert_eq!(ghost(&mut s), lit("\n  (cdr x))"));
        assert!(text(&mut s).ends_with("(g x) \n  (car x)"), "{}", text(&mut s));
        // Typing on still types through what is left, and TAB takes it.
        s.key("tab");
        assert!(text(&mut s).ends_with("(car x)\n  (cdr x))"), "{}", text(&mut s));
        // With none showing the keys are nothing.
        let before = text(&mut s);
        s.key("M-right");
        s.key("M-down");
        assert_eq!(text(&mut s), before);
        let log = std::fs::read_to_string(format!("{dir}/log.txt")).unwrap();
        assert_eq!(log.matches(" taken word").count(), 4, "{log}");
        assert_eq!(log.matches(" taken line").count(), 1, "{log}");

        // A name nothing defines, in a buffer judged against this image:
        // said, and still shown.
        s.call("(run-in-editor-image)");
        s.call("(warnings-attach! (%editor-active-buffer 1) #t)");
        s.call("(%editor-set-text 1 \"(define (f x)\\n  (g x)\\n(define (g y) y)\")");
        ask_with(&mut s, "(no-such-procedure (car x) (another-one x))");
        assert_eq!(ghost(&mut s), lit("(no-such-procedure (car x) (another-one x))"));
        let said: Vec<String> = crate::textpane::lines(app::MINIBUFFER).into_iter().map(|(_, l)| l).collect();
        assert!(said.iter().any(|l| l.contains("nothing here defines no-such-procedure, another-one")), "{said:?}");
        // What the file defines further down, and what the image binds, are defined.
        s.call("(%editor-set-text 1 \"(define (f x)\\n  (g x)\\n(define (g y) y)\")");
        ask_with(&mut s, "(g (car x))");
        assert_eq!(s.eval_to_string("(suggest-undefined \"(g (car x))\" \"(define (f x)\\n  (g x) \" \"\\n(define (g y) y)\")").unwrap(), "()");
        // A buffer judged against no image: nothing is known, which is not
        // an empty list.
        assert_eq!(s.eval_to_string("(%warn-undefined \"/no/such/buffer.scm\" \"(f \" \"(nope)\" \")\")").unwrap(), "#f");
        // :drop — it is not shown at all.
        s.call("(set! *suggest-undefined* :drop)");
        s.call("(%editor-set-text 1 \"(define (f x)\\n  (g x)\\n(define (g y) y)\")");
        ask_with(&mut s, "(no-such-procedure x)");
        assert_eq!(ghost(&mut s), "#f");
        ask_with(&mut s, "(g x)");
        assert_eq!(ghost(&mut s), lit("(g x)"), "one that calls only what exists still shows");
        let log = std::fs::read_to_string(format!("{dir}/log.txt")).unwrap();
        assert!(log.contains("lines 2 undefined") && log.contains("undefined-dropped 1") && log.contains("lines 0 undefined"), "{log}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The suggester's help page says every key by the key it is bound to
    /// and every setting as it is set, and is part of vi's :help.
    #[test]
    fn the_suggestions_help_page_says_the_keys_and_settings_as_they_are() {
        let mut s = Session::boot(None, &[]).expect("boots");
        let page = s.eval_to_string("(suggest-help-markdown)").unwrap();
        for said in ["`M-i`", "`M-right`", "`M-down`", "`TAB`", "C-g", "suggest-status", "*suggest-delay*", "(now `300`)", "(now `:note`)", "scheme, lisp and rust", "0.3 s after the last key", "claude-sonnet-4-6"] {
            assert!(page.contains(said), "{said} is not on the page:\n{page}");
        }
        // A setting changed, a key moved: the page follows.
        s.call("(begin (set! *suggest-delay* 800) (set! *suggest-undefined* :drop) (bind-key \"M-j\" 'suggest-take-word))");
        let page = s.eval_to_string("(suggest-help-markdown)").unwrap();
        assert!(page.contains("(now `800`)") && page.contains("0.8 s after") && page.contains("**not shown**"), "{page}");
        // It opens as a page of its own, and is in :help.
        s.key("C-h");
        s.key("s");
        assert_eq!(s.eval_to_string("(buffer-name (%editor-active-buffer 1))").unwrap(), "\"*suggestions*\"");
        s.call("(ex-help)");
        assert!(crate::editorpane::text(app::EDITOR).contains("Suggestions as you type") || s.eval_to_string("(if (member suggest-help-markdown *help-pages*) 1 0)").unwrap() == "1");
    }

    /// An answer is shaped before it shows (`suggest::shape`, whose tests
    /// have the rules): here, that the shell asks for it — on the answer
    /// Kevin's first suggestion came as, between backticks and closing
    /// brackets the buffer had — and that scm's reader has the last word.
    #[test]
    fn an_answer_is_shaped_and_read_before_it_shows() {
        let mut s = Session::boot(None, &[]).expect("boots");
        s.call("(set! *suggest-log-file* #f)");
        let trim = |s: &mut Session, text: &str, before: &str, after: &str| {
            s.eval_to_string(&format!("(suggest-trim {} {} {})", lit(text), lit(before), lit(after))).unwrap()
        };
        let fib = "(define (fib n)\n  (let";
        assert_eq!(
            trim(&mut s, "` loop ((i 0) (a 0))\n      (if (= i n) a (loop (+ i 1) b))))`", fib, "))\n"),
            lit(" loop ((i 0) (a 0))\n    (if (= i n) a (loop (+ i 1) b))")
        );
        // Brackets that balance and text the reader refuses: not shown.
        assert_eq!(trim(&mut s, "(g #<nope> x))", "(define (f x)\n  ", ""), "\"\"");
        assert_eq!(trim(&mut s, "(g x))", "(define (f x)\n  ", ""), lit("(g x))"));
        // A form the buffer leaves open is not the answer's fault.
        assert_eq!(trim(&mut s, "\n  (g x)", "(define (f x)", ""), lit("\n  (g x)"));
    }

    /// The `claude` source, against a stand-in (docs/suggest-plan.md, G3):
    /// keys typed close together are one request, sent once they stop; its
    /// answer shows as the ghost; one for a place the cursor has left does
    /// not; and a model the login does not offer puts the mode off, saying
    /// why.
    #[test]
    fn a_pause_in_typing_asks_claude_once_and_shows_its_answer() {
        let bin = crate::suggest::fake_suggester("shell", "from claude");
        let fake = bin.parent().unwrap().to_path_buf();
        let dir = std::env::temp_dir().join(format!("edit-suggest-claude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.to_string_lossy().replace('\\', "/");
        let file = format!("{dir}/a.scm");
        std::fs::write(&file, "(define (f x)\n  (g x))\n").unwrap();
        crate::editorpane::set_vi(false);
        app::resize(900, 600, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&file)).expect("boot");
        s.call(&format!(
            r#"(set! *suggest-file* "{dir}/suggest.scm")
               (set! *suggest-read* #f)
               (set! *suggest-states* (make-hash-table equal?))
               (set! *suggest-bin* "{}")
               (set! *suggest-log-file* "{dir}/log.txt")
               (set! *suggest-delay* 150)
               (suggest-mode #t)"#,
            bin.display()
        ));
        let sent = || std::fs::read_to_string(fake.join("stdin")).unwrap_or_default().lines().map(str::to_string).collect::<Vec<_>>();
        let ghost = |s: &mut Session| s.eval_to_string("(%editor-ghost 1)").unwrap();
        // Poll, as the window does when it is woken, until the ghost is WANT.
        let comes = |s: &mut Session, want: &str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                s.poll();
                if s.eval_to_string("(%editor-ghost 1)").unwrap() == want {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            false
        };

        s.call("(begin (%editor-goto-line 1 0) (%editor-act 1 \"end\"))");
        for c in [" ", "(", "h", " ", "x"] {
            s.text(c);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        assert_eq!(ghost(&mut s), "#f", "nothing yet: the pause has not passed");
        assert!(comes(&mut s, "\"from claude\""), "the answer never showed");
        let lines = sent();
        assert_eq!(lines.len(), 1, "five keys, one request: {lines:?}");
        assert!(lines[0].contains("(define (f x) (h x<CURSOR/>)"), "the text round the cursor: {}", lines[0]);
        assert!(lines[0].contains("a.scm (scheme)") && lines[0].contains("at most 5 lines"), "{}", lines[0]);
        assert!(lines[0].contains("scm dialect") && lines[0].contains("that the file shows to exist"), "what to hold to in Scheme: {}", lines[0]);
        // (Each process the stand-in is started as writes this afresh, the
        // spare behind the request among them: read it once it is whole.)
        let argv = (0..200)
            .find_map(|_| {
                let a = std::fs::read_to_string(fake.join("argv")).unwrap_or_default();
                (a.ends_with("disabled\n")).then_some(a).or_else(|| {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    None
                })
            })
            .unwrap_or_default();
        assert!(argv.contains("--model\nclaude-sonnet-4-6\n") && argv.ends_with("--thinking\ndisabled\n"), "{argv}");
        assert!(argv.contains("--include-partial-messages\n"), "the answer is read as it is written: {argv}");
        assert!(s.eval_to_string("(caar *suggest-times*)").unwrap().parse::<u32>().is_ok(), "each answer is timed");
        // …and what happened is a line each in the log: the answer, that it
        // showed, and — after TAB — that it was taken.
        s.key("tab");
        assert!(crate::editorpane::text(app::EDITOR).contains("(h xfrom claude"), "{}", crate::editorpane::text(app::EDITOR));
        let log = std::fs::read_to_string(format!("{dir}/log.txt")).unwrap();
        let said: Vec<&str> = log.lines().map(|l| l.split_once(' ').unwrap().1).collect();
        // (The buffer is judged, and "claude" is a name nothing defines.)
        assert!(matches!(&said[..], [answer, "shown 1 lines 1 undefined", "taken"] if answer.starts_with("answer ") && answer.ends_with("ms 7 thinking")), "{said:?}");

        // Asked, and the cursor gone before the answer: it is not shown.
        s.text(" ");
        s.call("(%editor-act 1 \"left\")");
        std::thread::sleep(std::time::Duration::from_millis(600));
        s.poll();
        assert_eq!(ghost(&mut s), "#f", "an answer for where the cursor was");

        // A model the login does not offer: off, and the reason said.
        s.call("(%editor-act 1 \"end\")");
        for c in "refuse".chars() {
            s.text(&c.to_string());
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while s.eval_to_string("(suggest-on?)").unwrap() == "#t" && std::time::Instant::now() < deadline {
            s.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(s.eval_to_string("(suggest-on?)").unwrap(), "#f", "the mode is put off");
        let said: Vec<String> = crate::textpane::lines(app::MINIBUFFER).into_iter().map(|(_, l)| l).collect();
        assert!(said.iter().any(|l| l.contains("suggestions off") && l.contains("may not exist")), "{said:?}");
        assert_eq!(crate::suggest::processes(), 0, "and no process is kept");
        crate::suggest::stop();
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&fake);
    }

    /// The editor's tabs through the shell (35-tabs): a press on a tab shows
    /// its buffer, its x closes it, a modified one asks first (n keeps it),
    /// a right-press opens the tab's own menu, whose Close others / to the
    /// left / to the right close relative to that tab, and the chevron lists
    /// every buffer when they do not all fit.
    #[test]
    fn the_tabs_show_close_and_list_the_buffers() {
        let dir = std::env::temp_dir().join(format!("edit-tabs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<String> = ["a.scm", "b.scm", "c.scm", "d.scm"]
            .iter()
            .map(|n| {
                let f = dir.join(n);
                std::fs::write(&f, format!("({})\n", n.trim_end_matches(".scm"))).unwrap();
                f.to_string_lossy().replace('\\', "/")
            })
            .collect();
        crate::editorpane::set_vi(false);
        app::resize(800, 600, 1.0);
        let mut s = Session::boot(None, &files).expect("boot");
        let names = |s: &mut Session| s.eval_to_string("(map buffer-name (tab-buffers))").unwrap();
        let active = |s: &mut Session| s.eval_to_string("(buffer-name (%editor-active-buffer (editor-pane-id)))").unwrap();
        assert_eq!(names(&mut s), r#"("a.scm" "b.scm" "c.scm" "d.scm")"#);
        let mut fb = crate::framebuffer::Framebuffer::new(800, 600);
        let r = app::rect(app::EDITOR).unwrap();
        let mid = r.y as f32 + crate::editorpane::tab_bar_height(1.0) / 2.0;
        // Where on the bar NAME's tab (or its x) is.
        let find = |s: &mut Session, name: &str, close: bool| -> f64 {
            app::draw(&mut crate::framebuffer::Framebuffer::new(800, 600));
            let buf: u32 = s.eval_to_string(&format!("(buffer-by-name \"{name}\")")).unwrap().parse().unwrap();
            let want = if close { crate::editorpane::TabPart::Close(buf) } else { crate::editorpane::TabPart::Tab(buf) };
            (r.x..r.x + r.w)
                .map(|x| x as f32)
                .find(|&x| crate::editorpane::tab_at(app::EDITOR, x, mid) == Some(want))
                .unwrap_or_else(|| panic!("no {want:?} for {name}")) as f64
        };
        let y = mid as f64;

        // A press shows the buffer, and the editor has the keyboard.
        let x = find(&mut s, "b.scm", false);
        s.click(x + 2.0, y, false, false);
        assert_eq!(active(&mut s), "\"b.scm\"");
        assert_eq!(app::typing(), Some(app::EDITOR));

        // Its x closes it; the active one stays.
        let x = find(&mut s, "c.scm", true);
        s.click(x + 1.0, y, false, false);
        assert_eq!(names(&mut s), r#"("a.scm" "b.scm" "d.scm")"#);
        assert_eq!(active(&mut s), "\"b.scm\"");

        // A modified one asks; n keeps it, y closes it.
        s.call("(%editor-act (editor-pane-id) \"insert\" \"x\")");
        let x = find(&mut s, "b.scm", true);
        s.click(x + 1.0, y, false, false);
        assert!(s.eval_to_string("(%edit :prompt)").unwrap().contains("modified; kill anyway? (y/n)"));
        s.call("((%edit :on-submit) \"n\")");
        assert_eq!(names(&mut s), r#"("a.scm" "b.scm" "d.scm")"#);
        // EDIT_TABS_SHOT=dir saves what the bar looks like, here and full.
        let shot = |fb: &mut crate::framebuffer::Framebuffer, name: &str| {
            if let Ok(out) = std::env::var("EDIT_TABS_SHOT") {
                app::draw(fb);
                fb.save_png(std::path::Path::new(&out).join(name)).expect("saved");
            }
        };
        shot(&mut fb, "tabs.png");

        // The tab's own menu, from a right-press on it.
        let x = find(&mut s, "b.scm", false);
        s.menu_press(x + 2.0, y, false);
        s.menu_release(x + 2.0, y);
        assert_eq!(
            s.eval_to_string("(map car (%state-ref *menu* :items))").unwrap(),
            r#"("Close" "Close others" "Close to the left" "Close to the right")"#
        );
        s.call("(on-menu-cancel)");
        assert_eq!(s.eval_to_string("(buffer-name *tab-menu-buffer*)").unwrap(), "\"b.scm\"");
        // Close to the right: d goes. To the left: a goes. Others, the one
        // left with b, b being modified: asked, y.
        s.call("(close-tabs-to-the-right)");
        assert_eq!(names(&mut s), r#"("a.scm" "b.scm")"#);
        s.call("(close-tabs-to-the-left)");
        assert_eq!(names(&mut s), r#"("b.scm")"#);
        s.call("(close-tabs-to-the-left)");
        assert_eq!(names(&mut s), r#"("b.scm")"#, "nothing to the left");
        // Closing the last buffer leaves a fresh *scratch*, once it is
        // agreed to.
        s.call("(close-tab) ((%edit :on-submit) \"y\")");
        assert_eq!(names(&mut s), r#"("*scratch*")"#);

        // Too many to fit: the chevron, and a press on it lists every buffer.
        for i in 0..14 {
            s.call(&format!(
                "(let ((b (%editor-buffer-new (editor-pane-id)))) (%buffer-set-name (editor-pane-id) b \"a-long-buffer-name-{i}.scm\") (visit-buffer b))"
            ));
        }
        app::draw(&mut fb);
        let more = (r.x..r.x + r.w)
            .rev()
            .map(|x| x as f32)
            .find(|&x| crate::editorpane::tab_at(app::EDITOR, x, mid) == Some(crate::editorpane::TabPart::More))
            .expect("a chevron");
        assert!(!crate::editorpane::tabs_hidden(app::EDITOR).is_empty());
        s.click(more as f64 - 2.0, y, false, false);
        shot(&mut fb, "tabs-full.png");
        assert_eq!(s.eval_to_string("(menu-open?)").unwrap(), "#t");
        assert_eq!(s.eval_to_string("(length (%state-ref *menu* :items))").unwrap(), "15");
        s.call("(on-menu-cancel)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_standalone_session_types_sends_saves_and_draws() {
        let dir = std::env::temp_dir().join(format!("edit-standalone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hello.scm");
        std::fs::write(&file, "(define greeting \"hi\")\n").unwrap();
        let file = file.to_string_lossy().replace('\\', "/");
        crate::editorpane::set_vi(false);
        app::resize(800, 600, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&file)).expect("boot");
        // A Scheme file sends to a separate scm by default
        // (`files_default_to_a_separate_scm`); this test is about the
        // editor, so it keeps the file in the editor's image.
        s.call("(run-in-editor-image)");
        assert_eq!(app::typing(), Some(app::EDITOR), "the editor has the keyboard");
        assert_eq!(app::panel(), None, "no REPL or terminal at startup");
        assert!(!crate::termpane::is_open(app::TRANSCRIPT), "and no shell started");
        assert_eq!(s.eval_to_string("(%editor-text 1)").unwrap(), "\"(define greeting \\\"hi\\\")\\n\"");

        // Type at the end and send the form before point: C-x C-e.
        s.call("(%editor-act 1 \"buffer-end\")");
        for c in "(string-length greeting)".chars() {
            s.text(&c.to_string());
        }
        s.call("(eval-buffer)"); // greeting defined
        s.key("C-x");
        s.key("C-e");
        let transcript: Vec<String> = crate::textpane::lines(app::TRANSCRIPT).into_iter().map(|(_, l)| l).collect();
        assert!(transcript.iter().any(|l| l == "=> 2"), "{transcript:?}");

        // C-x C-s writes the file.
        s.key("C-x");
        s.key("C-s");
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(saved.ends_with("(string-length greeting)"), "{saved:?}");

        // M-x prompts with a cursor where the command goes.
        let theme = crate::theme::Theme::default();
        let accent_in = |r: crate::framebuffer::Rect| {
            let mut fb = crate::framebuffer::Framebuffer::new(800, 600);
            app::draw(&mut fb);
            (r.y..r.y + r.h)
                .flat_map(|y| (r.x..r.x + r.w).map(move |x| (x, y)))
                .filter(|&(x, y)| fb.pixels[(y * 800 + x) as usize] == theme.text_accent)
                .count()
        };
        let mini = app::rect(app::MINIBUFFER).unwrap();
        let strip = crate::framebuffer::Rect { w: mini.w / 2, ..mini };
        let before = accent_in(strip);
        s.key("M-x");
        assert_eq!(app::typing(), Some(app::MINIBUFFER));
        assert!(accent_in(strip) > before + 20, "the prompt draws its cursor block");
        // Backspace edits the line; C-g aborts and gives the editor back.
        for c in "abc".chars() {
            s.text(&c.to_string());
        }
        s.key("backspace");
        assert_eq!(crate::textpane::input(app::MINIBUFFER).0, "ab");
        s.key("C-g");
        assert_eq!(app::typing(), Some(app::EDITOR), "C-g aborted the prompt");
        // RET on a completion row runs the command: ONE RET, not one to take
        // the row and a second to run it (k2, 2026-12-14). TAB takes the row
        // and stays, so arguments can follow.
        s.eval_to_string("(define m-x-ran 0) (define (m-x-probe-command) (set! m-x-ran (+ m-x-ran 1)))").unwrap();
        s.key("M-x");
        for c in "m-x-probe-comm".chars() {
            s.text(&c.to_string());
        }
        s.key("tab");
        assert_eq!(s.eval_to_string("(and (%edit :comp) #t)").unwrap(), "#t", "TAB opened the menu");
        s.key("return");
        assert_eq!(s.eval_to_string("m-x-ran").unwrap(), "1", "one RET took the row and ran it");
        assert_eq!(app::typing(), Some(app::EDITOR), "and the prompt closed");
        s.key("M-x");
        for c in "m-x-probe-comm".chars() {
            s.text(&c.to_string());
        }
        s.key("tab");
        s.key("tab");
        assert_eq!(crate::textpane::input(app::MINIBUFFER).0, "m-x-probe-command");
        assert_eq!(s.eval_to_string("m-x-ran").unwrap(), "1", "TAB took the row without running it");
        s.key("return");
        assert_eq!(s.eval_to_string("m-x-ran").unwrap(), "2");
        // C-x C-f prompts in the minibuffer; Escape gives the keyboard back.
        s.key("C-x");
        s.key("C-f");
        assert_eq!(app::typing(), Some(app::MINIBUFFER));
        assert!(s.escape());
        assert_eq!(app::typing(), Some(app::EDITOR));

        let mut fb = crate::framebuffer::Framebuffer::new(800, 600);
        app::draw(&mut fb);
        let theme = crate::theme::Theme::default();
        assert!(fb.pixels.iter().filter(|&&p| p == theme.editor_bg).count() > 10_000, "the editor painted");

        // E5: a program in the lower pane takes the keyboard; what is typed
        // reaches it; C-x o goes back to the editor, and a buffer attached
        // to the terminal sends its forms there.
        s.call(r#"(term-open "/bin/sh")"#);
        assert_eq!(app::typing(), Some(app::TRANSCRIPT));
        assert_eq!(app::kind_name(app::TRANSCRIPT), Some("term"));
        for c in "echo typed-$((2+3))".chars() {
            s.text(&c.to_string());
        }
        s.key("return");
        let wait = |want: &str| {
            let t0 = std::time::Instant::now();
            while t0.elapsed() < std::time::Duration::from_secs(10) {
                if crate::termpane::screen_text(app::TRANSCRIPT).iter().any(|l| l == want) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            false
        };
        assert!(wait("typed-5"), "{:?}", crate::termpane::screen_text(app::TRANSCRIPT));
        s.key("C-x");
        s.key("o");
        assert_eq!(app::typing(), Some(app::EDITOR), "C-x o left the terminal");
        s.call("(term-attach)");
        s.call(r#"(%editor-set-text 1 "echo sent-$((3*3))")"#);
        s.call("(eval-buffer)");
        assert!(wait("sent-9"), "{:?}", crate::termpane::screen_text(app::TRANSCRIPT));
        let mut fb = crate::framebuffer::Framebuffer::new(800, 600);
        app::draw(&mut fb);
        // The strip's two icons: the terminal's, lit, hides the whole panel
        // (the program runs on) and shows it again; the λ swaps in the REPL.
        assert_eq!(app::panel(), Some(app::Panel::Terminal), "running an attached buffer shows its terminal");
        let (files_icon, repl_icon, term_icon) = icons();
        assert_eq!(app::icon_at(term_icon.0, term_icon.1), Some(app::Icon::Terminal));
        assert_eq!(app::icon_at(repl_icon.0, repl_icon.1), Some(app::Icon::Repl));
        assert_eq!(app::icon_at(files_icon.0, files_icon.1), Some(app::Icon::Files));
        // The suggestions button is after them all, apart, and wide enough
        // for its words.
        let rects = app::icon_rects();
        let of = |which: app::Icon| rects.iter().find(|(i, _)| *i == which).unwrap().1;
        let (agent, suggest) = (of(app::Icon::Agent), of(app::Icon::Suggest));
        assert!(suggest.x > agent.x + agent.w + 5 && suggest.w > 3 * agent.w, "{agent:?} {suggest:?}");
        assert!(suggest.x + suggest.w <= 800 - 28, "clear of the window's corner: {suggest:?}");
        assert_eq!(app::icon_at(suggest.x as f64 + 2.0, suggest.y as f64 + 2.0), Some(app::Icon::Suggest));
        // Hover help: on an icon its tip floats above it, and leaving clears it.
        let frame = || {
            let mut fb = crate::framebuffer::Framebuffer::new(800, 600);
            app::draw(&mut fb);
            fb.pixels
        };
        let plain = frame();
        assert!(app::hover_icon(term_icon.0, term_icon.1), "the pointer arrived on an icon");
        assert_eq!(app::hovered_icon().map(app::Icon::tip), Some("terminal"));
        let tipped = frame();
        let changed: Vec<usize> = (0..plain.len()).filter(|&i| plain[i] != tipped[i]).collect();
        assert!(changed.len() > 200, "a tip is drawn ({} px)", changed.len());
        assert!(changed.iter().all(|&i| ((i / 800) as f64) < term_icon.1 - 7.0), "above the icon");
        assert!(app::hover_icon(-1.0, -1.0), "and left");
        assert_eq!(frame(), plain, "taking the tip with it");
        s.call("(toggle-panel :terminal)");
        assert_eq!(app::panel(), None, "hidden");
        assert!(app::rect(app::TRANSCRIPT).is_none(), "and the editor has the height");
        assert!(crate::termpane::is_open(app::TRANSCRIPT), "the program runs on");
        s.call("(toggle-panel :terminal)");
        assert_eq!(app::kind_name(app::TRANSCRIPT), Some("term"), "shown again");
        assert_eq!(app::typing(), Some(app::TRANSCRIPT));
        s.call("(toggle-panel :repl)");
        assert_eq!(app::panel(), Some(app::Panel::Repl), "the REPL instead");
        assert_eq!(app::kind_name(app::TRANSCRIPT), Some("text"));
        // The REPL: a complete form answers; an open one continues.
        for c in "(* 6 7)".chars() {
            s.text(&c.to_string());
        }
        s.key("return");
        for line in ["(+ 1", "2)"] {
            for c in line.chars() {
                s.text(&c.to_string());
            }
            s.key("return");
        }
        let transcript: Vec<String> = crate::textpane::lines(app::TRANSCRIPT).into_iter().map(|(_, l)| l).collect();
        assert!(transcript.iter().any(|l| l == "=> 42"), "{transcript:?}");
        assert!(transcript.iter().any(|l| l == "=> 3"), "a form over two lines: {transcript:?}");
        // Guile's REPL command names, at scm's prompt.
        let type_line = |s: &mut Session, line: &str| {
            for c in line.chars() {
                s.text(&c.to_string());
            }
            s.key("return");
        };
        for line in [
            r#"(define (area r) "Circle area." (* 3 r r))"#,
            ",help",
            ",describe area",
            "(define (twice x) \"Doubles X.\\nA second line.\" (* 2 x))",
            "(doc 'twice)",
            ",a circle",
            ",expand1 (when a b)",
            ",t (area 2)",
            "(car 1)",
            ",bt",
            ",frobnicate",
        ] {
            type_line(&mut s, line);
        }
        let t: Vec<String> = crate::textpane::lines(app::TRANSCRIPT).into_iter().map(|(_, l)| l).collect();
        let has = |want: &str| t.iter().any(|l| l.contains(want));
        assert!(has(",describe NAME"), ",help lists the commands: {t:?}");
        assert!(has("(area r)") && has("Circle area."), ",describe: {t:?}");
        // (doc 'NAME) reads as ,describe NAME: a line a row, no written string.
        assert!(t.iter().any(|l| l == "Doubles X.") && t.iter().any(|l| l == "A second line."), "(doc 'twice): {t:?}");
        assert!(!t.iter().any(|l| l.starts_with("=> \"Doubles")), "(doc 'twice) is not a written string: {t:?}");
        assert!(has("=> (area)"), ",a finds area by its docstring: {t:?}");
        assert!(has("=> (if a (begin b)"), ",expand1: {t:?}");
        assert!(has("=> 12") && t.iter().any(|l| l.starts_with(";; ") && l.ends_with(" s")), ",t: {t:?}");
        assert!(has("  in (car 1)"), ",bt shows the last error's call: {t:?}");
        assert!(has("unknown command ,frobnicate"), "{t:?}");
        s.call("(term-close)");
        assert_eq!(app::panel(), Some(app::Panel::Repl), "a closed terminal leaves the REPL");

        // The divider is the editor's modeline: grabbed on the bar (its
        // centre line, not the panel's edge below it), dragged up, the bar's
        // centre follows the pointer and the panel grows to meet it.
        let top = app::rect(app::TRANSCRIPT).unwrap().y as f64;
        let half = crate::editorpane::modeline_height(1.0) as f64 / 2.0;
        let mid = { let e = app::rect(app::EDITOR).unwrap(); e.x as f64 + e.w as f64 / 2.0 };
        assert_eq!(app::divider_at(mid, top - half), Some(app::Divider::Panel), "the bar's centre line");
        assert_eq!(app::divider_at(mid, top + 6.0), None, "not the panel's own text below it");
        app::drag_divider(app::Divider::Panel, mid, top - half - 100.0);
        let (ed, panel) = (app::rect(app::EDITOR).unwrap(), app::rect(app::TRANSCRIPT).unwrap());
        assert!((panel.y as f64 - (top - 100.0)).abs() <= 1.0, "the bar moved with the pointer");
        assert_eq!(ed.y + ed.h, panel.y, "the editor ends where the panel starts");

        // Menus: a quick right-click on the editor posts its sends; on the
        // transcript, its own.
        s.call("(focus-scene-editor)");
        let menu_at = |s: &mut Session, id: u32| {
            let r = app::rect(id).unwrap();
            // Below the editor's tab bar, whose tabs have a menu of their own.
            let below = if id == app::EDITOR { crate::editorpane::tab_bar_height(crate::host::ui_scale()) as f64 } else { 0.0 };
            let (x, y) = (r.x as f64 + 40.0, r.y as f64 + below + 20.0);
            s.menu_press(x, y, false);
            s.menu_release(x, y);
            let open = s.eval_to_string("(menu-open?)").unwrap();
            let items = s.eval_to_string("(and *menu* (map car (%state-ref *menu* :items)))").unwrap_or_default();
            s.call("(on-menu-cancel)");
            (open, items)
        };
        // Every item that has a key shows it, the sends' guarded lambdas
        // included (the shell labels them).
        let labels = s.eval_to_string("(%item-labels (hash-table-ref *menus* :editor))").unwrap();
        for key in ["C-M-x", "C-x C-e", "C-c C-b", "C-c C-r", "C-c C-d d", "s-c", "s-v"] {
            assert!(labels.contains(&format!("\\t{key}")), "{key} missing: {labels}");
        }
        let (open, items) = menu_at(&mut s, app::EDITOR);
        assert_eq!(open, "#t", "the editor's menu opened");
        assert!(items.contains("send defun"), "{items}");
        let (open, items) = menu_at(&mut s, app::TRANSCRIPT);
        assert_eq!(open, "#t");
        assert!(items.contains("terminal"), "{items}");

        s.key("C-x");
        s.key("C-c");
        assert!(app::quit_requested());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rust with rust-analyzer, through the shell as a user reaches it:
    /// a .rs file opens as Rust, TAB's pool has the crate's names, M-.
    /// jumps, describe shows the doc, the argument hint is echoed when the
    /// host is woken, a saved file's errors are underlined, the modeline
    /// names the server once it is ready, and C-x k lets the file go.
    /// `cargo test -p edit --lib rust_analyzer_through_the_shell -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn rust_analyzer_through_the_shell() {
        use std::time::{Duration, Instant};
        let dir = std::env::temp_dir().join(format!("edit-ra-shell-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
        let src = "/// Frobs it.\nfn frobnicate(x: u32) -> u32 { x }\n\nfn main() {\n    let y: u32 = \"no\";\n    frobnicate(1);\n    frob\n}\n";
        let main = dir.join("src/main.rs");
        std::fs::write(&main, src).unwrap();
        let file = main.to_string_lossy().replace('\\', "/");
        crate::editorpane::set_vi(false);
        app::resize(800, 600, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&file)).expect("boot");
        assert_eq!(s.eval_to_string("(%buffer-language 1 (%editor-active-buffer 1))").unwrap(), "\"rust\"");
        let mut fb = crate::framebuffer::Framebuffer::new(800, 600);
        app::draw(&mut fb);
        // TAB's pool at the end of `    frob`, once the server has loaded.
        s.call("(%editor-goto-line 1 6) (%editor-act 1 \"end\")");
        let t0 = Instant::now();
        let mut pool = String::new();
        // The server's pool, not the buffer's words (\"Frobs\" is a word of
        // the doc comment) that answer while it loads.
        let served = |p: &str| p.contains("\"frobnicate\"") && !p.contains("\"Frobs\"");
        while t0.elapsed() < Duration::from_secs(120) && !served(&pool) {
            pool = s.eval_to_string("(editor-candidates)").unwrap();
            std::thread::sleep(Duration::from_millis(100));
        }
        eprintln!("pool after {:?}: {}", t0.elapsed(), &pool[..pool.len().min(120)]);
        assert!(served(&pool), "{pool} / {}", s.eval_to_string("(%lsp-status 1)").unwrap());
        // Describe on the call; M-. to the definition.
        s.call("(editor-goto 1 5 6)");
        let th = Instant::now();
        let mut h = String::from("#f");
        while th.elapsed() < Duration::from_secs(60) && h == "#f" {
            h = s.eval_to_string("(%lsp-hover 1)").unwrap();
            std::thread::sleep(Duration::from_millis(100));
        }
        eprintln!("hover after {:?}: {h}", th.elapsed());
        s.call("(editor-describe)");
        let transcript: Vec<String> = crate::textpane::lines(app::TRANSCRIPT).into_iter().map(|(_, l)| l).collect();
        assert!(transcript.iter().any(|l| l.contains("Frobs it.")), "{transcript:?}");
        s.call("(find-definition-at-point)");
        assert_eq!(s.eval_to_string("(%editor-cursor 1)").unwrap(), "(1 3)");
        // The argument hint, inside `frobnicate(|1)`, arrives on a wake.
        s.call("(go-back-from-definition) (editor-goto 1 5 15) (set! *editor-eldoc* #f) (editor-eldoc)");
        let t1 = Instant::now();
        let echoed = || crate::textpane::lines(app::MINIBUFFER).into_iter().any(|(_, l)| l.contains("fn frobnicate(x: u32)"));
        while t1.elapsed() < Duration::from_secs(10) && !echoed() {
            std::thread::sleep(Duration::from_millis(50));
            s.poll();
        }
        assert!(echoed(), "{:?}", crate::textpane::lines(app::MINIBUFFER));
        // Saved, cargo check's errors come back and are underlined.
        s.key("C-x");
        s.key("C-s");
        let t2 = Instant::now();
        let mut diags = String::new();
        while t2.elapsed() < Duration::from_secs(60) && !diags.contains("mismatched types") {
            std::thread::sleep(Duration::from_millis(200));
            app::draw(&mut fb);
            diags = s.eval_to_string("(%editor-diagnostics 1)").unwrap();
        }
        eprintln!("diagnostics: {diags}");
        assert!(diags.contains("mismatched types"), "{diags}");
        // The modeline's word, once the server has settled.
        let t3 = Instant::now();
        let mut mode = None;
        while t3.elapsed() < Duration::from_secs(60) && mode.as_deref() != Some("rust-analyzer") {
            std::thread::sleep(Duration::from_millis(200));
            mode = crate::lsp::mode(&file, "rust");
        }
        assert_eq!(mode.as_deref(), Some("rust-analyzer"));
        // C-x k: the server is told, and forgets the file.
        s.key("C-x");
        s.key("k");
        assert_eq!(crate::lsp::status(&file, "rust"), "rust-analyzer has not seen this buffer yet");
        assert_eq!(crate::lsp::mode(&file, "rust"), None);
        crate::lsp::stop(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every row of the :help page names what its key runs. An anonymous
    /// binding printed #<procedure>, which the reading view showed as a bare
    /// `#` (Kevin, 2026-11-14: "C-a - #"), and labels filed by key alone let
    /// the minibuffer's C-a name the editor's.
    /// M-? lists the uses of the name at point across the indexed files —
    /// uses, not words — with each line, and RET goes to one (E8).
    #[test]
    fn find_references_lists_the_uses() {
        app::resize(800, 600, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        let dir = std::env::temp_dir().join(format!("edit-refs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.scm"), "(define (slab w) (box w))\n(slab 1)\n").unwrap();
        std::fs::write(dir.join("b.scm"), "(let ((slab 2)) slab)\n'slab\n(map slab xs)\n").unwrap();
        // As the standalone roots it: the real path (/var is /private/var).
        let d = std::fs::canonicalize(&dir).unwrap().to_string_lossy().replace('\\', "/");
        s.call(&format!("(%xref-index (list \"{d}\")) (open-path \"{d}/a.scm\") (editor-goto 1 1 2)"));
        assert_eq!(s.eval_to_string("(length (reference-sites \"slab\"))").unwrap(), "2", "uses, not words");
        s.key("M-S-/");
        let prompt = s.eval_to_string("(%state-ref *edit* :prompt)").unwrap();
        assert_eq!(prompt, "\"2 uses of slab: \"");
        let shown = s.eval_to_string("(%state-ref (%edit :comp) :cands)").unwrap();
        assert!(shown.contains("a.scm:2  (slab 1)") && shown.contains("b.scm:3  (map slab xs)"), "the list is up, each with its line: {shown}");
        let labels = s.eval_to_string("(map (lambda (st) (%list-ref/default st 1 #f)) (reference-sites \"slab\"))").unwrap();
        assert_eq!(labels, "(1 2)", "a.scm line 2, b.scm line 3");
        // A Rust file saved is not read as Scheme into the index.
        std::fs::write(dir.join("c.rs"), "fn slab() {}\n").unwrap();
        s.key("C-g");
        s.call(&format!("(open-path \"{d}/c.rs\") (save-buffer)"));
        let wrote = crate::textpane::lines(app::MINIBUFFER).into_iter().any(|(_, l)| l.starts_with("wrote ") && l.ends_with("c.rs"));
        assert!(wrote, "saved");
        assert_eq!(s.eval_to_string("(length (reference-sites \"slab\"))").unwrap(), "2", "c.rs is not Scheme");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Scheme file is judged as it is typed (E8): a name nothing binds and
    /// a call with the wrong count are warnings, M-g n goes to them, the
    /// modeline counts them — and a fix clears them.
    #[test]
    fn a_scheme_file_warns_before_it_runs() {
        app::resize(800, 600, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        let dir = std::env::temp_dir().join(format!("edit-warn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("w.scm");
        std::fs::write(&f, "(define (cube x) (* x x x))\n(cube 1 2)\n(dispaly (cube 3))\n(let ((y 2)) (list y 'zz))\n").unwrap();
        let f = std::fs::canonicalize(&f).unwrap().to_string_lossy().replace('\\', "/");
        s.call(&format!("(open-path \"{f}\")"));
        let mut fb = crate::framebuffer::Framebuffer::new(800, 600);
        app::draw(&mut fb);
        let warnings = |s: &mut Session| s.eval_to_string("(filter (lambda (d) (= (cadddr d) 2)) (%editor-diagnostics 1))").unwrap();
        let w = warnings(&mut s);
        assert!(w.contains("(1 1 \"cube takes 1 argument, given 2\" 2)"), "{w}");
        assert!(w.contains("(2 1 \"dispaly is not defined"), "{w}");
        assert_eq!(w.matches("is not defined").count(), 1, "y and 'zz are not warned of: {w}");
        s.call("(%editor-goto-line 1 0) (goto-diagnostic)");
        assert_eq!(s.eval_to_string("(%editor-cursor 1)").unwrap(), "(1 1)", "M-g n goes to the first");
        // Fixed, the warnings go.
        s.call("(%editor-set-text 1 \"(define (cube x) (* x x x))\\n(cube 1)\\n(display (cube 3))\\n\")");
        app::draw(&mut fb);
        assert_eq!(warnings(&mut s), "()");
        s.call("(set-editor-warnings #f)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_help_row_names_its_command() {
        app::resize(800, 600, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        let md = s.eval_to_string("(string-append (vi-help-markdown) (keybindings-markdown))").unwrap();
        let bad: Vec<&str> =
            md.split("\\n").filter(|l| l.contains("#<") || l.contains("unnamed")).collect();
        assert!(bad.is_empty(), "rows without a name: {bad:?}");
        assert!(md.contains("- `C-a` — **editor-line-start**"), "the editor's C-a: {md}");
        assert!(md.contains("- `C-a` — **edit-line-start**"), "the minibuffer's C-a");
        assert!(!md.contains("## Mouse"), "the standalone adds no gestures");
        // A host's sections that are not bindings (the modeler's mouse
        // gestures) close the page, the transcript's rule a heading.
        s.call(r#"(set! *show-keys-extra* (lambda () (list (cons "── mouse ──────" '(("S-drag" "add to the selection"))))))"#);
        let md = s.eval_to_string("(keybindings-markdown)").unwrap();
        assert!(md.contains("\\n## Mouse\\n\\n- `S-drag` — add to the selection\\n"), "{md}");
    }

    /// M-x view-swank-keybindings (k2, 2026-12-14): every key it lists is
    /// bound in the standalone, and every command it names is defined, so
    /// the page cannot quietly go stale as keys move.
    #[test]
    fn the_swank_keys_page_lists_only_what_is_there() {
        app::resize(800, 600, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        let md = s.eval_to_string("(swank-keybindings-markdown)").unwrap();
        assert!(!md.contains("not bound here"), "a listed key is not bound: {md}");
        for heading in ["Sending code", "The debugger", "The inspector", "Finding", "Documentation and tools"] {
            assert!(md.contains(&format!("## {heading}")), "{heading}: {md}");
        }
        assert!(md.contains("- `C-c I` — **lisp-inspect**"), "S-i shown as I: {md}");
        assert!(md.contains("- `C-c RET` — **lisp-macroexpand**"), "return shown as RET: {md}");
        assert!(md.contains("- `M-x sbcl-connect` —"), "{md}");
        let names = s
            .eval_to_string(
                "(append-map (lambda (sec) (filter-map (lambda (row) (and (car row) (cadr row))) (caddr sec))) *swank-key-sections*)",
            )
            .unwrap();
        let names: Vec<&str> = names.trim_matches(|c| c == '(' || c == ')').split('"').filter(|n| !n.trim().is_empty()).collect();
        assert!(names.len() > 30, "{names:?}");
        for n in names {
            assert_eq!(s.eval_to_string(&format!("(procedure? {n})")).unwrap(), "#t", "{n} is not a command");
        }
        s.call("(view-swank-keybindings)");
        assert_eq!(s.eval_to_string("(buffer-name (%editor-active-buffer (editor-pane-id)))").unwrap(), "\"*swank-keys*\"");
    }

    /// The debugger's page shows a condition's text as it is: "The variable
    /// *SQUARE* is unbound." was set as "The variable SQUARE is unbound." in
    /// italic, CommonMark taking the stars for emphasis (seen filming the
    /// Swank demo, 2026-12-14). A made-up break: no SBCL needed.
    #[test]
    fn the_debugger_page_shows_stars_and_brackets_as_text() {
        app::resize(800, 600, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        s.call(
            r#"(define d (vector "1" 1 "The variable *SQUARE* is unbound." "[Condition of type UNBOUND-VARIABLE]"
                                 '(("CONTINUE" "Retry using *SQUARE*.") ("*ABORT" "Return to top level."))
                                 '((0 "(F *X* [1])")) (make-hash-table eqv?) 0))"#,
        );
        let md = s.eval_to_string("(debugger-markdown d)").unwrap();
        assert!(md.contains(r"# The variable \\*SQUARE\\* is unbound."), "{md}");
        assert!(md.contains(r"_\\[Condition of type UNBOUND\\_VARIABLE\\]_") || md.contains(r"_\\[Condition of type UNBOUND-VARIABLE\\]_"), "{md}");
        assert!(md.contains(r"- [0 · \\[CONTINUE\\] Retry using \\*SQUARE\\*.](dbg:restart:0)"), "{md}");
        assert!(md.contains(r"- [1 · \\[\\*ABORT\\] Return to top level.](dbg:restart:1)"), "{md}");
        assert!(md.contains(r"### [0 · (F \\*X\\* \\[1\\])](dbg:call:0)"), "{md}");
        assert_eq!(s.eval_to_string(r#"(md-escape "a*b_c`d")"#).unwrap(), r#""a\\*b\\_c\\`d""#);
    }

    /// Where a send goes: a Scheme FILE to the editor's image, as the
    /// scratch and the editor's own files do -- until M-x scm-start runs a
    /// scm of its own (Kevin, 2026-11-23); with scm on the PATH, the file's
    /// sends then really run over there, and completion and describe read
    /// that scm.
    #[test]
    fn files_send_to_the_editor_until_a_scheme_is_started() {
        app::resize(800, 600, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        let name = |s: &mut Session| {
            s.eval_to_string("(%alist-ref (backend-of (%editor-active-buffer 1)) :name #f)").unwrap()
        };
        assert_eq!(name(&mut s), "\"this image\"", "the scratch is the editor's");
        let shell_file = super::super::shell_dir().join("05-buffers.scm").to_string_lossy().replace('\\', "/");
        s.call(&format!("(open-path \"{shell_file}\")"));
        assert_eq!(name(&mut s), "\"this image\"", "the editor's own files are the editor's");

        let dir = std::env::temp_dir().join(format!("edit-scm-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prog.scm");
        std::fs::write(&file, "(define (cube x) (* x x x))\n(cube 3)\n").unwrap();
        let file = file.to_string_lossy().replace('\\', "/");
        s.call(&format!("(open-path \"{file}\")"));
        assert_eq!(name(&mut s), "\"this image\"", "a Scheme file is the editor's until a Scheme is started");
        let scm_on_path =
            std::process::Command::new("scm").arg("--version").output().is_ok_and(|o| o.status.success());
        if !scm_on_path {
            eprintln!("scm is not on the PATH: the separate-process half skipped");
        } else {
            s.call("(scm-start) (%editor-goto-line 1 0) (eval-defun) (%editor-goto-line 1 1) (eval-defun)");
            assert!(s.settle(10.0), "scm answers");
            let t: Vec<String> = crate::textpane::lines(app::TRANSCRIPT).into_iter().map(|(_, l)| l).collect();
            assert!(t.iter().any(|l| l == "=> 27"), "{t:?}");
            assert_eq!(s.eval_to_string("(%env-ref 'cube #f)").unwrap(), "#f", "not in the editor's image");
            assert!(name(&mut s).starts_with("\"scm at "), "{}", name(&mut s));
            assert_eq!(s.eval_to_string("(repl-prompt)").unwrap(), "\"scm λ > \"", "the REPL says where it is");
            // Completion and eldoc answer from that scm, where `cube` now is.
            assert_eq!(
                s.eval_to_string("(and (member \"cube\" (editor-candidates)) #t)").unwrap(),
                "#t",
                "a name sent to the file's scm completes"
            );
            // C-c C-d d on a function with a docstring, sent to that scm:
            // on its name, and on an argument of a call of it.
            s.call(r#"(%editor-rewrite 1 "(define (area w h) \"The area of a W by H rectangle.\" (* w h))\n(area 2 3)\n")"#);
            s.call("(%editor-goto-line 1 0) (eval-defun)");
            assert!(s.settle(10.0), "scm answers");
            for (from, to, what) in [(1, 5, "on the name"), (6, 7, "on an argument")] {
                s.call(&format!("(%pane-clear 2) (%editor-select 1 1 {from} {to}) (editor-describe)"));
                let t: Vec<String> = crate::textpane::lines(app::TRANSCRIPT).into_iter().map(|(_, l)| l).collect();
                assert!(t.iter().any(|l| l.starts_with("── (doc area)")), "{what}: {t:?}");
                assert!(t.iter().any(|l| l.contains("The area of a W by H rectangle.")), "{what}: {t:?}");
            }
            s.call(r#"(%editor-rewrite 1 "(define (cube x) (* x x x))\n(cube 3)\n")"#);
            // And at the REPL, which evaluates there too: TAB on `cu`
            // offers the function just sent (Kevin, 2026-11-17: it did
            // not — the prompt's names were this image's).
            s.call("(repl)");
            s.text("c");
            s.text("u");
            s.key("tab");
            assert_eq!(s.eval_to_string("(and (%edit :comp) (member \"cube\" (%comp :cands)) #t)").unwrap(), "#t", "cube completes at the REPL");
            s.key("escape");
            s.call("(focus-scene-editor)");
            // At a minibuffer prompt the names are still the editor's own.
            s.call("(read-minibuffer \"Name: \" (lambda (text) #f))");
            assert_eq!(s.eval_to_string("(and (member \"cube\" (*input-symbols*)) #t)").unwrap(), "#f");
            s.key("C-g");
            s.call("(focus-scene-editor)");
            s.call("(set! *editor-eldoc* #f) (%editor-goto-line 1 1)");
            s.key("right");
            s.key("right");
            s.call("(editor-eldoc)");
            let echoed = crate::textpane::lines(app::MINIBUFFER).into_iter().any(|(_, l)| l.contains("(cube x)"));
            assert!(echoed, "its signature is echoed: {:?}", crate::textpane::lines(app::MINIBUFFER));
            s.call("(remote-stop)");
            assert_eq!(name(&mut s), "\"this image\"", "stopped, the editor's again");
        }
        super::super::remote::close_all();
        super::super::swank::close_all();
        let _ = std::fs::remove_dir_all(&dir);
    }


    /// The file tree: rooted at the git checkout, folders first, what git
    /// ignores hidden; expand, collapse, collapse all; RET opens a file;
    /// the tree follows the buffer on screen; its menu shows its keys.
    #[test]
    fn the_file_tree_shows_the_checkout_and_opens_files() {
        let git = |dir: &std::path::Path, args: &[&str]| {
            std::process::Command::new("git").arg("-C").arg(dir).args(args).output().is_ok_and(|o| o.status.success())
        };
        let dir = std::env::temp_dir().join(format!("edit-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join(".gitignore"), "target/\n*.log\n").unwrap();
        std::fs::write(dir.join("a.scm"), "(a)\n").unwrap();
        std::fs::write(dir.join("noise.log"), "x").unwrap();
        std::fs::write(dir.join("src/b.scm"), "(b)\n").unwrap();
        std::fs::write(dir.join("src/deep/c.scm"), "(c)\n").unwrap();
        std::fs::write(dir.join("target/out"), "x").unwrap();
        if !git(&dir, &["init", "-q"]) {
            eprintln!("git is not on the PATH: skipped");
            return;
        }
        let root = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        let a = format!("{root}/a.scm");
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&a)).expect("boot");
        let rows = |s: &mut Session| -> Vec<String> {
            let n: usize = s.eval_to_string("(%pane-row-count 4)").unwrap().parse().unwrap();
            (0..n)
                .map(|i| {
                    let t = s.eval_to_string(&format!("(%pane-row-text 4 {i})")).unwrap();
                    t.trim_matches('"').replace(app::is_icon_mark, "").split_whitespace().collect::<Vec<_>>().join(" ")
                })
                .collect()
        };
        assert_eq!(s.eval_to_string("*files-root*").unwrap(), format!("\"{root}\""), "rooted at the checkout");
        let base = std::path::Path::new(&root).file_name().unwrap().to_string_lossy().into_owned();
        // What git ignores shows by default, dimmed (Kevin, 2026-12-12); i hides it.
        assert_eq!(
            rows(&mut s),
            vec![format!("▾ {base}"), "▸ src".into(), "▸ target".into(), "a.scm".into(), "noise.log".into()],
            "folders first; what git ignores shown"
        );
        assert_eq!(s.eval_to_string("(files-select! 0) (%pane-row-style 4 2)").unwrap(), "\"dim\"", "an ignored folder is dim");
        assert_eq!(s.eval_to_string("(%pane-row-style 4 1)").unwrap(), "\"normal\"");
        s.call("(files-toggle-ignored)");
        s.call(&format!("(files-reveal \"{a}\")"));
        let r = rows(&mut s);
        assert_eq!(r, vec![format!("▾ {base}"), "▸ src".into(), "a.scm".into()], "folders first; target/ and *.log hidden");
        // Each row's icon by kind: a folder, braces for source.
        assert!(s.eval_to_string("(%pane-row-text 4 1)").unwrap().contains(app::FOLDER_MARK));
        assert!(s.eval_to_string("(%pane-row-text 4 2)").unwrap().contains(app::CODE_MARK));
        assert_eq!(s.eval_to_string(r#"(files-file-mark "x.PNG")"#).unwrap().trim_matches('"'), format!("{0}{0}", app::IMAGE_MARK));
        assert_eq!(s.eval_to_string(r#"(files-file-mark "notes.txt")"#).unwrap().trim_matches('"'), format!("{0}{0}", app::FILE_MARK));
        // a.scm, the opened file, is the selection.
        assert_eq!(s.eval_to_string("(files-selected)").unwrap(), format!("\"{a}\""));

        // Expand src, then src/deep; collapse all closes both.
        s.call("(files-select! 1) (files-expand)");
        assert_eq!(rows(&mut s)[1..4].to_vec(), vec!["▾ src", "▸ deep", "b.scm"]);
        s.call("(files-select! 2) (files-expand)");
        assert!(rows(&mut s).contains(&"c.scm".to_string()));
        s.call("(files-collapse-all)");
        assert_eq!(rows(&mut s).len(), 3);
        // Ignored files on demand.
        s.call("(files-toggle-ignored)");
        assert!(rows(&mut s).contains(&"noise.log".to_string()) && rows(&mut s).contains(&"▸ target".to_string()));
        s.call("(files-toggle-ignored)");

        // RET on a file opens it in the editor, keyboard there.
        s.call("(files-select! 1) (files-expand) (files-select! 3) (files-activate)");
        assert_eq!(s.eval_to_string("(buffer-path (%editor-active-buffer 1))").unwrap(), format!("\"{root}/src/b.scm\""));
        assert_eq!(app::typing(), Some(app::EDITOR));
        // The tree follows the buffer on screen: back to a.scm by name.
        s.call(&format!("(visit-buffer (buffer-for-file \"{a}\"))"));
        assert_eq!(s.eval_to_string("(files-selected)").unwrap(), format!("\"{a}\""));
        // Revealing a deep file opens the folders above it.
        s.call(&format!("(files-reveal \"{root}/src/deep/c.scm\")"));
        assert_eq!(s.eval_to_string("(files-selected)").unwrap(), format!("\"{root}/src/deep/c.scm\""));

        // The menu has the folder commands, with their keys.
        let labels = s.eval_to_string("(%item-labels (hash-table-ref *menus* :files))").unwrap();
        for want in ["expand\\t+", "collapse\\t-", "collapse all", "open\\tRET"] {
            assert!(labels.contains(want), "{want} in {labels}");
        }
        // The tree's own keys reach it when it has the focus.
        s.call("(files-focus) (files-select! 0)");
        s.key("down");
        assert_eq!(s.eval_to_string("*files-sel*").unwrap(), "1");

        // Its edge drags; its icon hides it, and the editor takes the width.
        let f = app::rect(app::FILES).unwrap();
        assert_eq!(app::divider_at((f.x + f.w) as f64, 100.0), Some(app::Divider::Files));
        app::drag_divider(app::Divider::Files, 300.0, 100.0);
        assert_eq!(app::rect(app::EDITOR).unwrap().x, 300);
        s.call("(toggle-files)");
        assert!(app::rect(app::FILES).is_none());
        assert_eq!(app::rect(app::EDITOR).unwrap().x, 0);
        s.call("(toggle-files)");
        let mut fb = crate::framebuffer::Framebuffer::new(1000, 700);
        app::draw(&mut fb);

        // The root moves: to exactly the folder named, not its checkout.
        s.call("(files-set-root \"src\")");
        assert_eq!(s.eval_to_string("*files-root*").unwrap(), format!("\"{root}/src\""), "relative to the old root");
        assert_eq!(rows(&mut s), vec!["▾ src", "▸ deep", "b.scm"]);
        // C-x C-f starts there, and a relative path is under it.
        assert_eq!(s.eval_to_string("(resolve-path \"deep/c.scm\")").unwrap(), format!("\"{root}/src/deep/c.scm\""));
        assert_eq!(s.eval_to_string("(file-entries \"\" \"\")").unwrap(), "(\"b.scm\" \"deep/\")");
        s.call("(find-file)");
        assert_eq!(s.eval_to_string("(%edit :text)").unwrap(), format!("\"{root}/src/\""));
        s.call("(mini-dismiss)");
        // Up a level, and back down at the selected folder.
        s.call("(files-root-up)");
        assert_eq!(s.eval_to_string("*files-root*").unwrap(), format!("\"{root}\""));
        s.call("(files-select! 1) (files-root-here)");
        assert_eq!(s.eval_to_string("*files-root*").unwrap(), format!("\"{root}/src\""));
        // Not a directory: the root stays.
        s.call("(files-set-root \"b.scm\")");
        assert_eq!(s.eval_to_string("*files-root*").unwrap(), format!("\"{root}/src\""));
        // A directory that is not there: asked, n leaves it alone, y makes
        // it and the ones above it.
        s.call("(files-set-root \"new/deeper\")");
        assert!(s.eval_to_string("(%edit :prompt)").unwrap().contains("create it? (y/n)"));
        s.call("((%edit :on-submit) \"n\")");
        assert!(!dir.join("src/new").exists());
        assert_eq!(s.eval_to_string("*files-root*").unwrap(), format!("\"{root}/src\""));
        s.call("(files-set-root \"new/deeper\") ((%edit :on-submit) \"y\")");
        assert!(dir.join("src/new/deeper").is_dir());
        assert_eq!(s.eval_to_string("*files-root*").unwrap(), format!("\"{root}/src/new/deeper\""));
        // l opens the selected file and runs it in its image: a Scheme file,
        // the editor's own (2026-12-14, the tree's "load into the image").
        let loaded = dir.join("src/new/deeper/loaded.scm");
        std::fs::write(&loaded, "(define files-loaded-it 42)\n").unwrap();
        s.call("(files-refresh)");
        s.call(&format!("(files-reveal \"{}\")", std::fs::canonicalize(&loaded).unwrap().to_string_lossy()));
        s.call("(files-focus)");
        s.key("l");
        assert!(s.settle(10.0), "the file ran");
        assert_eq!(s.eval_to_string("(buffer-name (%editor-active-buffer 1))").unwrap(), "\"loaded.scm\"", "opened");
        assert_eq!(s.eval_to_string("files-loaded-it").unwrap(), "42", "and run in the image");
        assert!(s.eval_to_string("(%item-labels (hash-table-ref *menus* :files))").unwrap().contains("load into the image"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Opening a file from the tree leaves the tree where it was scrolled:
    /// the tree follows the buffer on screen by laying itself out again,
    /// and that began from the top, so the row just clicked jumped to the
    /// bottom of the column (Kevin, 2026-12-01).
    #[test]
    fn opening_a_file_from_the_tree_does_not_scroll_it() {
        let git = |dir: &std::path::Path, args: &[&str]| {
            std::process::Command::new("git").arg("-C").arg(dir).args(args).output().is_ok_and(|o| o.status.success())
        };
        let dir = std::env::temp_dir().join(format!("edit-files-scroll-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..120 {
            std::fs::write(dir.join(format!("f{i:03}.scm")), "(f)\n").unwrap();
        }
        if !git(&dir, &["init", "-q"]) {
            eprintln!("git is not on the PATH: skipped");
            return;
        }
        let root = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[format!("{root}/f000.scm")]).expect("boot");
        // A frame, so the tree knows how many rows it shows.
        let mut fb = crate::framebuffer::Framebuffer::new(1000, 700);
        app::draw(&mut fb);
        let top = |s: &mut Session| s.eval_to_string("(%pane-scroll 4 0)").unwrap();
        // Scrolled 20 rows down, a file five rows below the top is opened.
        s.call("(%pane-scroll 4 20)");
        assert_eq!(top(&mut s), "20");
        s.call("(files-select! 25) (files-activate)");
        assert_eq!(s.eval_to_string("(buffer-path (%editor-active-buffer 1))").unwrap(), format!("\"{root}/f024.scm\""));
        assert_eq!(top(&mut s), "20", "the tree stays where it was");
        // A folder opened or closed lays the tree out again too.
        s.call("(files-refresh)");
        assert_eq!(top(&mut s), "20", "and through a refresh");
        // A file out of sight is still brought into it.
        s.call(&format!("(files-reveal \"{root}/f110.scm\")"));
        assert_ne!(top(&mut s), "20", "a row out of sight is scrolled to");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file the tree lists that changes on disk is drawn in the warning
    /// ink until it is loaded into the editor; a file a buffer has open
    /// follows its file and is never marked, nor is one the editor saves
    /// (Kevin, 2026-12-10).
    #[test]
    fn the_tree_marks_a_file_changed_on_disk_until_it_is_opened() {
        let git = |dir: &std::path::Path, args: &[&str]| {
            std::process::Command::new("git").arg("-C").arg(dir).args(args).output().is_ok_and(|o| o.status.success())
        };
        let dir = std::env::temp_dir().join(format!("edit-files-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for f in ["a.scm", "b.scm", "sub/c.scm"] {
            std::fs::write(dir.join(f), "(f)\n").unwrap();
        }
        if !git(&dir, &["init", "-q"]) {
            eprintln!("git is not on the PATH: skipped");
            return;
        }
        let root = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[format!("{root}/a.scm")]).expect("boot");
        // Rows: the root, sub, a.scm, b.scm. a.scm is open and selected.
        // Each row's ink, with the selection on the root, out of the way:
        // the tree follows the buffer on screen.
        let style = |s: &mut Session, i: usize| {
            s.call("(files-select! 0)");
            s.eval_to_string(&format!("(%pane-row-style 4 {i})")).unwrap()
        };
        let changed_on_disk = |s: &mut Session, f: &str, text: &str| {
            std::fs::write(dir.join(f), text).unwrap();
            crate::watch::scan();
            s.poll();
        };
        assert_eq!(style(&mut s, 3), "\"normal\"");

        changed_on_disk(&mut s, "b.scm", "(b)\n");
        assert_eq!(style(&mut s, 3), "\"warning\"", "changed on disk, not open");
        // Selected it is the selection; off it again, still marked.
        s.call("(files-select! 3)");
        assert_eq!(s.eval_to_string("(%pane-row-style 4 3)").unwrap(), "\"accent\"");
        assert_eq!(style(&mut s, 3), "\"warning\"");

        // The open file follows its file and is not marked; nor is a save.
        changed_on_disk(&mut s, "a.scm", "(a)\n");
        assert_eq!(crate::editorpane::text(app::EDITOR), "(a)\n");
        assert_eq!(style(&mut s, 2), "\"normal\"", "an open buffer reloads it");
        s.call("(focus-scene-editor) (%editor-replace 1 0 0 0 0 \"x\") (save-buffer)");
        crate::watch::scan();
        s.poll();
        assert_eq!(std::fs::read_to_string(dir.join("a.scm")).unwrap(), "x(a)\n");
        assert_eq!(style(&mut s, 2), "\"normal\"", "the editor's own save");

        // A change inside a closed folder shows when it opens.
        changed_on_disk(&mut s, "sub/c.scm", "(c)\n");
        s.call("(files-select! 1) (files-expand)");
        assert_eq!(style(&mut s, 2), "\"warning\"", "sub/c.scm, listed since the tree began");

        // Opened, it is the editor's: the mark goes.
        s.call("(files-select! 4) (files-activate)");
        assert_eq!(s.eval_to_string("(buffer-path (%editor-active-buffer 1))").unwrap(), format!("\"{root}/b.scm\""));
        assert_eq!(style(&mut s, 4), "\"normal\"", "loaded into the editor");
        assert_eq!(style(&mut s, 2), "\"warning\"", "the other stays marked");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// C-g clears the echo area — a long error off the strip — in the
    /// editor and at the REPL; the echo stops short of the strip's icons;
    /// the agent's menu copies as well as pastes, in the shared shell the
    /// modeler takes too (Kevin, 2026-12-12).
    #[test]
    fn c_g_clears_the_echo_and_the_echo_keeps_off_the_icons() {
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        let echo = || crate::textpane::lines(app::MINIBUFFER).last().map(|(_, l)| l.clone()).unwrap_or_default();
        s.call("(focus-scene-editor) (echo \"error: a long message that goes on and on\")");
        assert!(echo().starts_with("error:"));
        s.key("C-g");
        assert_eq!(echo(), "", "C-g in the editor");
        s.call("(repl) (echo \"error: again\")");
        s.key("C-g");
        assert_eq!(echo(), "", "C-g at the REPL");
        // A prompt in the minibuffer is abandoned, and says so.
        s.call("(read-minibuffer \"Name: \" (lambda (a) a))");
        s.key("C-g");
        assert_eq!(echo(), "Quit");

        let mini = app::rect(app::MINIBUFFER).unwrap();
        let mut fb = crate::framebuffer::Framebuffer::new(1000, 700);
        app::draw(&mut fb);
        let first = app::icon_rects().iter().map(|(_, r)| r.x).min().unwrap();
        assert!(mini.x + mini.w < first, "the echo ({mini:?}) stops before the first icon at {first}");
        assert!(mini.w > 500, "and keeps the rest of the strip: {mini:?}");

        let labels = s.eval_to_string("(%item-labels (hash-table-ref *menus* :agent))").unwrap();
        assert!(labels.contains("Copy") && labels.contains("Paste"), "{labels}");
        assert_eq!(s.eval_to_string("(procedure? agent-copy)").unwrap(), "#t");
    }

    /// The tree follows the disk (Kevin, 2026-12-12): a file or folder made
    /// in an open folder shows with no refresh, in the NEW ink until it is
    /// opened; a closed folder with a file made or changed under it is in
    /// the warning ink until it is opened; a file removed goes.
    #[test]
    fn the_tree_shows_what_is_made_on_disk_and_marks_closed_folders() {
        let git = |dir: &std::path::Path, args: &[&str]| {
            std::process::Command::new("git").arg("-C").arg(dir).args(args).output().is_ok_and(|o| o.status.success())
        };
        let dir = std::env::temp_dir().join(format!("edit-files-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub/deeper")).unwrap();
        for f in ["a.scm", "sub/c.scm", "sub/deeper/d.scm"] {
            std::fs::write(dir.join(f), "(f)\n").unwrap();
        }
        if !git(&dir, &["init", "-q"]) {
            eprintln!("git is not on the PATH: skipped");
            return;
        }
        let root = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[format!("{root}/a.scm")]).expect("boot");
        let rows = |s: &mut Session| -> Vec<(String, String)> {
            s.call("(files-select! 0)");
            let n: usize = s.eval_to_string("(%pane-row-count 4)").unwrap().parse().unwrap();
            (1..n)
                .map(|i| {
                    let t = s.eval_to_string(&format!("(%pane-row-text 4 {i})")).unwrap();
                    let name = t.trim_matches('"').replace(app::is_icon_mark, "").split_whitespace().collect::<Vec<_>>().join(" ");
                    (name, s.eval_to_string(&format!("(%pane-row-style 4 {i})")).unwrap().trim_matches('"').to_string())
                })
                .collect()
        };
        let row = |s: &mut Session, name: &str| rows(s).into_iter().find(|(n, _)| n == name).map(|(_, st)| st);
        let tick = |s: &mut Session| {
            crate::watch::scan();
            s.poll();
        };
        assert_eq!(row(&mut s, "▸ sub").as_deref(), Some("normal"));
        assert_eq!(row(&mut s, "a.scm").as_deref(), Some("normal"));

        // Made at the root, which is open: listed at once, and new.
        std::fs::write(dir.join("b.scm"), "(b)\n").unwrap();
        std::fs::create_dir(dir.join("fresh")).unwrap();
        tick(&mut s);
        assert_eq!(row(&mut s, "b.scm").as_deref(), Some("new"), "{:?}", rows(&mut s));
        assert_eq!(row(&mut s, "▸ fresh").as_deref(), Some("new"), "{:?}", rows(&mut s));

        // Made two levels down a closed folder: the folder is marked.
        std::fs::write(dir.join("sub/deeper/e.scm"), "(e)\n").unwrap();
        tick(&mut s);
        assert_eq!(row(&mut s, "▸ sub").as_deref(), Some("warning"), "{:?}", rows(&mut s));
        // Opened, the folder is unmarked; its new file shows new inside.
        s.call(&format!("(files-reveal \"{root}/sub/deeper/d.scm\")"));
        assert_eq!(row(&mut s, "▾ sub").as_deref(), Some("normal"), "{:?}", rows(&mut s));
        assert_eq!(row(&mut s, "e.scm").as_deref(), Some("new"), "{:?}", rows(&mut s));
        assert_eq!(row(&mut s, "d.scm").as_deref(), Some("normal"));
        // A change, not a new file, marks a closed folder too.
        s.call("(files-collapse-all)");
        tick(&mut s);
        assert_eq!(row(&mut s, "▸ sub").as_deref(), Some("normal"), "closing it is not a change: {:?}", rows(&mut s));
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("sub/c.scm"), "(c changed)\n").unwrap();
        tick(&mut s);
        assert_eq!(row(&mut s, "▸ sub").as_deref(), Some("warning"), "{:?}", rows(&mut s));

        // Opening the new file takes its mark; a file removed goes.
        s.call(&format!("(open-path \"{root}/b.scm\")"));
        assert_eq!(row(&mut s, "b.scm").as_deref(), Some("normal"), "{:?}", rows(&mut s));
        std::fs::remove_dir(dir.join("fresh")).unwrap();
        tick(&mut s);
        assert_eq!(row(&mut s, "▸ fresh"), None, "{:?}", rows(&mut s));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The delete key in the tree deletes the selected file from the disk,
    /// and only once the prompt is answered y; a folder and the root are
    /// refused (Kevin, 2026-12-01).
    #[test]
    fn delete_in_the_tree_deletes_a_file_once_confirmed() {
        let git = |dir: &std::path::Path, args: &[&str]| {
            std::process::Command::new("git").arg("-C").arg(dir).args(args).output().is_ok_and(|o| o.status.success())
        };
        let dir = std::env::temp_dir().join(format!("edit-files-delete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for f in ["a.scm", "b.scm", "c.scm", "sub/d.scm"] {
            std::fs::write(dir.join(f), "(f)\n").unwrap();
        }
        if !git(&dir, &["init", "-q"]) {
            eprintln!("git is not on the PATH: skipped");
            return;
        }
        let root = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[format!("{root}/a.scm")]).expect("boot");
        let selected = |s: &mut Session| s.eval_to_string("(files-selected)").unwrap();
        let answer = |s: &mut Session, key: &str, ans: &str| {
            s.key(key);
            assert_eq!(app::typing(), Some(app::MINIBUFFER), "{key} asks first");
            s.text(ans);
            s.key("return");
        };
        // Rows: the root, sub, a.scm, b.scm, c.scm.
        s.call("(files-focus) (files-select! 3)");
        assert_eq!(selected(&mut s), format!("\"{root}/b.scm\""));
        // n: nothing happens.
        answer(&mut s, "delete", "n");
        assert!(dir.join("b.scm").exists(), "answered n, the file stays");
        // y: gone from the disk and from the tree. The Mac's delete key too.
        s.call("(files-focus)");
        answer(&mut s, "backspace", "y");
        assert!(!dir.join("b.scm").exists(), "answered y, the file is deleted");
        assert_eq!(s.eval_to_string("(%pane-row-count 4)").unwrap(), "4", "and its row is gone");
        assert_eq!(selected(&mut s), format!("\"{root}/c.scm\""), "the selection is the row that took its place");
        // A folder, and the root, are not deleted and nothing is asked.
        for row in [1, 0] {
            s.call(&format!("(files-focus) (files-select! {row})"));
            s.key("delete");
            assert_ne!(app::typing(), Some(app::MINIBUFFER), "row {row}: no prompt");
        }
        assert!(dir.join("sub/d.scm").exists() && dir.join("a.scm").exists());
        // The menu has it.
        assert!(s.eval_to_string("(%item-labels (hash-table-ref *menus* :files))").unwrap().contains("delete file"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// TAB at the REPL inside a string completes a file's name, as in a
    /// buffer (04-minibuffer's in-string?): (load "…/exa<TAB> descends into
    /// examples/, and a second TAB takes its one file (Kevin, 2026-11-23).
    #[test]
    fn tab_in_a_string_at_the_repl_completes_a_file() {
        let dir = std::env::temp_dir().join(format!("edit-repl-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("examples")).unwrap();
        std::fs::write(dir.join("examples/ball.scm"), "").unwrap();
        crate::app::resize(800, 600, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        s.call("(repl-focus)");
        s.text(&format!("(load \"{}/exa", dir.display()));
        s.key("tab");
        assert_eq!(s.eval_to_string("(%edit :text)").unwrap(), format!("\"(load \\\"{}/examples/\"", dir.display()));
        s.key("tab");
        assert_eq!(s.eval_to_string("(%edit :text)").unwrap(), format!("\"(load \\\"{}/examples/ball.scm\"", dir.display()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pane's right-click menu WORKS over that pane: a click on an item
    /// runs it. Over the terminal, the file tree and the REPL the pane's own
    /// click handler took the click first, so the menu popped up and its
    /// items did nothing (Kevin, 2026-11-13).
    #[test]
    fn a_pane_menu_runs_its_items_over_the_pane() {
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        // Post a pane's menu with a quick right-click inside it, then click
        // its first row.
        let run_first_item = |s: &mut Session, id: u32, down: f64| -> bool {
            let r = app::rect(id).unwrap();
            let (x, y) = (r.x as f64 + 30.0, r.y as f64 + down);
            s.menu_press(x, y, false);
            s.menu_release(x, y);
            if s.eval_to_string("(menu-open?)").unwrap() != "#t" {
                return false;
            }
            for py in (0..700).step_by(3) {
                for px in (0..1000).step_by(10) {
                    let (px, py) = (px as f64, py as f64);
                    if s.eval_to_string(&format!("(%overlay-hit {px} {py})")).unwrap() == "0" {
                        s.click(px, py, false, false);
                        return s.eval_to_string("(menu-open?)").unwrap() == "#f";
                    }
                }
            }
            false
        };
        // The terminal's first item is "back to the editor". The panel made
        // tall, so a press near its top posts the menu DOWNWARD, over the
        // terminal itself — where the terminal's click handler took the click.
        s.call(r#"(term-open "/bin/sh")"#);
        let mid = { let e = app::rect(app::EDITOR).unwrap(); e.x as f64 + e.w as f64 / 2.0 };
        app::drag_divider(app::Divider::Panel, mid, 60.0);
        assert_eq!(app::typing(), Some(app::TRANSCRIPT));
        assert!(run_first_item(&mut s, app::TRANSCRIPT, 20.0), "the terminal's menu took the click");
        assert_eq!(app::typing(), Some(app::EDITOR), "and its item ran");
        s.call("(term-close)");
        // The REPL's first item is also "back to the editor".
        s.call("(repl)");
        assert_eq!(app::typing(), Some(app::TRANSCRIPT));
        assert!(run_first_item(&mut s, app::TRANSCRIPT, 20.0), "the REPL's menu took the click");
        assert_eq!(app::typing(), Some(app::EDITOR));
        // The file tree's first item opens the row the right-press selected:
        // a folder, which expands.
        s.call("(files-open-root \".\")");
        let before = s.eval_to_string("(%pane-row-count 4)").unwrap();
        // A right-press selects the row under it: two rows down, a folder.
        assert!(run_first_item(&mut s, app::FILES, 50.0), "the tree's menu took the click");
        assert_ne!(s.eval_to_string("(%pane-row-count 4)").unwrap(), before, "and its item ran");
    }

    /// Copy and paste at the REPL and in the terminal: a drag selects, Cmd-C
    /// copies the selection, Cmd-V pastes — into the REPL lines intact and
    /// nothing run until RET, into the terminal as the program asked. (The
    /// clipboard is a stand-in here, not the system's.)
    #[test]
    fn copy_and_paste_at_the_repl_and_in_the_terminal() {
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        s.call("(define clip #f) (set! %set-clipboard (lambda (t) (set! clip t))) (set! %clipboard (lambda () clip))");
        let typed = |s: &mut Session, line: &str| {
            for c in line.chars() {
                s.text(&c.to_string());
            }
            s.key("return");
        };
        let draw = || {
            let mut fb = crate::framebuffer::Framebuffer::new(1000, 700);
            app::draw(&mut fb);
        };

        // The REPL: an answer in the transcript, selected with the mouse.
        s.call("(repl)");
        typed(&mut s, "(* 6 7)");
        draw();
        let rows = crate::textpane::laid_rows(app::TRANSCRIPT);
        let (y, _) = rows.iter().find(|(_, t)| t == "=> 42").expect("the answer is on screen").clone();
        let x0 = app::rect(app::TRANSCRIPT).unwrap().x as f64;
        assert_eq!(app::begin_select(x0 + 9.0, y as f64 + 2.0), Some(app::TRANSCRIPT));
        app::extend_select(app::TRANSCRIPT, x0 + 400.0, y as f64 + 2.0);
        s.key("s-c");
        assert_eq!(s.eval_to_string("clip").unwrap(), "\"=> 42\"", "Cmd-C copied the selection");

        // A multi-line paste waits as pending source; RET runs the form.
        s.call(r#"(set! clip "(+ 1\n 2)")"#);
        s.key("s-v");
        assert_eq!(s.eval_to_string("*repl-pending*").unwrap(), "\"(+ 1\\n\"", "the first line waits");
        s.key("return");
        let t: Vec<String> = crate::textpane::lines(app::TRANSCRIPT).into_iter().map(|(_, l)| l).collect();
        assert!(t.iter().any(|l| l == "=> 3"), "RET ran the pasted form: {t:?}");

        // The terminal: a line of output selected and copied; a command
        // pasted in and run.
        s.call(r#"(term-open "/bin/sh")"#);
        s.call(r#"(set! clip "echo pasted-$((6*7))")"#);
        s.key("s-v");
        s.key("return");
        let wait = |want: &str| {
            let t0 = std::time::Instant::now();
            while t0.elapsed() < std::time::Duration::from_secs(10) {
                if let Some(i) = crate::termpane::screen_text(app::TRANSCRIPT).iter().position(|l| l == want) {
                    return Some(i);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            None
        };
        let row = wait("pasted-42").expect("the pasted command ran");
        draw();
        let r = app::rect(app::TRANSCRIPT).unwrap();
        let row_h = (crate::textpane::font_px() * crate::editorpane::LEADING).round() as f64;
        let y = r.y as f64 + 6.0 + row as f64 * row_h + row_h / 2.0;
        assert_eq!(app::begin_select(r.x as f64 + 6.0 + 1.0, y), Some(app::TRANSCRIPT));
        app::extend_select(app::TRANSCRIPT, r.x as f64 + 6.0 + 9.0 * crate::text::mono_metrics(crate::textpane::font_px()).0 as f64 + 1.0, y);
        s.key("s-c");
        assert_eq!(s.eval_to_string("clip").unwrap(), "\"pasted-42\"", "Cmd-C copied the terminal's selection");
        s.call("(term-close)");
    }

    /// Search and replace (Kevin, 2026-11-14): C-s finds from the cursor and
    /// wraps; M-% steps through the matches — y replaces, n skips, . replaces
    /// and stops, ! does the rest at once, q quits; replace-all does them all.
    #[test]
    fn search_and_replace_step_through_or_all() {
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        let set = |s: &mut Session, text: &str| {
            s.call(&format!("(%editor-set-text 1 {}) (%editor-goto-line 1 0)", lit(text)));
        };
        let text = |_: &mut Session| crate::editorpane::text(app::EDITOR);
        let typed = |s: &mut Session, line: &str| {
            for c in line.chars() {
                s.text(&c.to_string());
            }
            s.key("return");
        };
        s.call("(focus-scene-editor)");
        set(&mut s, "alpha beta\ngamma Beta\nbeta");

        // C-s: the first match from the cursor; then single keys — n next,
        // p previous — and the prompt names them.
        let cur = || crate::editorpane::cursor(app::EDITOR);
        let mini = || crate::textpane::lines(app::MINIBUFFER).last().map(|(_, l)| l.clone()).unwrap_or_default();
        s.key("C-s");
        typed(&mut s, "beta");
        assert_eq!(cur(), (0, 10), "first beta selected, cursor at its end");
        // (previous is [N] in vi's normal mode, [p] otherwise)
        for k in ["[n] next", "] previous", "[r] replace", "[a] replace all", "[q] done"] {
            assert!(mini().contains(k), "the prompt names {k}: {}", mini());
        }
        s.text("n");
        assert_eq!(cur(), (1, 10), "n: the next; no capital, so Beta matches");
        s.text("n");
        s.text("n");
        assert_eq!(cur(), (0, 10), "wrapped to the top");
        assert!(mini().starts_with("Wrapped"), "{}", mini());
        s.text("p");
        assert_eq!(cur(), (2, 4), "p: back round to the last");
        // q leaves the keys: n is the editor's own again.
        s.text("q");
        assert_eq!(s.eval_to_string("(if *search-mode* 1 0)").unwrap(), "0", "q ended the search's keys");
        set(&mut s, "alpha beta\ngamma Beta\nbeta");
        // Any other key ends the search and does its own thing.
        s.key("C-s");
        typed(&mut s, "");
        assert_eq!(s.eval_to_string("(if *search-mode* 1 0)").unwrap(), "1", "an empty answer is the last search");
        s.text("Z");
        assert_eq!(s.eval_to_string("(if *search-mode* 1 0)").unwrap(), "0");
        // r replaces what was searched for, one by one from the match on
        // screen; a replaces them all.
        set(&mut s, "alpha beta\ngamma Beta\nbeta");
        s.key("C-s");
        typed(&mut s, "");
        s.text("n");
        s.text("r");
        typed(&mut s, "Q");
        s.text("y");
        s.text("q");
        assert_eq!(crate::editorpane::text(app::EDITOR), "alpha beta\ngamma Q\nbeta", "r replaced from the match on screen");
        s.key("C-s");
        typed(&mut s, "");
        s.text("a");
        typed(&mut s, "W");
        assert_eq!(crate::editorpane::text(app::EDITOR), "alpha W\ngamma Q\nW", "a replaced every one");
        s.call("(%editor-undo 1)");
        assert_eq!(crate::editorpane::text(app::EDITOR), "alpha beta\ngamma Q\nbeta", "in one undo step");
        set(&mut s, "alpha beta\ngamma Beta\nbeta");

        // M-%: y, n, then . stops.
        s.call("(%editor-goto-line 1 0)");
        s.key("M-S-5");
        typed(&mut s, "beta");
        typed(&mut s, "B");
        let prompt = crate::textpane::lines(app::MINIBUFFER).last().map(|(_, l)| l.clone()).unwrap_or_default();
        assert!(prompt.contains("[y] replace") && prompt.contains("[q] quit") && prompt.contains("[?] menu"), "the prompt lists the keys: {prompt}");
        s.text("?");
        assert_eq!(s.eval_to_string("(menu-open?)").unwrap(), "#t", "? opens the answers as a menu");
        s.key("down");
        s.key("down");
        s.key("down");
        s.key("down");
        s.key("return");
        assert_eq!(s.eval_to_string("*query*").unwrap(), "#f", "the menu's Quit quits");
        s.call("(%editor-goto-line 1 0)");
        // Again: an empty answer is the last one, shown in the prompt.
        s.key("M-S-5");
        typed(&mut s, "");
        typed(&mut s, "");
        s.text("y");
        s.text("n");
        s.text(".");
        assert_eq!(text(&mut s), "alpha B\ngamma Beta\nB");
        assert_eq!(s.eval_to_string("*query*").unwrap(), "#f", "the run ended");

        // ! from the middle: this one, the rest, and round to the start.
        set(&mut s, "x x\nx x");
        s.call("(%editor-goto-line 1 1)"); // line 1, so the run wraps
        s.key("M-S-5");
        typed(&mut s, "x");
        typed(&mut s, "yy");
        s.text("n");
        s.text("a");
        assert_eq!(text(&mut s), "yy yy\nx yy", "skipped the first, ! did the rest round the end");
        s.call("(%editor-undo 1)");
        assert_eq!(text(&mut s), "x x\nx x", "! was one undo step");

        // q quits; so does Escape.
        s.key("M-S-5");
        typed(&mut s, "x");
        typed(&mut s, "z");
        s.text("q");
        assert_eq!(s.eval_to_string("*query*").unwrap(), "#f");
        s.key("M-S-5");
        typed(&mut s, "x");
        typed(&mut s, "z");
        assert!(s.escape());
        assert_eq!(s.eval_to_string("*query*").unwrap(), "#f");
        assert_eq!(text(&mut s), "x x\nx x", "quitting replaced nothing");

        // replace-all: the whole buffer, one step.
        s.call("(replace-all)");
        typed(&mut s, "x");
        typed(&mut s, "w");
        assert_eq!(text(&mut s), "w w\nw w");
    }

    /// vi's normal mode: / and ? open the same search, n and N repeat it,
    /// and :s / :%s substitute — c stepping through as M-% does.
    #[test]
    fn vi_slash_search_and_substitute() {
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        s.call("(focus-scene-editor) (%editor-set-vi 1 1)");
        let set = |s: &mut Session, text: &str| {
            s.call(&format!("(%editor-set-text 1 {}) (%editor-goto-line 1 0)", lit(text)));
        };
        let typed = |s: &mut Session, line: &str| {
            for c in line.chars() {
                s.text(&c.to_string());
            }
            s.key("return");
        };
        let cur = || crate::editorpane::cursor(app::EDITOR);
        let text = || crate::editorpane::text(app::EDITOR);
        set(&mut s, "one two\ntwo three\ntwo");
        assert_eq!(s.eval_to_string("(%editor-vi-mode 1)").unwrap(), "\"NORMAL\"");

        s.text("/");
        assert_eq!(app::typing(), Some(app::MINIBUFFER), "/ opens the search prompt");
        typed(&mut s, "two");
        assert_eq!(cur(), (0, 7));
        s.text("n");
        assert_eq!(cur(), (1, 3), "n: the next");
        s.text("N");
        assert_eq!(cur(), (0, 7), "N: the previous");
        s.text("q");
        s.text("n");
        assert_eq!(cur(), (1, 3), "n after the search ended still repeats it, as vi's does");
        s.text("q");
        s.text("?");
        typed(&mut s, "");
        assert_eq!(cur(), (0, 7), "?: backward, an empty answer the last search");
        s.text("q");
        // An armed prefix takes its key before vi does: the n of M-g n.
        s.call("(define *got* #f) (bind-key \"C-c y n\" (lambda () (set! *got* #t) #t))");
        s.key("C-c");
        s.text("y");
        s.text("n");
        assert_eq!(s.eval_to_string("*got*").unwrap(), "#t", "the prefix's binding ran");
        assert_eq!(cur(), (0, 7), "and the search did not step");

        // :s on this line, :%s on all of them.
        let ex = |s: &mut Session, cmd: &str| s.call(&format!("(editor-ex-command {})", lit(cmd)));
        s.call("(%editor-goto-line 1 1)");
        ex(&mut s, ":s/two/2/");
        assert_eq!(text(), "one two\n2 three\ntwo", ":s is this line only");
        ex(&mut s, ":%s/two/II/g");
        assert_eq!(text(), "one II\n2 three\nII", ":%s is the whole buffer");
        ex(&mut s, ":%s#II#x#c");
        assert_eq!(s.eval_to_string("(if *query* 1 0)").unwrap(), "1", "c steps through, any delimiter");
        s.text("y");
        s.text("n");
        assert_eq!(text(), "one x\n2 three\nII");
        assert_eq!(s.eval_to_string("(if *query* 1 0)").unwrap(), "0");
    }

    /// A file another program changes while it is open: the buffer follows
    /// it when it has no edits of its own, keeping its line, and is left
    /// alone, with a word in the echo area, when it has.
    #[test]
    fn a_file_changed_on_disk_reloads_its_clean_buffer() {
        app::resize(1000, 700, 1.0);
        let dir = std::env::temp_dir().join(format!("edit-disk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.txt");
        std::fs::write(&f, "one\ntwo\nthree\n").unwrap();
        let f = std::fs::canonicalize(&f).unwrap().to_string_lossy().into_owned();
        let mut s = Session::boot(None, std::slice::from_ref(&f)).expect("boot");
        s.call("(focus-scene-editor) (%editor-goto-line 1 1)");
        let mini = || crate::textpane::lines(app::MINIBUFFER).last().map(|(_, l)| l.clone()).unwrap_or_default();
        // What the watch thread does each second, and the wake it asks for.
        let changed_on_disk = |s: &mut Session, text: &str| {
            std::fs::write(&f, text).unwrap();
            crate::watch::scan();
            s.poll();
        };

        changed_on_disk(&mut s, "one\ntwo\nthree\nfour\n");
        assert_eq!(crate::editorpane::text(app::EDITOR), "one\ntwo\nthree\nfour\n", "a clean buffer follows its file");
        assert_eq!(s.eval_to_string("(%editor-dirty? 1)").unwrap(), "0", "and is the file, not an edit");
        assert_eq!(crate::editorpane::cursor(app::EDITOR).0, 1, "the cursor kept its line");
        assert!(mini().contains("reloaded a.txt"), "{}", mini());

        s.call("(%editor-replace 1 0 0 0 0 \"mine \")");
        let mine = crate::editorpane::text(app::EDITOR);
        changed_on_disk(&mut s, "theirs\n");
        assert_eq!(crate::editorpane::text(app::EDITOR), mine, "unsaved work is not overwritten");
        assert!(mini().contains("has unsaved edits"), "{}", mini());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// vi's ':' opens the minibuffer; :q refuses over unsaved changes and :q!
    /// does not; :w, :wq, :N, :bn, :e!; anything else is an M-x command.
    #[test]
    fn vi_colon_commands() {
        app::resize(1000, 700, 1.0);
        let dir = std::env::temp_dir().join(format!("edit-ex-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.txt");
        std::fs::write(&f, "one\ntwo\nthree\n").unwrap();
        let f = std::fs::canonicalize(&f).unwrap().to_string_lossy().into_owned();
        let mut s = Session::boot(None, std::slice::from_ref(&f)).expect("boot");
        s.call("(define quits 0) (set! *ex-quit* (lambda () (set! quits (+ quits 1))))");
        s.call("(focus-scene-editor) (%editor-set-vi 1 1)");
        let ex = |s: &mut Session, line: &str| {
            s.text(":");
            assert_eq!(app::typing(), Some(app::MINIBUFFER), ": opens the minibuffer");
            for c in line.chars() {
                s.text(&c.to_string());
            }
            s.key("return");
        };
        let quits = |s: &mut Session| s.eval_to_string("quits").unwrap();
        let mini = || crate::textpane::lines(app::MINIBUFFER).last().map(|(_, l)| l.clone()).unwrap_or_default();

        ex(&mut s, "3");
        assert_eq!(crate::editorpane::cursor(app::EDITOR).0, 2, ":3 goes to line 3");
        ex(&mut s, "q");
        assert_eq!(quits(&mut s), "1", ":q quits a clean buffer");

        // An edit, as typing makes one (set-text is a load: it stays clean).
        s.call("(%editor-replace 1 0 0 0 0 \"changed \")");
        assert_eq!(s.eval_to_string("(%editor-dirty? 1)").unwrap(), "1");
        ex(&mut s, "q");
        assert_eq!(quits(&mut s), "1", ":q refuses over unsaved changes");
        assert!(mini().contains(":q! quits anyway"), "{}", mini());
        ex(&mut s, "q!");
        assert_eq!(quits(&mut s), "2", ":q! quits anyway");

        ex(&mut s, "e!");
        assert_eq!(crate::editorpane::text(app::EDITOR), "one\ntwo\nthree\n", ":e! reverts to the file");
        s.call("(%editor-replace 1 0 0 0 3 \"saved\")");
        ex(&mut s, "wq");
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "saved\ntwo\nthree\n", ":wq writes");
        assert_eq!(quits(&mut s), "3", "and quits");

        // :help — one markdown page: vi's keys, the search in both styles,
        // the replace, the ':' commands, then every key binding.
        ex(&mut s, "help");
        let md = s.eval_to_string("(vi-help-markdown)").unwrap();
        for want in ["## vi: normal mode", "## Search", "| search forward | `C-s` `Cmd-F` | `/` |", "## Replace", ":%s/old/new/c", ":q!"] {
            assert!(md.contains(want), "help has {want}");
        }
        assert!(s.eval_to_string("(buffer-name (%editor-active-buffer 1))").unwrap().contains("*help*"), "it opened");
        // ZZ writes and quits; ZQ quits without writing.
        s.call("(visit-buffer (buffer-by-name \"a.txt\"))");
        s.call("(%editor-replace 1 0 0 0 5 \"zz\")");
        s.text("Z");
        s.text("Z");
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "zz\ntwo\nthree\n", "ZZ writes");
        assert_eq!(quits(&mut s), "4", "and quits");
        s.call("(%editor-replace 1 0 0 0 2 \"lost\")");
        s.text("Z");
        s.text("Q");
        assert_eq!(quits(&mut s), "5", "ZQ quits over the change");
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "zz\ntwo\nthree\n", "without writing it");
        ex(&mut s, "define ex-ran 42");
        assert_eq!(s.eval_to_string("ex-ran").unwrap(), "42", "anything else is an M-x command");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The search is incremental: each character typed moves the match, a
    /// miss says Failing, C-s at the prompt steps on, RET keeps the match
    /// and turns on the single keys, C-g goes back where it began.
    #[test]
    fn search_follows_the_typing() {
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        s.call("(focus-scene-editor) (%editor-set-text 1 \"cat car\\ncart\") (%editor-goto-line 1 0)");
        let cur = || crate::editorpane::cursor(app::EDITOR);
        let prompt = |s: &mut Session| s.eval_to_string("(%edit :prompt)").unwrap();

        s.key("C-s");
        s.text("c");
        assert_eq!(cur(), (0, 1), "c: the first c");
        s.text("a");
        s.text("r");
        assert_eq!(cur(), (0, 7), "car: the cursor followed the typing to the first car");
        s.text("t");
        assert_eq!(cur(), (1, 4), "cart: on to the next line");
        s.text("x");
        assert!(prompt(&mut s).starts_with("\"Failing"), "a miss says so: {}", prompt(&mut s));
        s.key("backspace");
        assert!(!prompt(&mut s).starts_with("\"Failing"), "{}", prompt(&mut s));
        s.key("C-g");
        assert_eq!(cur(), (0, 0), "C-g: back where the search began");
        assert_eq!(s.eval_to_string("(if *search-mode* 1 0)").unwrap(), "0");

        // @ is a character to search for, not the file picker; TAB
        // completes nothing.
        s.key("C-s");
        s.text("@");
        s.key("tab");
        assert_eq!(s.eval_to_string("(if (%edit :comp) 1 0)").unwrap(), "0", "no completion popup at a search prompt");
        assert_eq!(s.eval_to_string("(%edit :text)").unwrap(), "\"@\"");
        s.key("C-g");

        s.key("C-s");
        s.text("ca");
        s.key("C-s");
        assert_eq!(cur(), (0, 6), "C-s at the prompt: the next ca");
        s.key("return");
        assert_eq!(cur(), (0, 6), "RET keeps the match");
        assert_eq!(s.eval_to_string("(if *search-mode* 1 0)").unwrap(), "1", "and turns on the single keys");
        s.text("n");
        assert_eq!(cur(), (1, 2), "n: the next");
        s.text("q");
    }

    /// The agent in the standalone (docs/agent-panel-plan.md, A3): M-a opens
    /// its column and gives it the keyboard; a request carries what the
    /// editor shows — the file, the cursor, the selection, what is unsaved —
    /// and is answered into the column; the conversation is filed for the
    /// next start; Escape at its prompt interrupts a turn and keeps the
    /// keyboard, and, idle, goes back to the editor.
    #[test]
    fn the_agent_has_a_column_and_knows_what_the_editor_shows() {
        let turn = r#"      echo '{"type":"system","subtype":"init","session_id":"s-1"}'
      echo '{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"It doubles x."}]}}'
      echo '{"type":"result","is_error":false,"result":"It doubles x.","session_id":"s-1","num_turns":1}'"#;
        let bin = crate::agent::fake_claude("column", &crate::agent::fake_conversation(turn));
        let dir = bin.parent().unwrap().to_string_lossy().into_owned();
        let src = format!("{dir}/double.scm");
        std::fs::write(&src, "(define (double x)\n  (* 2 x))\n").unwrap();
        app::resize(1200, 700, 1.0);
        app::show_agent(false);
        let mut s = Session::boot(None, std::slice::from_ref(&src)).expect("boot");
        s.call(&format!(r#"(set! *agent-session-file* "{dir}/sessions.scm")
                           (define ended '())
                           (set! *agent-turn-ended* (lambda (status) (set! ended (cons status ended))))
                           (set! *agent-profile* (lambda () (agent-profile-extend (agent-code-profile) :bin "{dir}/claude")))"#));
        let editor_w = app::rect(app::EDITOR).unwrap().w;
        assert!(app::rect(app::AGENT).is_none(), "hidden until asked for");

        // M-a: the column, the keyboard, a word of welcome.
        s.key("M-a");
        let column = app::rect(app::AGENT).expect("the agent shows");
        assert_eq!(column.x + column.w, 1200, "on the right");
        assert_eq!(app::rect(app::EDITOR).unwrap().w, editor_w - column.w, "the editor gave it the width");
        assert_eq!(app::typing(), Some(app::AGENT));
        assert_eq!(app::pane_at(1190.0, 100.0), Some(app::AGENT));
        assert!(app::icon_rects().iter().any(|(i, r)| *i == app::Icon::Agent && r.w > 0) || {
            let mut fb = crate::framebuffer::Framebuffer::new(1200, 700);
            app::draw(&mut fb);
            app::icon_rects().iter().any(|(i, r)| *i == app::Icon::Agent && r.w > 0)
        });
        let rows = |s: &mut Session| s.eval_to_string("(map (lambda (i) (%pane-row-text 5 i)) (iota (%pane-row-count 5)))").unwrap();
        assert!(rows(&mut s).contains("asks here before it runs a program"), "{}", rows(&mut s));

        // A request, with an unsaved edit in the buffer and the cursor on
        // its second line.
        s.call(r#"(%editor-replace 1 1 0 1 0 ";; ") (%editor-goto-line 1 1)"#);
        assert_eq!(s.eval_to_string("(%editor-dirty? 1)").unwrap(), "1");
        for c in "what does this do".chars() {
            s.text(&c.to_string());
        }
        s.key("return");
        let wait = |s: &mut Session, what: &str| {
            let t0 = std::time::Instant::now();
            while s.eval_to_string(what).as_deref() != Ok("#t") {
                assert!(t0.elapsed() < std::time::Duration::from_secs(20), "never: {what}");
                std::thread::sleep(std::time::Duration::from_millis(10));
                s.poll();
            }
        };
        wait(&mut s, "(pair? ended)");
        assert!(rows(&mut s).contains("It doubles x."), "{}", rows(&mut s));
        let sent: serde_json::Value = serde_json::from_str(std::fs::read_to_string(format!("{dir}/stdin")).unwrap().lines().next().unwrap()).unwrap();
        let sent = sent["message"]["content"].as_str().unwrap().to_string();
        assert!(sent.contains("double.scm (unsaved edits) — scheme"), "{sent}");
        assert!(sent.contains("cursor: line 2, column ") && sent.contains(" of 3 lines"), "{sent}");
        assert!(sent.contains("that line: ") && sent.contains(";; ") && sent.contains("(* 2 x))"), "{sent}");
        assert!(sent.ends_with("</editor>\n\nwhat does this do"), "{sent}");
        let argv = std::fs::read_to_string(format!("{dir}/argv")).unwrap();
        assert!(argv.contains("--permission-prompt-tool\nstdio\n"), "{argv}");

        // (EDIT_AGENT_SHOT=out.png keeps this frame, to look at.)
        if let Ok(out) = std::env::var("EDIT_AGENT_SHOT") {
            s.call(r#"(agent-event '("ask" "q" "Bash" "cargo test -p edit" "This command requires approval"))"#);
            let mut fb = crate::framebuffer::Framebuffer::new(1200, 700);
            app::draw(&mut fb);
            fb.save_png(&out).expect("saved");
            s.call("(set! *agent-asks* '())");
        }

        // The conversation is filed by its directory, for the next start.
        let filed = std::fs::read_to_string(format!("{dir}/sessions.scm")).expect("filed");
        assert!(filed.contains("\"s-1\"") && filed.contains(&dir), "{filed}");
        s.call(r#"(set! *agent-sessions-read* #f) (set! *agent-sessions* (make-hash-table equal?))"#);
        assert_eq!(s.eval_to_string("(*agent-session-ref* (%alist-ref (agent-code-profile) :cwd #f))").as_deref(), Ok("\"s-1\""), "and read back");

        // Escape while it works: interrupted, and the keyboard stays.
        s.call(r#"(set! ended '()) (agent-submit "a long job")"#);
        wait(&mut s, r#"(if (member "working" (map (lambda (i) (%pane-row-text 5 i)) (iota (%pane-row-count 5)))) #t #f)"#);
        assert!(s.escape(), "Escape is the agent's");
        wait(&mut s, "(pair? ended)");
        assert!(rows(&mut s).contains("— interrupted —"));
        assert_eq!(app::typing(), Some(app::AGENT), "still at its prompt");
        // Idle, Escape leaves for the editor; M-a then hides the column.
        assert!(s.escape());
        assert_eq!(app::typing(), Some(app::EDITOR));
        s.key("M-a");
        assert_eq!(app::typing(), Some(app::AGENT), "M-a from the editor comes back to it");
        s.key("M-a");
        assert!(app::rect(app::AGENT).is_none());
        assert_eq!(app::rect(app::EDITOR).unwrap().w, editor_w);
        crate::agent::stop();
        app::show_agent(false);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The agent edits files on disk, and the buffers follow (A4): a buffer
    /// with no edits of its own shows the agent's change without `:e!` —
    /// the one on screen and one that is not — and a buffer WITH unsaved
    /// edits is left exactly as it is, the pane saying that they parted.
    #[test]
    fn a_buffer_follows_the_agents_edit_unless_it_has_edits_of_its_own() {
        // Each request: the stand-in names both files to its Edit tool,
        // appends a line to each, and reports.
        let turn = r#"      for f in main.scm other.scm; do
        printf '{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","name":"Edit","input":{"file_path":"%s"}}]}}\n' "$D/$f"
        echo ';; the agent was here' >> "$D/$f"
        echo '{"type":"user","message":{"content":[{"type":"tool_result","content":"updated"}]}}'
      done
      echo '{"type":"result","is_error":false,"result":"Both changed.","session_id":"s-1","num_turns":3}'"#;
        let bin = crate::agent::fake_claude("follows", &crate::agent::fake_conversation(turn));
        let dir = bin.parent().unwrap().to_string_lossy().into_owned();
        let (main, other) = (format!("{dir}/main.scm"), format!("{dir}/other.scm"));
        std::fs::write(&main, "(define a 1)\n(define b 2)\n").unwrap();
        std::fs::write(&other, "(define c 3)\n").unwrap();
        app::resize(1200, 700, 1.0);
        let mut s = Session::boot(None, &[other.clone(), main.clone()]).expect("boot");
        s.call(&format!(r#"(set! *agent-session-file* "{dir}/sessions.scm")
                           (define ended '())
                           (set! *agent-turn-ended* (lambda (status) (set! ended (cons status ended))))
                           (set! *agent-profile* (lambda () (agent-profile-extend (agent-code-profile) :bin "{dir}/claude")))
                           (focus-agent)
                           (define (rows) (map (lambda (i) (%pane-row-text 5 i)) (iota (%pane-row-count 5))))"#));
        let ask = |s: &mut Session, what: &str| {
            s.call(&format!(r#"(set! ended '()) (agent-submit "{what}")"#));
            let t0 = std::time::Instant::now();
            while s.eval_to_string("(pair? ended)").as_deref() != Ok("#t") {
                assert!(t0.elapsed() < std::time::Duration::from_secs(20), "the turn never ended");
                std::thread::sleep(std::time::Duration::from_millis(10));
                s.poll();
            }
            s.eval_to_string("(rows)").unwrap()
        };
        assert_eq!(s.eval_to_string("(buffer-path (%editor-active-buffer 1))").unwrap(), format!("{main:?}"), "main.scm is on screen");
        s.call("(%editor-goto-line 1 1)");

        let rows = ask(&mut s, "change them");
        assert_eq!(crate::editorpane::text(app::EDITOR), "(define a 1)\n(define b 2)\n;; the agent was here\n", "no :e! needed");
        assert_eq!(s.eval_to_string("(%editor-dirty? 1)").unwrap(), "0", "and it is the file, not an edit");
        assert_eq!(crate::editorpane::cursor(app::EDITOR).0, 1, "the cursor kept its line");
        assert!(rows.contains("↻ reloaded main.scm") && rows.contains("↻ reloaded other.scm"), "{rows}");
        assert_eq!(s.eval_to_string("(buffer-path (%editor-active-buffer 1))").unwrap(), format!("{main:?}"), "still on screen");
        s.call(r#"(visit-buffer (buffer-by-name "other.scm"))"#);
        assert_eq!(crate::editorpane::text(app::EDITOR), "(define c 3)\n;; the agent was here\n", "the buffer that was not on screen, too");

        // Unsaved edits in main.scm: the agent's change to its file does
        // NOT reach the buffer, and the pane says so, once.
        s.call(r#"(visit-buffer (buffer-by-name "main.scm")) (%editor-replace 1 0 0 0 0 ";; mine\n")"#);
        let mine = crate::editorpane::text(app::EDITOR);
        let rows = ask(&mut s, "and again");
        assert_eq!(crate::editorpane::text(app::EDITOR), mine, "unsaved work is not overwritten");
        assert_eq!(rows.matches("✗ main.scm has unsaved edits").count(), 1, "{rows}");
        assert_eq!(rows.matches("↻ reloaded other.scm").count(), 2, "the clean one followed again: {rows}");
        assert!(std::fs::read_to_string(&main).unwrap().ends_with(";; the agent was here\n;; the agent was here\n"));
        // What the agent was told about that buffer, before it edited.
        let sent = std::fs::read_to_string(format!("{dir}/stdin")).unwrap();
        assert!(sent.lines().nth(1).unwrap().contains("main.scm (unsaved edits)"), "{sent}");

        // A file changed by something else — a command it ran — is found at
        // the end of the turn by its size and time; M-x does the same.
        std::fs::write(&other, "(define c 4)\n").unwrap();
        s.call("(sync-buffers-with-disk) (visit-buffer (buffer-by-name \"other.scm\"))");
        assert_eq!(crate::editorpane::text(app::EDITOR), "(define c 4)\n");
        crate::agent::stop();
        app::show_agent(false);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The editor's tools, as the agent calls them (A6): the buffers that
    /// are open, a buffer read as the user sees it, an edit made IN the
    /// buffer that one undo takes back, what the editor finds wrong, a file
    /// shown at a line, and code evaluated where the buffer's forms go —
    /// which alone asks leave.
    #[test]
    fn the_agent_reads_and_edits_buffers_through_the_editors_tools() {
        let turn = r#"      echo '{"type":"result","is_error":false,"result":"ok","session_id":"s-1","num_turns":1}'"#;
        let bin = crate::agent::fake_claude("buffers", &crate::agent::fake_conversation(turn));
        let dir = bin.parent().unwrap().to_string_lossy().into_owned();
        let (main, other) = (format!("{dir}/main.scm"), format!("{dir}/other.scm"));
        std::fs::write(&main, "(define a 1)\n(define b 2)\n").unwrap();
        std::fs::write(&other, "(define c 3)\n(define c2 3)\n").unwrap();
        app::resize(1200, 700, 1.0);
        let mut s = Session::boot(None, &[other.clone(), main.clone()]).expect("boot");
        s.call(&format!(r#"(set! *agent-session-file* "{dir}/sessions.scm")
                           (define ended '())
                           (set! *agent-turn-ended* (lambda (status) (set! ended (cons status ended))))
                           (set! *agent-profile* (lambda () (agent-profile-extend (agent-code-profile) :bin "{dir}/claude")))
                           (define said #f)
                           (define (tool name . args)
                             (set! said #f)
                             (run-agent-tool name (%agent-pairs args) (lambda (text failed) (set! said (cons failed text))))
                             said)"#));
        let tool = |s: &mut Session, call: &str| -> (bool, String) {
            let failed = s.eval_to_string(&format!("(car (tool {call}))")).unwrap() == "#t";
            // (As written, with its escapes read back: enough to look in.)
            (failed, s.eval_to_string("(cdr said)").unwrap().replace("\\n", "\n").replace("\\t", "\t").replace("\\\"", "\""))
        };
        let on_screen = || crate::editorpane::text(app::EDITOR);
        // main.scm is on screen, with an edit that is not saved.
        s.call(r#"(%editor-replace 1 1 0 1 0 ";; mine\n")"#);
        assert_eq!(on_screen(), "(define a 1)\n;; mine\n(define b 2)\n");

        let (_, listed) = tool(&mut s, r#""buffers""#);
        assert!(listed.contains("main.scm") && listed.contains("UNSAVED EDITS — ON SCREEN, cursor on line"), "{listed}");
        assert!(listed.lines().any(|l| l.contains("other.scm") && !l.contains("UNSAVED") && !l.contains("ON SCREEN")), "{listed}");

        // Read as the user sees it — the unsaved line is there — numbered,
        // a range, and a buffer that is not on screen, by its file.
        let (failed, text) = tool(&mut s, r#""buffer_read""#);
        assert!(!failed && text.contains("1\t(define a 1)") && text.contains("2\t;; mine") && text.contains("3\t(define b 2)"), "{text}");
        let (_, text) = tool(&mut s, r#""buffer_read" "from" "2" "to" "2""#);
        assert_eq!(text, "\"2\t;; mine\"");
        let (_, text) = tool(&mut s, &format!(r#""buffer_read" "buffer" "{other}""#));
        assert!(text.contains("1\t(define c 3)"), "{text}");
        assert_eq!(on_screen().lines().count(), 3, "and the user's buffer is still the one on screen");
        let (failed, text) = tool(&mut s, r#""buffer_read" "buffer" "nope.scm""#);
        assert!(failed && text.contains("no open buffer nope.scm") && text.contains("main.scm"), "{text}");

        // An edit in the buffer: there at once, unsaved, the file untouched,
        // and ONE undo takes it back.
        let (failed, text) = tool(&mut s, r#""buffer_edit" "old" "(define b 2)" "new" "(define b 20)\n(define d 4)""#);
        assert!(!failed, "{text}");
        assert_eq!(on_screen(), "(define a 1)\n;; mine\n(define b 20)\n(define d 4)\n");
        assert_eq!(std::fs::read_to_string(&main).unwrap(), "(define a 1)\n(define b 2)\n", "the file is the user's to save");
        assert_eq!(s.eval_to_string("(%editor-undo 1)").unwrap(), "1");
        assert_eq!(on_screen(), "(define a 1)\n;; mine\n(define b 2)\n", "one undo");
        // Not found, and found twice, are failures that say what to do.
        let (failed, text) = tool(&mut s, r#""buffer_edit" "old" "(define z" "new" "x""#);
        assert!(failed && text.contains("does not occur"), "{text}");
        let (failed, text) = tool(&mut s, r#""buffer_edit" "old" "(define " "new" "x""#);
        assert!(failed && text.contains("occurs 2 times"), "{text}");
        assert_eq!(on_screen(), "(define a 1)\n;; mine\n(define b 2)\n", "and change nothing");
        // In a buffer that is not on screen.
        let (failed, _) = tool(&mut s, r#""buffer_edit" "buffer" "other.scm" "old" "(define c 3)" "new" "(define c 30)""#);
        assert!(!failed);
        assert_eq!(on_screen().lines().count(), 3);
        let (_, text) = tool(&mut s, r#""buffer_read" "buffer" "other.scm" "to" "1""#);
        assert!(text.contains("(define c 30)"), "{text}");
        // The whole text, and its one undo.
        tool(&mut s, r#""buffer_write" "text" "(define (f x)\n  (g x""#);
        assert_eq!(on_screen(), "(define (f x)\n  (g x");
        let (failed, text) = tool(&mut s, r#""diagnostics""#);
        assert!(!failed && text.contains("line 1, column 1: left open"), "{text}");
        assert_eq!(s.eval_to_string("(%editor-undo 1)").unwrap(), "1");
        assert_eq!(on_screen(), "(define a 1)\n;; mine\n(define b 2)\n");
        let (_, text) = tool(&mut s, r#""diagnostics""#);
        assert!(text.contains("nothing wrong"), "{text}");

        // A file shown at a line; code evaluated where the buffer's go.
        let (failed, _) = tool(&mut s, &format!(r#""open_file" "path" "{other}" "line" "2""#));
        assert!(!failed);
        assert_eq!(s.eval_to_string("(buffer-path (%editor-active-buffer 1))").unwrap(), format!("{other:?}"));
        assert_eq!(crate::editorpane::cursor(app::EDITOR).0, 1);
        s.call(r#"(run-in-editor-image)"#);
        let (failed, text) = tool(&mut s, r#""eval" "code" "(display \"hi\") (+ 1 2)""#);
        assert!(!failed && text.contains("hi") && text.contains("=> 3"), "{text}");
        let (failed, text) = tool(&mut s, r#""eval" "code" "(car 5)""#);
        assert!(failed && text.contains("error: car"), "{text}");
        // A call made on a guess is corrected by its own error.
        let (failed, text) = tool(&mut s, r#""editor_command" "command" "repl""#);
        assert!(failed && text.contains("has no argument command — it takes: name (string, required), args (string)"), "{text}");
        let (failed, text) = tool(&mut s, r#""buffer_edit" "old" "x""#);
        assert!(failed && text.contains("buffer_edit needs new"), "{text}");
        let (failed, text) = tool(&mut s, r#""no_such_tool""#);
        assert!(failed && text.contains("no tool named"), "{text}");

        // Save and close. A buffer with unsaved edits is saved to its file;
        // one is not closed over them unless they are declared discarded.
        s.call(r#"(visit-buffer (buffer-by-name "main.scm"))"#);
        let (failed, text) = tool(&mut s, r#""buffer_save" "buffer" "other.scm""#);
        assert!(!failed, "{text}");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "(define c 30)\n(define c2 3)\n", "the agent's edit, now on disk");
        assert!(tool(&mut s, r#""buffers""#).1.lines().any(|l| l.contains("other.scm") && !l.contains("UNSAVED")));
        let (failed, text) = tool(&mut s, r#""buffer_close""#);
        assert!(failed && text.contains("unsaved edits"), "main.scm still has the user's: {text}");
        assert_eq!(s.eval_to_string(r#"(if (buffer-by-name "main.scm") 1 0)"#).unwrap(), "1");
        let (failed, _) = tool(&mut s, r#""buffer_close" "buffer" "other.scm""#);
        assert!(!failed);
        assert_eq!(s.eval_to_string(r#"(if (buffer-by-name "other.scm") 1 0)"#).unwrap(), "0", "closed");
        assert_eq!(on_screen(), "(define a 1)\n;; mine\n(define b 2)\n", "and the user's buffer is still on screen");
        assert!(!tool(&mut s, r#""buffer_save""#).0);
        assert_eq!(std::fs::read_to_string(&main).unwrap(), "(define a 1)\n;; mine\n(define b 2)\n");

        // The editor's own commands: the ones that only change what it
        // shows run unasked, with literal arguments; nothing else does.
        let (_, listed) = tool(&mut s, r#""editor_commands""#);
        assert!(listed.contains("load-theme — ") && listed.contains("toggle-terminal") && !listed.contains("kill-buffer"), "{listed}");
        let (_, listed) = tool(&mut s, r#""editor_commands" "query" "theme""#);
        assert!(listed.contains("[unasked] load-theme") && listed.contains("apply-theme") && !listed.contains("[unasked] apply-theme"), "{listed}");
        let bg = s.eval_to_string("(%get-color :editor-bg)").unwrap();
        let (failed, text) = tool(&mut s, r#""editor_command" "name" "load-theme" "args" ":nano-light""#);
        assert!(!failed && text.contains("(load-theme :nano-light)"), "{text}");
        assert_ne!(s.eval_to_string("(%get-color :editor-bg)").unwrap(), bg, "the theme changed");
        s.call("(load-theme :one-dark)");
        assert_eq!(app::panel(), None);
        assert!(!tool(&mut s, r#""editor_command" "name" "repl""#).0);
        assert_eq!(app::panel(), Some(app::Panel::Repl), "the REPL is open");
        let (failed, text) = tool(&mut s, r#""editor_command" "name" "kill-buffer""#);
        assert!(failed && text.contains("editor_eval"), "{text}");
        let (failed, text) = tool(&mut s, r#""editor_command" "name" "set-text-size" "args" "(+ 7 7)""#);
        assert!(failed && text.contains("literals"), "nothing is evaluated here: {text}");
        let (failed, text) = tool(&mut s, r#""editor_eval" "code" "(define agent-made 6) (* agent-made 7)""#);
        assert!(!failed && text.contains("=> 42"), "{text}");

        // What the agent is offered: every tool, and leave to call each
        // unasked but the two that evaluate.
        let json = s.eval_to_string("(%alist-ref (agent-profile-now) :tools #f)").unwrap();
        let json: String = serde_json::from_str(&json).expect("a Scheme string is a JSON string here");
        let tools: serde_json::Value = serde_json::from_str(&json).expect("the tool list is JSON");
        let names: Vec<&str> = tools.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            ["buffers", "buffer_read", "buffer_edit", "buffer_write", "diagnostics", "open_file", "buffer_save", "buffer_close", "editor_commands", "editor_command", "editor_eval", "eval"]
        );
        assert_eq!(tools[2]["inputSchema"]["required"], serde_json::json!(["old", "new"]));
        assert_eq!(tools[1]["inputSchema"]["properties"]["from"]["type"], "integer");
        let allowed = s.eval_to_string("(%alist-ref (agent-profile-now) :allowed-tools #f)").unwrap();
        assert!(allowed.contains("mcp__edit__buffer_edit") && allowed.contains("mcp__edit__editor_command"), "{allowed}");
        assert!(!allowed.contains("mcp__edit__eval") && !allowed.contains("mcp__edit__editor_eval"), "evaluating asks: {allowed}");

        // And a call from the agent itself: the CLI asks, the handler
        // answers, the answer goes back down the conversation's channel.
        s.call(r#"(visit-buffer (buffer-by-name "main.scm")) (focus-agent) (agent-submit "call the tool")"#);
        let t0 = std::time::Instant::now();
        while s.eval_to_string("(pair? ended)").as_deref() != Ok("#t") {
            assert!(t0.elapsed() < std::time::Duration::from_secs(20), "the turn never ended");
            std::thread::sleep(std::time::Duration::from_millis(10));
            s.poll();
        }
        let answer: serde_json::Value = serde_json::from_str(std::fs::read_to_string(format!("{dir}/tool-answer")).unwrap().trim()).unwrap();
        let said = answer["response"]["response"]["mcp_response"]["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(said, "2\t;; mine\n3\t(define b 2)\n4\t", "buffer_read main.scm from line 2, unsaved line and all");
        let argv = std::fs::read_to_string(format!("{dir}/argv")).unwrap();
        assert!(argv.contains(r#""edit":{"name":"edit","type":"sdk"}"#) || argv.contains(r#""edit":{"type":"sdk","name":"edit"}"#), "{argv}");
        crate::agent::stop();
        app::show_agent(false);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Code in a reply is a block (Kevin, 2026-11-17): its lines on a ground
    /// of their own under a header that names the language, and the menu
    /// on it is the block's — Copy, to the clipboard; Insert at cursor;
    /// Append to buffer. As it streams, too.
    #[test]
    fn code_in_a_reply_is_a_block_with_a_menu_of_its_own() {
        let dir = std::env::temp_dir().join(format!("edit-agent-blocks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("main.scm").to_string_lossy().into_owned();
        std::fs::write(&src, "(define a 1)\n(define b 2)\n").unwrap();
        app::resize(1200, 700, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&src)).expect("boot");
        // The clipboard is the user's: keep what is copied here instead.
        s.call(r#"(define copied #f)
                  (set! %set-clipboard (lambda (text) (set! copied text)))
                  (focus-agent) (%pane-clear 5)"#);
        let styles = |s: &mut Session| s.eval_to_string("(map (lambda (i) (%pane-row-style 5 i)) (iota (%pane-row-count 5)))").unwrap();
        // It arrives in pieces: a fence half written is already a header,
        // and the block grows under it.
        s.call(r#"(agent-event '("delta" "Square it:\n```sch"))"#);
        assert_eq!(styles(&mut s), r#"("normal" "block-head")"#);
        s.call(r#"(agent-event '("delta" "eme\n(define (sq x)\n  (* x"))"#);
        assert_eq!(styles(&mut s), r#"("normal" "block-head" "block:scheme" "block:scheme")"#);
        s.call(r#"(agent-event '("text" "Square it:\n```scheme\n(define (sq x)\n  (* x x))\n```\nOr in Rust:\n```rust\nfn sq(x: i64) -> i64 { x * x }\n```\nThat is all."))"#);
        assert_eq!(
            styles(&mut s),
            r#"("normal" "block-head" "block:scheme" "block:scheme" "normal" "normal" "block-head" "block:rust" "normal" "normal")"#
        );
        assert_eq!(s.eval_to_string("(agent-block-text 1)").unwrap(), r#""(define (sq x)\n  (* x x))""#, "indentation and all");
        let mut fb = crate::framebuffer::Framebuffer::new(1200, 700);
        app::draw(&mut fb);
        if let Ok(out) = std::env::var("EDIT_AGENT_SHOT") {
            fb.save_png(&out).expect("saved");
        }
        // The block's ground is the editor's, not the pane's: a pixel at the
        // right of a code row, where no ink is.
        let theme = crate::theme::get();
        let rows = crate::textpane::laid_rows(app::AGENT);
        let row_y = |text: &str| rows.iter().find(|(_, t)| t.contains(text)).unwrap_or_else(|| panic!("{text}: {rows:?}")).0;
        let column = app::rect(app::AGENT).unwrap();
        let pixel = |fb: &crate::framebuffer::Framebuffer, x: u32, y: f32| fb.pixels[(y as u32 + 4) as usize * fb.width as usize + x as usize] & 0x00ff_ffff;
        assert_eq!(pixel(&fb, column.x + column.w - 20, row_y("(* x x))")), theme.editor_bg & 0x00ff_ffff);
        assert_eq!(pixel(&fb, column.x + column.w - 20, row_y("That is all.")), theme.panel_bg & 0x00ff_ffff);
        // A block in a language the editor knows is coloured as its buffers
        // are: somewhere in the Rust row is the keyword ink (`fn`), and
        // somewhere in the Scheme one the ink of a call's head; the prose
        // has neither.
        let inks = |fb: &crate::framebuffer::Framebuffer, text: &str| -> std::collections::HashSet<u32> {
            let y = row_y(text) as u32;
            let row_h = crate::text::mono_metrics(crate::textpane::font_px()).1 as u32;
            (y..y + row_h).flat_map(|py| (column.x..column.x + column.w).map(move |px| (px, py))).map(|(px, py)| fb.pixels[py as usize * fb.width as usize + px as usize] & 0x00ff_ffff).collect()
        };
        assert!(inks(&fb, "fn sq").contains(&(theme.code_keyword & 0x00ff_ffff)), "`fn` in the keyword ink");
        assert!(inks(&fb, "(define (sq x)").contains(&(theme.code_call & 0x00ff_ffff)), "the head of a form in its ink");
        assert!(!inks(&fb, "That is all.").contains(&(theme.code_keyword & 0x00ff_ffff)));
        // The fence may say more than a language, or a language the editor
        // has no scanner for: Rust still, a Lisp's quick colours, plain.
        for (fence, style) in [("rust,ignore", "block:rust"), ("RS", "block:rust"), ("guile", "block:guile"), ("clojure", "block-code"), ("python", "block"), ("", "block")] {
            assert_eq!(s.eval_to_string(&format!(r#"(%agent-block-style "{fence}")"#)).unwrap(), format!("{style:?}"), "{fence}");
        }

        // The menu on a block is the block's: a right-press anywhere on it
        // — its header or a line of its code — and a quick release posts
        // the list; RET takes its first item, Copy.
        let x = column.x as f64 + 60.0;
        let on = |text: &str| row_y(text) as f64 + 4.0;
        let menu = |s: &mut Session, y: f64, item: usize| {
            s.menu_press(x, y, false);
            s.menu_release(x, y);
            assert_eq!(s.eval_to_string("(menu-open?)").unwrap(), "#t", "the menu is up");
            for _ in 0..item {
                s.key("down");
            }
            s.key("return");
        };
        assert_eq!(s.eval_to_string(&format!("(agent-menu-at {x} {})", on("(* x x))"))).unwrap(), ":agent-block");
        assert_eq!(s.eval_to_string(&format!("(agent-menu-at {x} {})", on("That is all."))).unwrap(), ":agent", "prose has the pane's own menu");
        menu(&mut s, on("fn sq"), 0);
        assert_eq!(s.eval_to_string("copied").unwrap(), r#""fn sq(x: i64) -> i64 { x * x }""#);
        menu(&mut s, on("scheme"), 0);
        assert_eq!(s.eval_to_string("copied").unwrap(), r#""(define (sq x)\n  (* x x))""#, "from its header, too");
        menu(&mut s, on("(* x x))"), 0);
        assert_eq!(s.eval_to_string("copied").unwrap(), r#""(define (sq x)\n  (* x x))""#, "and from its last line: the whole block");

        // The MARKING menu, as on every other pane: held, the pie is drawn
        // round the press — Copy up, the other two below — and the drag's
        // direction picks; flicked, it picks without ever being drawn.
        s.call("(set! copied #f)");
        let y = on("fn sq");
        s.menu_press(x, y, false);
        s.menu_hold();
        assert!(crate::textpane::overlay_active(), "the pie is up");
        if let Ok(out) = std::env::var("EDIT_AGENT_SHOT") {
            let mut fb = crate::framebuffer::Framebuffer::new(1200, 700);
            app::draw(&mut fb);
            fb.save_png(out.replace(".png", "-pie.png")).expect("saved");
        }
        s.menu_drag(x, y - 60.0);
        s.menu_release(x, y - 60.0);
        assert_eq!(s.eval_to_string("copied").unwrap(), r#""fn sq(x: i64) -> i64 { x * x }""#, "up is Copy");
        assert!(!crate::textpane::overlay_active(), "and the pie is gone");
        // A flick down and to the right, never held: Insert at cursor.
        s.call("(%editor-goto-line 1 1)");
        let y = on("(define (sq x)");
        s.menu_press(x, y, false);
        s.menu_drag(x + 52.0, y + 30.0);
        s.menu_release(x + 52.0, y + 30.0);
        assert_eq!(crate::editorpane::text(app::EDITOR), "(define a 1)\n(define (sq x)\n  (* x x))\n(define b 2)\n", "a flick is enough");
        assert_eq!(s.eval_to_string("(%editor-undo 1)").unwrap(), "1");

        // Insert at cursor: one undo.
        s.call("(%editor-goto-line 1 1)");
        menu(&mut s, on("(define (sq x)"), 1);
        assert_eq!(crate::editorpane::text(app::EDITOR), "(define a 1)\n(define (sq x)\n  (* x x))\n(define b 2)\n");
        assert_eq!(s.eval_to_string("(%editor-undo 1)").unwrap(), "1");
        assert_eq!(crate::editorpane::text(app::EDITOR), "(define a 1)\n(define b 2)\n", "one undo");
        // Append to buffer: at the end, after a blank line.
        menu(&mut s, on("fn sq"), 2);
        assert_eq!(crate::editorpane::text(app::EDITOR), "(define a 1)\n(define b 2)\n\nfn sq(x: i64) -> i64 { x * x }\n");
        // A buffer that has never held text has no lines at all, and an
        // insertion into it panicked the program (Kevin, 2026-11-17): each
        // way in, on a fresh one.
        for way in [1, 2] {
            s.call("(let ((b (%editor-buffer-new 1))) (register-buffer b #f) (visit-buffer b))");
            assert_eq!(crate::editorpane::text(app::EDITOR), "");
            menu(&mut s, on("fn sq"), way);
            assert_eq!(crate::editorpane::text(app::EDITOR), "fn sq(x: i64) -> i64 { x * x }\n", "item {way} into a fresh buffer");
        }
        s.call("(let ((b (%editor-buffer-new 1))) (register-buffer b #f) (visit-buffer b))");
        s.call(r#"(%editor-rewrite 1 "(a)\n(b)")"#);
        assert_eq!(crate::editorpane::text(app::EDITOR), "(a)\n(b)", "a rewrite of one, too");
        // A range past the end of the text is held to the text there is.
        s.call(r#"(%editor-replace 1 7 99 9 99 "!")"#);
        assert_eq!(crate::editorpane::text(app::EDITOR), "(a)\n(b)!");
        // A plain click on a block is only a click in the pane.
        s.call("(set! copied #f)");
        s.click(x, on("(* x x))"), false, false);
        assert_eq!(s.eval_to_string("copied").unwrap(), "#f");
        app::show_agent(false);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Leave given for a place is not asked for again (Kevin, 2026-11-17):
    /// y to a write outside the project grants its directory, to write and
    /// to read, kept by project across restarts; `once` remembers nothing;
    /// a command allowed with y is not asked for again in the conversation.
    #[test]
    fn leave_given_for_a_place_is_remembered() {
        let turn = r#"      echo '{"type":"result","is_error":false,"result":"ok","session_id":"s-1","num_turns":1}'"#;
        let bin = crate::agent::fake_claude("grants", &crate::agent::fake_conversation(turn));
        let dir = bin.parent().unwrap().to_string_lossy().into_owned();
        std::fs::create_dir_all(format!("{dir}/elsewhere/deeper")).unwrap();
        let src = format!("{dir}/main.scm");
        std::fs::write(&src, "(define a 1)\n").unwrap();
        app::resize(1200, 700, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&src)).expect("boot");
        s.call(&format!(r#"(set! *agent-session-file* "{dir}/sessions.scm")
                           (set! *agent-grants-file* "{dir}/grants.scm")
                           (define ended '())
                           (set! *agent-turn-ended* (lambda (status) (set! ended (cons status ended))))
                           (set! *agent-profile* (lambda () (agent-profile-extend (agent-code-profile) :bin "{dir}/claude" :cwd "{dir}")))
                           (focus-agent)
                           (define (rows) (map (lambda (i) (%pane-row-text 5 i)) (iota (%pane-row-count 5))))"#));
        let until = |s: &mut Session, what: &str| {
            let t0 = std::time::Instant::now();
            while s.eval_to_string(what).as_deref() != Ok("#t") {
                assert!(t0.elapsed() < std::time::Duration::from_secs(20), "never: {what}\n{}", s.eval_to_string("(rows)").unwrap());
                std::thread::sleep(std::time::Duration::from_millis(10));
                s.poll();
            }
            s.eval_to_string("(rows)").unwrap()
        };
        let submit = |s: &mut Session, what: &str| s.call(&format!(r#"(set! ended '()) (agent-submit "{what}")"#));
        let elsewhere = format!("{dir}/elsewhere");

        // `once`: this call, and the next is asked again.
        submit(&mut s, "write outside");
        let rows = until(&mut s, "(pair? *agent-asks*)");
        assert!(rows.contains(&format!("? Write {elsewhere}/notes.txt")) || rows.contains("? Write elsewhere/notes.txt"), "{rows}");
        assert!(rows.contains(&format!("y allow, here and from now on in {elsewhere} · once · n deny")), "{rows}");
        s.call(r#"(agent-submit "once")"#);
        until(&mut s, "(pair? ended)");
        submit(&mut s, "write outside again");
        until(&mut s, "(pair? *agent-asks*)");
        // y: its directory, from now on.
        s.call(r#"(agent-submit "y")"#);
        let rows = until(&mut s, "(pair? ended)");
        assert!(rows.contains(&format!("→ allowed, and not asked again in {elsewhere}")), "{rows}");
        submit(&mut s, "write outside a third time");
        let rows = until(&mut s, "(pair? ended)");
        assert_eq!(rows.matches("? Write ").count(), 2, "the third was not a question: {rows}");
        assert_eq!(rows.matches("✓ Write ").count(), 1, "{rows}");
        let granted = |s: &mut Session, tool: &str, path: &str| s.eval_to_string(&format!(r#"(if (agent-granted? "{tool}" "{path}") 1 0)"#)).unwrap() == "1";
        assert!(granted(&mut s, "Edit", &format!("{elsewhere}/deeper/x.rs")), "and everything under it");
        assert!(granted(&mut s, "Read", &format!("{elsewhere}/notes.txt")), "to write is to read");
        assert!(!granted(&mut s, "Write", &format!("{dir}/elsewhere-not/x")), "a name that only starts the same is another place");
        assert!(!granted(&mut s, "Write", "/etc/hosts"));

        // Kept by project, in a file, for the next start — and not
        // forgotten with the conversation.
        let filed = std::fs::read_to_string(format!("{dir}/grants.scm")).expect("filed");
        assert!(filed.contains(&elsewhere) && filed.contains("\"write\""), "{filed}");
        s.call(r#"(new-conversation) (set! *agent-grants-read* #f) (set! *agent-grant-table* (make-hash-table equal?))"#);
        assert!(granted(&mut s, "Write", &format!("{elsewhere}/notes.txt")), "read back");
        s.call(r#"(agent-submit "/grants")"#);
        assert!(s.eval_to_string("(rows)").unwrap().contains(&format!("write  {elsewhere}")));

        // A read granted somewhere is not leave to write there.
        s.call(r#"(agent-grant! "Read" "/tmp/only-read/a.txt")"#);
        assert!(granted(&mut s, "Grep", "/tmp/only-read/b.txt") && !granted(&mut s, "Write", "/tmp/only-read/b.txt"));

        // A command: y is that command, for this conversation.
        submit(&mut s, "by your leave");
        until(&mut s, "(pair? *agent-asks*)");
        s.call(r#"(agent-submit "y")"#);
        let rows = until(&mut s, "(pair? ended)");
        assert!(rows.contains("not asked again for that in this conversation"), "{rows}");
        submit(&mut s, "by your leave, again");
        let rows = until(&mut s, "(pair? ended)");
        assert!(rows.contains("✓ Bash cargo test"), "{rows}");

        // /auto: every question is answered yes as it arrives — one that is
        // already waiting, too — each still on the page; the prompt says
        // so, the choice is kept with the project, and /auto off asks again.
        s.call(r#"(agent-submit "/revoke")"#);
        submit(&mut s, "write outside please");
        until(&mut s, "(pair? *agent-asks*)");
        s.call(r#"(agent-submit "/auto")"#);
        let rows = until(&mut s, "(pair? ended)");
        assert!(rows.contains("automatic: the agent runs programs and touches files anywhere WITHOUT asking"), "{rows}");
        assert_eq!(s.eval_to_string("(%edit :prompt)").unwrap(), "\"agent (auto)> \"", "the prompt says so");
        let asked = rows.matches("? ").count();
        submit(&mut s, "by your leave, a command never seen: outside");
        let rows = until(&mut s, "(pair? ended)");
        assert_eq!(rows.matches("? ").count(), asked, "no new question: {rows}");
        assert!(std::fs::read_to_string(format!("{dir}/grants.scm")).unwrap().contains("\"auto\""), "kept with the project");
        s.call(r#"(agent-submit "/grants")"#);
        assert!(s.eval_to_string("(rows)").unwrap().contains("automatic: every question is answered yes"));
        s.call(r#"(agent-submit "/auto off")"#);
        assert_eq!(s.eval_to_string("(%edit :prompt)").unwrap(), "\"agent> \"");
        assert_eq!(s.eval_to_string("(if (agent-auto?) 1 0)").unwrap(), "0");
        s.call(r#"(agent-submit "/auto on")"#);

        // /revoke: asked again.
        s.call(r#"(agent-submit "/revoke")"#);
        assert!(!granted(&mut s, "Write", &format!("{elsewhere}/notes.txt")));
        submit(&mut s, "write outside once more");
        until(&mut s, "(pair? *agent-asks*)");
        s.call(r#"(agent-submit "n")"#);
        until(&mut s, "(pair? ended)");
        crate::agent::stop();
        app::show_agent(false);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The REAL `claude` driving the editor itself (two small turns, by
    /// hand: `cargo test -p edit --lib the_real_claude_drives -- --ignored
    /// --nocapture`): a theme and the REPL from a request in English, then
    /// a file opened, changed in its buffer, saved and closed.
    #[test]
    #[ignore = "spends real turns on the logged-in Claude subscription"]
    fn the_real_claude_drives_the_editor() {
        let dir = std::env::temp_dir().join(format!("edit-agent-real-ui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        std::fs::write(format!("{dir}/main.py"), "print('main')\n").unwrap();
        std::fs::write(format!("{dir}/notes.txt"), "colour: red\n").unwrap();
        app::resize(1200, 700, 1.0);
        let mut s = Session::boot(None, &[format!("{dir}/main.py")]).expect("boot");
        s.call(&format!(r#"(set! *agent-session-file* "{dir}/sessions.scm")
                           (set! *agent-grants-file* "{dir}/grants.scm")
                           (define ended '())
                           (set! *agent-turn-ended* (lambda (status) (set! ended (cons status ended))))
                           (set! *agent-model* "haiku")
                           (load-theme :one-dark)
                           (focus-agent)"#));
        let ask = |s: &mut Session, what: &str| {
            s.call(&format!(r#"(set! ended '()) (agent-submit "{what}")"#));
            let t0 = std::time::Instant::now();
            while s.eval_to_string("(pair? ended)").as_deref() != Ok("#t") {
                assert!(
                    t0.elapsed() < std::time::Duration::from_secs(90),
                    "the turn never ended:\n{}",
                    s.eval_to_string("(map (lambda (i) (%pane-row-text 5 i)) (iota (%pane-row-count 5)))").unwrap().replace("\" \"", "\n")
                );
                std::thread::sleep(std::time::Duration::from_millis(20));
                s.poll();
            }
            let rows = s.eval_to_string("(map (lambda (i) (%pane-row-text 5 i)) (iota (%pane-row-count 5)))").unwrap();
            eprintln!("{}\n", rows.replace("\" \"", "\n"));
        };
        let bg = s.eval_to_string("(%get-color :editor-bg)").unwrap();
        ask(&mut s, "Switch the editor to the dracula theme and open the REPL.");
        assert_ne!(s.eval_to_string("(%get-color :editor-bg)").unwrap(), bg, "the theme changed");
        assert_eq!(app::panel(), Some(app::Panel::Repl), "the REPL is open");

        ask(&mut s, "Open notes.txt in the editor, change red to blue in its buffer, save it and close that buffer.");
        assert_eq!(std::fs::read_to_string(format!("{dir}/notes.txt")).unwrap(), "colour: blue\n");
        assert_eq!(s.eval_to_string(r#"(if (buffer-by-name "notes.txt") 1 0)"#).unwrap(), "0", "closed");
        assert_eq!(s.eval_to_string(r#"(if (buffer-by-name "main.py") 1 0)"#).unwrap(), "1");
        crate::agent::stop();
        app::show_agent(false);
        s.call("(load-theme :one-dark)");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// What the REAL `claude` writes for a Rust example, as the pane styles
    /// it (one turn, by hand: `cargo test -p edit --lib
    /// the_real_claude_shows_rust -- --ignored --nocapture`).
    #[test]
    #[ignore = "spends a real turn on the logged-in Claude subscription"]
    fn the_real_claude_shows_rust_as_a_block() {
        let dir = std::env::temp_dir().join(format!("edit-agent-real-rust-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        std::fs::write(format!("{dir}/main.rs"), "fn main() {}\n").unwrap();
        app::resize(1200, 700, 1.0);
        let mut s = Session::boot(None, &[format!("{dir}/main.rs")]).expect("boot");
        s.call(&format!(r#"(set! *agent-session-file* "{dir}/sessions.scm")
                           (set! *agent-grants-file* "{dir}/grants.scm")
                           (define ended '())
                           (set! *agent-turn-ended* (lambda (status) (set! ended (cons status ended))))
                           (set! *agent-model* "haiku")
                           (focus-agent) (%pane-clear 5)
                           (agent-submit "Show me, as an example and without changing any file, a Rust function that reverses the words of a sentence, with a short doc comment and a test.")"#));
        let t0 = std::time::Instant::now();
        while s.eval_to_string("(pair? ended)").as_deref() != Ok("#t") {
            assert!(t0.elapsed() < std::time::Duration::from_secs(120), "the turn never ended");
            std::thread::sleep(std::time::Duration::from_millis(20));
            s.poll();
        }
        let n: usize = s.eval_to_string("(%pane-row-count 5)").unwrap().parse().unwrap();
        for i in 0..n {
            let style = s.eval_to_string(&format!("(%pane-row-style 5 {i})")).unwrap();
            eprintln!("{style:<14}| {}", s.eval_to_string(&format!("(%pane-row-text 5 {i})")).unwrap());
        }
        let styles = s.eval_to_string("(map (lambda (i) (%pane-row-style 5 i)) (iota (%pane-row-count 5)))").unwrap();
        assert!(styles.contains("block-head") && styles.contains("\"block"), "{styles}");
        if let Ok(out) = std::env::var("EDIT_AGENT_SHOT") {
            let mut fb = crate::framebuffer::Framebuffer::new(1200, 700);
            app::draw(&mut fb);
            fb.save_png(&out).expect("saved");
        }
        crate::agent::stop();
        app::show_agent(false);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A6's exit, against the REAL `claude` (two small turns, by hand:
    /// `cargo test -p edit --lib the_real_claude_works_in -- --ignored
    /// --nocapture`): a bug that exists ONLY in the buffer — the file on
    /// disk is right — found, and fixed in the buffer, where one undo takes
    /// the fix back and the file is never written.
    #[test]
    #[ignore = "spends real turns on the logged-in Claude subscription"]
    fn the_real_claude_works_in_an_unsaved_buffer() {
        let dir = std::env::temp_dir().join(format!("edit-agent-real-buffer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        let file = format!("{dir}/area.py");
        let on_disk = "def area(width, height):\n    return width * height\n";
        std::fs::write(&file, on_disk).unwrap();
        app::resize(1200, 700, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&file)).expect("boot");
        // The user's unsaved edit breaks it: the bug is in the buffer alone.
        s.call(&format!(r#"(set! *agent-session-file* "{dir}/sessions.scm")
                           (define ended '())
                           (set! *agent-turn-ended* (lambda (status) (set! ended (cons status ended))))
                           (set! *agent-model* "haiku")
                           (%editor-edit 1 "width * height" "width + height")
                           (%editor-goto-line 1 1)
                           (focus-agent)"#));
        let broken = crate::editorpane::text(app::EDITOR);
        assert!(broken.contains("width + height"));
        let ask = |s: &mut Session, what: &str| {
            s.call(&format!(r#"(set! ended '()) (agent-submit "{what}")"#));
            let t0 = std::time::Instant::now();
            while s.eval_to_string("(pair? ended)").as_deref() != Ok("#t") {
                assert!(t0.elapsed() < std::time::Duration::from_secs(180), "the turn never ended");
                std::thread::sleep(std::time::Duration::from_millis(20));
                s.poll();
            }
            let rows = s.eval_to_string("(map (lambda (i) (%pane-row-text 5 i)) (iota (%pane-row-count 5)))").unwrap();
            eprintln!("{}\n", rows.replace("\" \"", "\n"));
            rows
        };
        let rows = ask(&mut s, "What is wrong with the line my cursor is on? Answer in one sentence; change nothing.");
        assert!(rows.contains("buffer_read"), "it read the buffer, not the file: {rows}");
        assert!(rows.contains('+') || rows.to_lowercase().contains("sum") || rows.to_lowercase().contains("add"), "{rows}");
        assert_eq!(crate::editorpane::text(app::EDITOR), broken, "asked to change nothing");

        let rows = ask(&mut s, "Fix it.");
        assert!(rows.contains("✎ edited area.py"), "{rows}");
        assert!(crate::editorpane::text(app::EDITOR).contains("width * height"), "{:?}", crate::editorpane::text(app::EDITOR));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), on_disk, "the file was never written");
        assert_eq!(s.eval_to_string("(%editor-undo 1)").unwrap(), "1");
        assert_eq!(crate::editorpane::text(app::EDITOR), broken, "one undo takes the fix back");
        crate::agent::stop();
        app::show_agent(false);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A4's exit, against the REAL `claude` on this machine's login (one
    /// small turn, so by hand: `cargo test -p edit --lib
    /// the_real_claude_fixes -- --ignored`): a planted bug in the open
    /// buffer, a request that says only "this line", and the fix on screen.
    #[test]
    #[ignore = "spends a real turn on the logged-in Claude subscription"]
    fn the_real_claude_fixes_a_bug_in_the_open_buffer() {
        let dir = std::env::temp_dir().join(format!("edit-agent-real-fix-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        let file = format!("{dir}/area.py");
        std::fs::write(&file, "def area(width, height):\n    return width + height\n").unwrap();
        app::resize(1200, 700, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&file)).expect("boot");
        s.call(&format!(r#"(set! *agent-session-file* "{dir}/sessions.scm")
                           (define ended '())
                           (set! *agent-turn-ended* (lambda (status) (set! ended (cons status ended))))
                           (set! *agent-model* "haiku")
                           (%editor-goto-line 1 1)
                           (focus-agent)
                           (agent-submit "The line my cursor is on has a bug: an area is not a sum. Fix it in the file.")"#));
        let t0 = std::time::Instant::now();
        while s.eval_to_string("(pair? ended)").as_deref() != Ok("#t") {
            assert!(t0.elapsed() < std::time::Duration::from_secs(120), "the turn never ended");
            std::thread::sleep(std::time::Duration::from_millis(20));
            s.poll();
        }
        let rows = s.eval_to_string("(map (lambda (i) (%pane-row-text 5 i)) (iota (%pane-row-count 5)))").unwrap();
        eprintln!("{}", rows.replace("\" \"", "\n"));
        assert_eq!(s.eval_to_string("ended").unwrap(), "(\"done\")", "{rows}");
        assert!(crate::editorpane::text(app::EDITOR).contains("width * height"), "the buffer shows the fix: {:?}", crate::editorpane::text(app::EDITOR));
        assert!(rows.contains("↻ reloaded area.py"), "{rows}");
        crate::agent::stop();
        app::show_agent(false);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Describe in a Rust buffer with no language server to ask (Kevin,
    /// 2026-11-17): a function's doc comment and signature come straight
    /// from the source — the name at the point, or, on an argument, the
    /// call it is in; from the buffer as it stands, and from the file
    /// beside it.
    #[test]
    fn describe_reads_a_rust_items_doc_comment_from_the_source() {
        let dir = std::env::temp_dir().join(format!("edit-rust-describe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let main = dir.join("main.rs").to_string_lossy().into_owned();
        std::fs::write(&main, "/// The area of a rectangle.\n///\n/// Both sides in metres.\n#[must_use]\npub fn area(w: f64, h: f64) -> f64 {\n    w * h\n}\n\nfn bare() {}\n\nfn main() {\n    let a = area(2.0, 3.0);\n    bare();\n    let n = helper::count(a);\n}\n").unwrap();
        std::fs::write(dir.join("helper.rs"), "/// How many whole units fit.\npub fn count(x: f64) -> usize { x as usize }\n").unwrap();
        app::resize(1200, 700, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&main)).expect("boot");
        s.call("(rust-analyzer-stop) (focus-scene-editor)");
        let describe = |s: &mut Session, line: usize, from: usize, to: usize| {
            s.call(&format!("(%pane-clear 2) (%editor-select 1 {line} {from} {to}) (editor-describe)"));
            let rows = s.eval_to_string("(map (lambda (i) (%pane-row-text 2 i)) (iota (%pane-row-count 2)))").unwrap();
            let echo = crate::textpane::lines(app::MINIBUFFER).last().map(|(_, l)| l.clone()).unwrap_or_default();
            (rows, echo)
        };
        // On the name, in a call of it.
        let (rows, echo) = describe(&mut s, 11, 12, 16);
        assert!(rows.contains("── (doc area)"), "{rows}");
        assert!(rows.contains("pub fn area(w: f64, h: f64) -> f64"), "its signature: {rows}");
        assert!(rows.contains("The area of a rectangle.") && rows.contains("Both sides in metres."), "its doc comment: {rows}");
        assert_eq!(echo, "pub fn area(w: f64, h: f64) -> f64", "and the signature on the echo line");
        // On an argument: the call it is an argument of.
        let (rows, _) = describe(&mut s, 11, 22, 25);
        assert!(rows.contains("── (doc area)") && rows.contains("The area of a rectangle."), "{rows}");
        // No doc comment: the signature, and a word on how to give it one.
        let (rows, echo) = describe(&mut s, 12, 4, 8);
        assert!(rows.contains("fn bare()") && rows.contains("no doc comment"), "{rows}");
        assert_eq!(echo, "fn bare()");
        // Defined in the file beside this one.
        let (rows, _) = describe(&mut s, 13, 20, 25);
        assert!(rows.contains("pub fn count(x: f64) -> usize") && rows.contains("How many whole units fit."), "{rows}");
        // The doc as it stands in the buffer, not as it was saved.
        s.call(r#"(%editor-edit 1 "/// The area of a rectangle." "/// Width times height.")"#);
        let (rows, _) = describe(&mut s, 11, 12, 16);
        assert!(rows.contains("Width times height.") && !rows.contains("The area of a rectangle."), "{rows}");
        // Nothing of that name anywhere: said, and nothing invented.
        s.call(r#"(%editor-rewrite 1 "let z = nowhere_at_all;\n")"#);
        let (rows, echo) = describe(&mut s, 0, 8, 22);
        assert!(!rows.contains("── (doc") && echo.contains("no doc for nowhere_at_all"), "{rows} / {echo}");
        app::show_panel(None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A Rust buffer's sends go to evcxr, as a Scheme file's go to an scm
    /// (Kevin, 2026-11-17) — here a stand-in that speaks evcxr's framing:
    /// the expression before the point, the item around it, the buffer and
    /// its main(), an error with rustc's report, the REPL panel in Rust,
    /// and a send with no evcxr to go to.
    #[test]
    fn a_rust_buffer_sends_to_evcxr() {
        let bin = crate::pipe::fake_evcxr("sends");
        let dir = bin.parent().unwrap().to_string_lossy().into_owned();
        let src = format!("{dir}/main.rs");
        std::fs::write(&src, "fn sq(a: i32) -> i32 {\n    a * a\n}\n\nfn main() {\n    let n = sq(3) + 1;\n    println!(\"{n}\");\n}\n").unwrap();
        app::resize(1200, 700, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&src)).expect("boot");
        s.call(&format!(r#"(rust-analyzer-stop) (set! *rust-repl-program* "{dir}/evcxr") (focus-scene-editor) (%pane-clear 2)"#));
        assert_eq!(s.eval_to_string("(%buffer-language 1 (%editor-active-buffer 1))").unwrap(), "\"rust\"");
        assert_eq!(s.eval_to_string("(%alist-ref (backend-of (%editor-active-buffer 1)) :name #f)").unwrap(), "\"evcxr\"");
        let rows = |s: &mut Session| s.eval_to_string("(map (lambda (i) (%pane-row-text 2 i)) (iota (%pane-row-count 2)))").unwrap();
        // Run a send and wait for evcxr's answer to reach the transcript.
        let send = |s: &mut Session, what: &str| {
            let before: usize = s.eval_to_string("(%pane-row-count 2)").unwrap().parse().unwrap();
            s.call(what);
            let t0 = std::time::Instant::now();
            loop {
                s.poll();
                let all = rows(s);
                let n: usize = s.eval_to_string("(%pane-row-count 2)").unwrap().parse().unwrap();
                if n >= before + 2 && s.eval_to_string("(hash-table-size *rust-repl-callbacks*)").as_deref() == Ok("0") {
                    return all;
                }
                assert!(t0.elapsed() < std::time::Duration::from_secs(20), "no answer to {what}:\n{all}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let nl = '\u{2028}';

        // C-x C-e: the expression before the cursor — `sq(3)`, out of the
        // middle of a statement inside main.
        s.call("(%editor-select 1 5 12 17)");
        let got = send(&mut s, "(eval-last-sexp)");
        assert!(got.contains(";; sexp: sq(3)") && got.contains("=> ran: sq(3)"), "{got}");
        assert_eq!(s.eval_to_string("(if (rust-repl-running?) 1 0)").unwrap(), "1", "the first send started it");
        // C-M-x: the whole item the cursor is in, as ONE request — its
        // newlines evcxr's own.
        s.call("(%editor-goto-line 1 1)");
        let got = send(&mut s, "(eval-defun)");
        assert!(got.contains(&format!("=> ran: fn sq(a: i32) -> i32 {{{nl}    a * a{nl}}}")), "{got}");
        // C-c C-b: the buffer — and main() called, since it has one.
        let got = send(&mut s, "(eval-buffer)");
        assert!(got.contains(&format!("println!(\\\"{{n}}\\\");{nl}}}{nl}{nl}main();")), "{got}");
        // An error: rustc's report in the transcript, its first line the
        // message.
        s.call(r#"(%editor-rewrite 1 "let y = boom + 1;\n")"#);
        s.call("(%editor-goto-line 1 0)");
        let got = send(&mut s, "(eval-defun)");
        assert!(got.contains("╭─[command:1:1]") && got.contains("error: [E0425] Error: cannot find value `boom` in this scope"), "{got}");

        // The REPL panel is evcxr's while a Rust buffer is on screen: its
        // prompt, and a line that leaves a bracket open waits for the rest.
        s.call("(repl)");
        assert_eq!(s.eval_to_string("(repl-prompt)").unwrap(), "\"rust >> \"");
        for c in "let v = vec![1,".chars() {
            s.text(&c.to_string());
        }
        s.key("return");
        assert_eq!(s.eval_to_string("*repl-pending*").unwrap(), "\"let v = vec![1,\\n\"", "not sent yet");
        for c in "2];".chars() {
            s.text(&c.to_string());
        }
        let got = send(&mut s, r#"(on-key "return")"#);
        assert!(got.contains(&format!("=> ran: let v = vec![1,{nl}2];")), "{got}");
        assert_eq!(s.eval_to_string("*repl-pending*").unwrap(), "\"\"");

        // Stopped, the next send starts another; with no evcxr to start, a
        // send says so and goes nowhere — never to this image.
        s.call("(focus-scene-editor) (rust-repl-stop)");
        assert_eq!(s.eval_to_string("(if (rust-repl-running?) 1 0)").unwrap(), "0");
        s.call(r#"(%editor-rewrite 1 "sq(4)\n") (%editor-select 1 0 0 5)"#);
        let got = send(&mut s, "(eval-last-sexp)");
        assert!(got.contains("=> ran: sq(4)"), "{got}");
        s.call(r#"(rust-repl-stop) (set! *rust-repl-program* "/nonexistent/evcxr") (%pane-clear 2) (eval-last-sexp)"#);
        // …and how to get one, for THIS machine: with a cargo, the install
        // line, this rustc, and the way out when evcxr wants a newer one.
        let got = rows(&mut s);
        assert!(got.contains("error: rust: a send goes nowhere without a REPL — evcxr is not installed"), "{got}");
        assert!(got.contains("there is no `/nonexistent/evcxr` here"), "{got}");
        if crate::pipe::which("cargo").is_some() {
            assert!(got.contains("Install it:   cargo install evcxr_repl --locked"), "{got}");
            assert!(got.contains("(rustc 1.") && got.contains("rustup update") && got.contains("--version 0.21.1 --locked"), "{got}");
        }
        assert!(got.contains("Then send again"), "{got}");
        // With no cargo either: Rust first.
        s.call(r#"(set! *rust-cargo-program* "/nonexistent/cargo") (%pane-clear 2) (eval-last-sexp)"#);
        let got = rows(&mut s);
        assert!(got.contains("there is no cargo here either") && got.contains("https://rustup.rs"), "{got}");
        assert!(!got.contains("rustup update"), "{got}");
        // M-x rust-repl-start says the same, and raises rather than start.
        s.call(r#"(%pane-clear 2) (guard (e (#t (set! *rust-repl* 'raised))) (rust-repl-start))"#);
        assert_eq!(s.eval_to_string("*rust-repl*").unwrap(), "raised");
        assert!(rows(&mut s).contains("https://rustup.rs"), "{}", rows(&mut s));
        s.call("(set! *rust-repl* #f)");
        app::show_panel(None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The same against the REAL evcxr, where there is one (it compiles,
    /// so by hand: `cargo test -p edit --lib the_real_evcxr -- --ignored
    /// --nocapture`): a function defined, called, a value read back, and
    /// rustc's own error for a name that is not there.
    #[test]
    #[ignore = "needs evcxr, and compiles Rust: slow"]
    fn the_real_evcxr_runs_what_a_rust_buffer_sends() {
        if crate::pipe::which("evcxr").is_none() {
            eprintln!("no evcxr here — skipped");
            return;
        }
        let dir = std::env::temp_dir().join(format!("edit-evcxr-real-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("main.rs").to_string_lossy().into_owned();
        std::fs::write(&src, "fn sq(a: i32) -> i32 {\n    a * a\n}\n\nfn main() {\n    let n = sq(3) + 1;\n    println!(\"main says {n}\");\n}\n").unwrap();
        app::resize(1200, 700, 1.0);
        let mut s = Session::boot(None, std::slice::from_ref(&src)).expect("boot");
        s.call("(rust-analyzer-stop) (focus-scene-editor) (%pane-clear 2)");
        let send = |s: &mut Session, what: &str| {
            let t0 = std::time::Instant::now();
            s.call(what);
            loop {
                s.poll();
                if s.eval_to_string("(hash-table-size *rust-repl-callbacks*)").as_deref() == Ok("0") {
                    break;
                }
                assert!(t0.elapsed() < std::time::Duration::from_secs(180), "no answer to {what}");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let all = s.eval_to_string("(map (lambda (i) (%pane-row-text 2 i)) (iota (%pane-row-count 2)))").unwrap();
            eprintln!("{what}  ({:.1}s)\n{}\n", t0.elapsed().as_secs_f64(), all.replace("\" \"", "\n"));
            all
        };
        s.call("(%editor-goto-line 1 1)");
        let got = send(&mut s, "(eval-defun)");
        assert!(got.contains("=> fn sq"), "a definition answers its name: {got}");
        s.call("(%editor-select 1 5 12 17)");
        let got = send(&mut s, "(eval-last-sexp)");
        assert!(got.contains("=> 9"), "sq(3): {got}");
        let got = send(&mut s, "(eval-buffer)");
        assert!(got.contains("main says 10"), "the buffer ran, main and all: {got}");
        s.call(r#"(%editor-rewrite 1 "let y = nope + 1;\n") (%editor-goto-line 1 0)"#);
        let got = send(&mut s, "(eval-defun)");
        assert!(got.contains("error: ") && got.contains("nope"), "rustc's own words: {got}");
        s.call("(rust-repl-stop)");
        app::show_panel(None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The terminal runs the LOGIN shell, not $SHELL: under `nix develop`
    /// $SHELL is a bash without readline, and Tab completed nothing (Kevin,
    /// 2026-11-14). Here: the login shell, then Tab completing in it.
    #[test]
    fn the_terminal_runs_the_login_shell_and_tab_completes() {
        let Some(shell) = super::super::term::login_shell() else {
            eprintln!("no login shell to be found here — skipped");
            return;
        };
        assert!(std::path::Path::new(&shell).exists(), "{shell}");
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        s.call("(term-open)");
        let wait = |pred: &dyn Fn(&[String]) -> bool| {
            let t0 = std::time::Instant::now();
            while t0.elapsed() < std::time::Duration::from_secs(20) {
                if pred(&crate::termpane::screen_text(app::TRANSCRIPT)) {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            false
        };
        // Ask the shell its name, once it is up.
        for c in "echo shell-is-$0".chars() {
            s.text(&c.to_string());
        }
        s.key("return");
        let base = std::path::Path::new(&shell).file_name().unwrap().to_string_lossy().into_owned();
        assert!(wait(&|t| t.iter().any(|l| l.contains("shell-is-") && l.contains(&base) && !l.contains("echo"))), "the login shell ({base}) runs, not $SHELL");
        // Tab completes a command name in it (zsh and bash both do).
        for c in "ech".chars() {
            s.text(&c.to_string());
        }
        s.key("tab");
        assert!(wait(&|t| t.iter().rev().find(|l| !l.trim().is_empty()).is_some_and(|l| l.trim_end().ends_with("echo"))), "Tab completed ech to echo");
        s.call("(term-close)");
    }

    /// Every command menu's labels are drawn with each word capitalised
    /// (Kevin, 2026-11-14); a list of names keeps its spelling.
    #[test]
    fn menu_labels_are_drawn_in_title_case() {
        app::resize(1000, 700, 1.0);
        let mut s = Session::boot(None, &[]).expect("boot");
        let get = |s: &mut Session, f: &str| s.eval_to_string(f).unwrap();
        assert_eq!(get(&mut s, r#"(title-case "send C-c to the REPL")"#), "\"Send C-c To The REPL\"");
        assert_eq!(get(&mut s, r#"(title-case "show/hide ignored")"#), "\"Show/Hide Ignored\"");
        assert_eq!(get(&mut s, r#"(title-case "clear + send buffer")"#), "\"Clear + Send Buffer\"");
        // A named menu, as drawn: labels titled, the key column as it was.
        let drawn = get(&mut s, "(%item-labels (hash-table-ref *menus* :files) #t)");
        assert!(drawn.contains("Collapse All") && drawn.contains("Show/Hide Ignored\\ti"), "{drawn}");
        // The data the menu holds is unchanged — commands and tests name it.
        assert!(get(&mut s, "(%item-labels (hash-table-ref *menus* :files))").contains("collapse all"));
        // A list of names posted without TITLE keeps its spelling.
        assert!(get(&mut s, r#"(%item-labels (list (list "a.txt" #f)))"#).contains("a.txt"));
    }
}
