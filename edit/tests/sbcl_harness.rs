//! **SBCL in `edit`, as a person at the keyboard uses it** (Kevin,
//! 2026-12-12: "write a test harness for edit that tests the sbcl
//! integration the same way a human would; include typing lisp expressions
//! in a file and sending them. making sure completion and suggestions work.
//! also a full test of the repl"; then "modify it to use different
//! combinations so the test is different each time").
//!
//! The REAL `edit` binary runs in film mode (`EDIT_FILM_PORT`, src/film.rs):
//! its window hidden, its keys injected one at a time through the same code
//! the window's own key events take (`%inject-key`), with a real SBCL behind
//! it. What a test asserts is what a person would look at: the buffer, the
//! REPL's transcript and prompt, the echo line, the completion menu and the
//! dimmed suggestion. A frame is saved at each step, to
//! `target/tmp/edit-sbcl-harness/<test>/`, to look at when one fails.
//!
//! **Each run is different.** A seed decides how the person works -- vi or
//! not, how a scene finds its package, how much of a name is typed before
//! TAB and which key takes the menu's row, the numbers typed, the order of
//! keyword arguments, whether an answer comes with its blank or over lines,
//! how far a suggestion is typed through, how a break is left -- and the
//! ORDER of the REPL's steps. The seed is printed at the start and again
//! with a failure; `EDIT_HARNESS_SEED=N` runs that one again:
//!
//!     EDIT_HARNESS_SEED=1234 cargo test --release -p edit --test sbcl_harness
//!
//! The editor runs without the account's own config (`EDIT_INIT`): the
//! harness writes one, which keeps everything the editor would save inside
//! the test's directory. Suggestions come from a stand-in `claude` that
//! records each prompt it is sent and answers what the test chose, so the
//! whole path -- the pause, the process, the shaping, the ghost -- runs, and
//! what the model was told can be checked exactly.
//! `the_real_suggester_in_a_file_and_at_the_repl` asks the real one; it is
//! ignored by default, being slow, billed and not word-for-word repeatable:
//!
//!     cargo test --release -p edit --test sbcl_harness -- --ignored
//!
//! Every test is skipped, saying so, when `sbcl` is not on the PATH.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn sbcl_on_path() -> bool {
    Command::new("sbcl").arg("--version").output().is_ok_and(|o| o.status.success())
}

// ── The dice ─────────────────────────────────────────────────────────────

/// xorshift64*: no dependency, and the same run from the same seed.
struct Rng(u64);

impl Rng {
    /// From `EDIT_HARNESS_SEED`, else the clock; said either way.
    fn new(test: &str) -> (Rng, u64) {
        let seed = std::env::var("EDIT_HARNESS_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or_else(|| {
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
            (t.as_nanos() as u64 ^ (std::process::id() as u64) << 32) % 1_000_000
        });
        eprintln!("{test}: seed {seed} (EDIT_HARNESS_SEED={seed} runs it again)");
        (Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1), seed)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// lo..=hi.
    fn int(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % (hi - lo + 1) as u64) as i64
    }
    fn coin(&mut self) -> bool {
        self.next() & 1 == 1
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[(self.next() % xs.len() as u64) as usize]
    }
    fn shuffle<T>(&mut self, xs: &mut [T]) {
        for i in (1..xs.len()).rev() {
            let j = (self.next() % (i as u64 + 1)) as usize;
            xs.swap(i, j);
        }
    }
}

/// Says the seed again when the test fails, whatever failed.
struct SeedOnPanic(&'static str, u64);

impl Drop for SeedOnPanic {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("\n{} FAILED with seed {}: EDIT_HARNESS_SEED={} cargo test --release -p edit --test sbcl_harness {}\n", self.0, self.1, self.1, self.0);
        }
    }
}

// ── Text ─────────────────────────────────────────────────────────────────

/// A Scheme string literal.
fn sq(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A JSON string literal.
fn js(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn sh_quote(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"))
}

/// A written Scheme string's text, or None for anything else (#f).
fn unquote(v: &str) -> Option<String> {
    let inner = v.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut cs = inner.chars();
    while let Some(c) = cs.next() {
        if c == '\\' {
            match cs.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// `(x y z)` as Lisp prints a list of integers.
fn list_text(xs: &[i64]) -> String {
    format!("({})", xs.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" "))
}

/// A small verb library in the shape of cl-ray's: verbs with keywords and a
/// parameter block, exported from a package, and a user package that uses
/// it, which a scene file names in its mode line or its directory's rule.
const VERBS: &str = r#"(defpackage :shapes (:use :cl) (:export #:add-ball #:add-box))
(in-package :shapes)

(defun add-ball (&key (at '(0 0 0)) (radius 1) name)
  "Add a ball.

  :at      where, (x y z)
  :radius  how big"
  (declare (ignore name))
  (list :ball at radius))

(defun add-box (&key (size 1))
  "Add a box of SIZE."
  (list :box size))

(defpackage :shapes-user (:use :cl :shapes))
"#;

const ADD_BALL_HINT: &str = "(add-ball &key (at '(0 0 0)) (radius 1) name)";

// ── The editor ───────────────────────────────────────────────────────────

/// How a scene says it is in SHAPES-USER.
#[derive(Clone, Copy, Debug)]
enum PackageBy {
    ModeLine,
    DirectoryRule,
}

/// The `edit` under test, and the stand-in `claude` it asks.
struct Edit {
    child: Child,
    sock: TcpStream,
    dir: PathBuf,
    shots: PathBuf,
    shot: usize,
    seed: u64,
    vi: bool,
}

impl Edit {
    /// Start `edit FILE` in a fresh project, its config the harness's own:
    /// vi on or off, the scene's package by its mode line or a rule.
    /// REAL_CLAUDE: suggestions from the account's `claude`.
    fn start(name: &str, file: &str, seed: u64, vi: bool, package_by: PackageBy, real_claude: bool) -> Edit {
        let dir = std::env::temp_dir().join(format!("edit-sbcl-harness-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("scenes")).unwrap();
        std::fs::write(dir.join("verbs.lisp"), VERBS).unwrap();
        let scene = match package_by {
            PackageBy::ModeLine => ";;;; -*- Mode: Lisp; Package: SHAPES-USER -*-\n;;;; a scene\n\n(add-box :size 1)\n",
            PackageBy::DirectoryRule => ";;;; a scene, in SHAPES-USER by its directory's rule\n\n(add-box :size 1)\n",
        };
        std::fs::write(dir.join("scenes").join("scene.lisp"), scene).unwrap();
        let shots = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("edit-sbcl-harness").join(name);
        let _ = std::fs::remove_dir_all(&shots);
        std::fs::create_dir_all(&shots).unwrap();

        // The stand-in: one request a process, as the real one is asked; it
        // keeps the request and answers next.json, which the test writes.
        let stub = dir.join("claude-stub");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\nIFS= read -r line\nprintf '%s\\n' \"$line\" >> {prompts}\necho '{{\"type\":\"system\",\"subtype\":\"init\"}}'\ncat {next}\n",
                prompts = sh_quote(&dir.join("prompts.jsonl")),
                next = sh_quote(&dir.join("next.json")),
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let d = |f: &str| sq(&dir.join(f).to_string_lossy());
        let init = format!(
            r#";; The harness's config: nothing saved outside the test's directory.
(set! *suggest-file* {suggest})
(set! *suggest-log-file* #f)
(set! *agent-grants-file* {grants})
(set! *agent-session-file* {sessions})
(set! *theme-file* {theme})
(set! *sbcl-init* #f)
(set! *suggest-delay* 50)
(%editor-set-vi {vi})
{rule}
{bin}
;; What a person would look at, for the harness to read.
(define (harness-rows id)
  (let loop ((i (- (%pane-row-count id) 1)) (out '()))
    (if (< i 0) out (loop (- i 1) (cons (%pane-row-text id i) out)))))
(define (harness-transcript) (harness-rows 2))
(define (harness-count s)
  (let loop ((rows (harness-transcript)) (n 0))
    (cond ((null? rows) n) ((equal? s (car rows)) (loop (cdr rows) (+ n 1))) (else (loop (cdr rows) n)))))
(define (harness-saw? s) (positive? (harness-count s)))
(define (harness-count-prefix s)
  (let loop ((rows (harness-transcript)) (n 0))
    (cond ((null? rows) n) ((string-prefix? s (car rows)) (loop (cdr rows) (+ n 1))) (else (loop (cdr rows) n)))))
(define (harness-saw-prefix? s) (positive? (harness-count-prefix s)))
(define (harness-last-restart name)
  ;; The number of the newest break's NAME restart, as listed: "  N: [NAME] …".
  (let loop ((rows (reverse (harness-transcript))))
    (cond ((null? rows) #f)
          ((string-contains (car rows) (string-append ": [" name "]"))
           (string-trim-both (substring (car rows) 0 (string-contains (car rows) ":"))))
          (else (loop (cdr rows))))))
(define (harness-echo)
  (let ((n (%pane-row-count (mini-id)))) (if (zero? n) "" (%pane-row-text (mini-id) (- n 1)))))
(define (harness-buffer) (%text (%editor-text (editor-pane-id))))
(define (harness-buffer-name) (buffer-name (%editor-active-buffer (editor-pane-id))))
(define (harness-line)
  (let ((at (%editor-cursor (editor-pane-id))))
    (list-ref (string-split (harness-buffer) "\n") (car at))))
(define (harness-repl-line) (if (and *edit* (equal? (%edit :pane) 2)) (%edit :text) #f))
(define (harness-menu)
  (cond (*editor-comp* (%state-ref *editor-comp* :cands))
        ((and *edit* (%edit :comp)) (%comp :cands))
        (else #f)))
(define (harness-ghost) (or (%editor-ghost (editor-pane-id)) (%pane-ghost 2)))
(define (harness-vi) (%text (%editor-vi-mode (editor-pane-id))))
(define (harness-idle?) (and (sbcl-running?) (zero? (sbcl-sends-running))))
"#,
            suggest = d("suggest.scm"),
            grants = d("agent-grants.scm"),
            sessions = d("agent-sessions.scm"),
            theme = d("theme.scm"),
            vi = if vi { 1 } else { 0 },
            rule = match package_by {
                PackageBy::DirectoryRule => format!("(set! *lisp-file-packages* (list (cons {} \"SHAPES-USER\")))", d("scenes")),
                PackageBy::ModeLine => String::new(),
            },
            bin = if real_claude { String::new() } else { format!("(set! *suggest-bin* {})", d("claude-stub")) },
        );
        std::fs::write(dir.join("init.scm"), init).unwrap();

        // A free port, asked of the system and let go, can be taken before
        // edit listens on it -- the other harness test, and the Swank each
        // one starts, ask the same way (2026-12-13: "film: cannot listen",
        // and the harness talked to whoever had it). Edit then exits before
        // it greets: start it again on another.
        for attempt in 1..=5 {
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let log = std::fs::File::create(dir.join("edit.log")).unwrap();
            let mut child = Command::new(env!("CARGO_BIN_EXE_edit"))
                .arg(file)
                .current_dir(&dir)
                .env("EDIT_FILM_PORT", port.to_string())
                .env("EDIT_FILM_SIZE", "1400x900")
                .env("EDIT_INIT", dir.join("init.scm"))
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .expect("edit starts");
            let t0 = Instant::now();
            let sock = loop {
                if child.try_wait().ok().flatten().is_some() {
                    break None;
                }
                match TcpStream::connect(("127.0.0.1", port)) {
                    Ok(s) => break Some(s),
                    Err(_) if t0.elapsed() < Duration::from_secs(30) => std::thread::sleep(Duration::from_millis(50)),
                    Err(e) => panic!("edit did not open its film port: {e}"),
                }
            };
            let Some(sock) = sock else { continue };
            sock.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
            let mut ed = Edit { child, sock, dir: dir.clone(), shots: shots.clone(), shot: 0, seed, vi };
            match ed.greeting() {
                Ok(()) => return ed,
                Err(e) => {
                    let _ = ed.child.kill();
                    eprintln!("edit did not greet on port {port} (attempt {attempt}): {e}");
                }
            }
        }
        panic!("edit did not start in five tries: see {}", dir.join("edit.log").display());
    }

    /// The prompt edit opens its film port with; Err when what answered was
    /// not edit.
    fn greeting(&mut self) -> Result<(), String> {
        let mut data = String::new();
        let mut buf = [0u8; 1 << 16];
        while !data.ends_with("edit> ") {
            let n = self.sock.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("closed".into());
            }
            data.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        Ok(())
    }

    fn read_reply(&mut self) -> String {
        let mut data = String::new();
        let mut buf = [0u8; 1 << 16];
        while !data.ends_with("edit> ") {
            let n = self.sock.read(&mut buf).expect("edit answers");
            assert!(n > 0, "edit closed the connection: see {}", self.dir.join("edit.log").display());
            data.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        data.trim_end_matches("edit> ").trim().to_string()
    }

    /// Evaluate FORM in the editor; its answer, `=> …` or `error: …`.
    fn eval(&mut self, form: &str) -> String {
        self.sock.write_all(format!("{form}\n\n").as_bytes()).unwrap();
        self.read_reply()
    }

    /// FORM's value, written; an error fails the test.
    fn value(&mut self, form: &str) -> String {
        let r = self.eval(form);
        match r.strip_prefix("=> ") {
            Some(v) => v.to_string(),
            None => panic!("{form}: {r}"),
        }
    }

    /// A string value, read back as the string itself.
    fn string(&mut self, form: &str) -> String {
        let v = self.value(form);
        unquote(&v).unwrap_or_else(|| panic!("{form}: not a string: {v}"))
    }

    fn count(&mut self, row: &str) -> usize {
        self.value(&format!("(harness-count {})", sq(row))).parse().unwrap()
    }

    /// One key, as the window would deliver it: "a", "(", "return", "C-x".
    fn key(&mut self, k: &str) {
        let r = self.eval(&format!("(%inject-key {})", sq(k)));
        assert!(!r.starts_with("error"), "{k}: {r}");
    }

    fn keys(&mut self, ks: &[&str]) {
        for k in ks {
            self.key(k);
        }
    }

    /// TEXT typed, a key a character.
    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            match c {
                '\n' => self.key("return"),
                c => self.key(&c.to_string()),
            }
        }
    }

    /// Wait for FORM to be true, as a person waits for the screen to change.
    fn wait(&mut self, form: &str, what: &str, secs: u64) {
        let t0 = Instant::now();
        loop {
            if self.value(form) == "#t" {
                return;
            }
            if t0.elapsed() > Duration::from_secs(secs) {
                self.snap("timed-out");
                let t = self.value("(harness-transcript)");
                let e = self.value("(harness-echo)");
                panic!(
                    "seed {}: waited {secs}s for {what} ({form})\n  transcript: {t}\n  echo: {e}\n  frames: {}",
                    self.seed,
                    self.shots.display()
                );
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    /// Wait for one more transcript row reading ROW than BEFORE.
    fn wait_row(&mut self, row: &str, before: usize, what: &str) {
        self.wait(&format!("(> (harness-count {}) {before})", sq(row)), &format!("{what}: {row}"), 20);
    }

    /// Save the frame as it is now, numbered in order.
    fn snap(&mut self, name: &str) {
        self.shot += 1;
        let path = self.shots.join(format!("{:02}-{name}.png", self.shot));
        self.eval(&format!("(%screenshot-raw {})", sq(&path.to_string_lossy())));
    }

    fn line(&mut self) -> String {
        self.string("(harness-line)")
    }
    fn repl_line(&mut self) -> String {
        self.string("(harness-repl-line)")
    }
    fn prompt(&mut self) -> String {
        self.string("(repl-prompt)")
    }
    fn ghost(&mut self) -> Option<String> {
        unquote(&self.value("(harness-ghost)"))
    }
    fn menu(&mut self) -> Vec<String> {
        let v = self.value("(harness-menu)");
        v.trim_matches(|c| c == '(' || c == ')').split('"').filter(|s| !s.trim().is_empty()).map(String::from).collect()
    }

    /// What the stand-in `claude` answers next.
    fn answer_next(&mut self, text: &str) {
        std::fs::write(
            self.dir.join("next.json"),
            format!("{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":{}}}\n", js(text)),
        )
        .unwrap();
    }

    /// The last prompt the stand-in was sent, as its JSON line.
    fn last_prompt(&self) -> String {
        std::fs::read_to_string(self.dir.join("prompts.jsonl")).unwrap_or_default().lines().last().unwrap_or_default().to_string()
    }

    /// Answer the "Start sbcl? (y/n)" a first send asks, and wait for SBCL.
    fn answer_start_sbcl(&mut self) {
        self.wait("(and *edit* (equal? (%edit :pane) (mini-id)) (string-prefix? \"Start sbcl\" (%edit :prompt)))", "the start-SBCL question", 10);
        self.snap("start-sbcl-asked");
        self.type_text("y");
        self.key("return");
        self.wait("(sbcl-running?)", "SBCL to start", 30);
    }

    /// Open FILE (relative to the project) as a person does: C-x C-f, its
    /// path, return.
    fn find_file(&mut self, file: &str) {
        self.keys(&["C-x", "C-f"]);
        self.wait("(and *edit* (equal? (%edit :pane) (mini-id)))", "the find-file prompt", 10);
        // The prompt is filled with a directory: clear it, type the path.
        self.keys(&["C-a", "C-k"]);
        let path = self.dir.join(file).to_string_lossy().into_owned();
        self.type_text(&path);
        self.key("return");
        let base = Path::new(file).file_name().unwrap().to_string_lossy().into_owned();
        self.wait(&format!("(equal? (harness-buffer-name) {})", sq(&base)), file, 10);
    }

    /// The menu up: walk to WANT with down, take it with KEY (return or tab).
    fn take_from_menu(&mut self, want: &str, key: &str) {
        let menu = self.menu();
        let at = menu.iter().position(|m| m == want).unwrap_or_else(|| panic!("seed {}: {want} not in the menu {menu:?}", self.seed));
        for _ in 0..at {
            self.key("down");
        }
        self.key(key);
    }

    // The editor's own keys, with vi or without.

    /// A new line at the end of the buffer, typing into it.
    fn new_line_at_end(&mut self) {
        if self.vi {
            self.keys(&["G", "o"]);
        } else {
            self.keys(&["M-S-.", "return"]);
        }
    }
    /// Done typing, before a send: vi's Escape; nothing without vi.
    fn done_typing(&mut self) {
        if self.vi {
            self.key("escape");
        }
    }
    /// Back to typing at the end of the line (before its closing bracket):
    /// vi's A, or C-e.
    fn before_line_end(&mut self) {
        if self.vi {
            self.key("A");
        } else {
            self.key("C-e");
        }
        self.key("left");
    }
    /// Onto the line's first name: vi's 0 l, or C-a right.
    fn onto_first_name(&mut self) {
        if self.vi {
            self.keys(&["escape", "0", "l"]);
        } else {
            self.keys(&["C-a", "right"]);
        }
    }
}

impl Drop for Edit {
    fn drop(&mut self) {
        // The SBCL the editor started ends with it; a killed editor would
        // leave it running.
        let _ = self.sock.write_all(b"(sbcl-stop)\n\n");
        std::thread::sleep(Duration::from_millis(200));
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

macro_rules! need_sbcl {
    () => {
        if !sbcl_on_path() {
            eprintln!("sbcl is not on the PATH: skipped");
            return;
        }
    };
}

/// add-ball's arguments, drawn: where, and maybe how big, in either order.
struct Ball {
    at: [i64; 3],
    radius: Option<i64>,
    radius_first: bool,
}

impl Ball {
    fn draw(rng: &mut Rng) -> Ball {
        Ball {
            at: [rng.int(-9, 9), rng.int(-9, 9), rng.int(-9, 9)],
            radius: rng.coin().then(|| rng.int(2, 9)),
            radius_first: rng.coin(),
        }
    }
    /// As typed after `(add-ball `.
    fn args(&self) -> String {
        let at = format!(":at '{}", list_text(&self.at));
        match self.radius {
            None => at,
            Some(r) if self.radius_first => format!(":radius {r} {at}"),
            Some(r) => format!("{at} :radius {r}"),
        }
    }
    /// What SBCL answers the call with.
    fn value(&self) -> String {
        format!("=> (:BALL {} {})", list_text(&self.at), self.radius.unwrap_or(1))
    }
    /// What C-x C-e answers just before the closing bracket: the last
    /// argument.
    fn last_value(&self) -> String {
        match self.radius {
            Some(r) if !self.radius_first => format!("=> {r}"),
            _ => format!("=> {}", list_text(&self.at)),
        }
    }
}

/// A Lisp file, as one is worked in -- every choice drawn from the seed:
/// the verbs loaded with C-c C-b, a scene opened with C-x C-f (in
/// SHAPES-USER by its mode line or its directory's rule), and in it, with
/// vi's keys or without: a verb by TAB (a drawn part of its name typed, the
/// row walked to and taken by return or tab), the argument hint, drawn
/// arguments sent with C-M-x and the last of them with C-x C-e, a
/// suggestion (answered with or without its blank, typed through or not)
/// taken with TAB and one dropped with C-g, M-. to a definition, and a drawn
/// error sent from the file, a break the REPL serves and left a drawn way.
#[test]
fn a_lisp_file_typed_and_sent_with_completion_and_suggestions() {
    need_sbcl!();
    let (mut rng, seed) = Rng::new("a_lisp_file_typed_and_sent_with_completion_and_suggestions");
    let _said = SeedOnPanic("a_lisp_file_typed_and_sent_with_completion_and_suggestions", seed);
    let vi = rng.coin();
    let package_by = if rng.coin() { PackageBy::ModeLine } else { PackageBy::DirectoryRule };
    eprintln!("  vi {vi}, the scene's package by {package_by:?}");
    let mut ed = Edit::start("file", "verbs.lisp", seed, vi, package_by, false);
    assert_eq!(ed.string("(harness-vi)"), if vi { "NORMAL" } else { "" });
    ed.snap("verbs-open");

    // C-c C-b: the whole file. The first send starts SBCL, unasked (the
    // default; the REPL's test answers the question instead).
    ed.keys(&["C-c", "C-b"]);
    ed.wait("(sbcl-running?)", "SBCL to start", 30);
    ed.wait("(harness-saw-prefix? \"=> #<PACKAGE \\\"SHAPES-USER\\\">\")", "the file's last value", 30);

    ed.find_file("scenes/scene.lisp");
    assert_eq!(ed.string("(lisp-buffer-package)"), "SHAPES-USER");

    // A verb by TAB: some of its name, then the menu.
    let ball = Ball::draw(&mut rng);
    let typed = *rng.pick(&["add-b", "add-ba", "add-bal", "ad"]);
    let accept = *rng.pick(&["return", "tab"]);
    eprintln!("  typed {typed:?} then TAB, took the row with {accept}; arguments {}", ball.args());
    ed.new_line_at_end();
    ed.type_text(&format!("({typed}"));
    ed.key("tab");
    ed.snap("completion-menu");
    ed.take_from_menu("add-ball", accept);
    assert_eq!(ed.line(), "(add-ball)", "the name taken, the bracket typed paired");
    ed.type_text(" ");
    ed.wait(&format!("(equal? {} (harness-echo))", sq(ADD_BALL_HINT)), "the argument hint", 5);
    ed.snap("argument-hint");
    ed.type_text(&ball.args());
    assert_eq!(ed.line(), format!("(add-ball {})", ball.args()));
    ed.done_typing();
    let n = ed.count(&ball.value());
    ed.key("C-M-x");
    ed.wait_row(&ball.value(), n, "C-M-x");
    // C-x C-e before the closing bracket: the last argument.
    ed.before_line_end();
    let n = ed.count(&ball.last_value());
    ed.keys(&["C-x", "C-e"]);
    ed.wait_row(&ball.last_value(), n, "C-x C-e");
    ed.done_typing();

    // A suggestion, drawn: its arguments, its blank or none, over lines or
    // not, typed through or not; told the verb's signature and documentation;
    // taken with TAB.
    ed.key("M-i");
    assert_eq!(ed.value("(suggest-on?)"), "#t");
    let sball = Ball::draw(&mut rng);
    let blank = rng.coin();
    let answer = format!("{}{})", if blank { " " } else { "" }, sball.args());
    let shown = format!(" {}", sball.args());
    let through = if rng.coin() { rng.int(1, 4) as usize } else { 0 };
    eprintln!("  suggestion {answer:?} (blank {blank}), typed through {through}");
    ed.answer_next(&answer);
    ed.new_line_at_end();
    ed.type_text("(add-ball");
    ed.wait("(and (harness-ghost) #t)", "a suggestion to show", 20);
    assert_eq!(ed.ghost().as_deref(), Some(shown.as_str()), "shown with its blank, without the bracket the line has");
    let asked = ed.last_prompt();
    assert!(asked.contains("Defined in the running Lisp:"), "{asked}");
    assert!(asked.contains(&format!("{ADD_BALL_HINT}\\nAdd a ball.")), "{asked}");
    assert!(asked.contains("scene.lisp (lisp)"), "{asked}");
    ed.snap("suggestion-shown");
    if through > 0 {
        let part: String = shown.chars().take(through).collect();
        ed.type_text(&part);
        assert_eq!(ed.ghost().as_deref(), Some(&shown[part.len()..]), "typed through");
    }
    ed.key("tab");
    assert_eq!(ed.line(), format!("(add-ball {})", sball.args()));
    assert_eq!(ed.ghost(), None);
    ed.done_typing();
    if !vi {
        ed.key("left"); // TAB left the cursor past the bracket
    }
    let n = ed.count(&sball.value());
    ed.key("C-M-x");
    ed.wait_row(&sball.value(), n, "the suggested form");
    // The blank's rule, as the running SBCL says: after a package's name,
    // glued; after a verb, a blank. Asked with SBCL free.
    ed.wait("(harness-idle?)", "SBCL to be idle", 10);
    assert_eq!(ed.string("(lisp-keyword-spacing \"(shapes\" \":add-box\")"), ":add-box");
    assert_eq!(ed.string("(lisp-keyword-spacing \"(add-ball\" \":at 1\")"), " :at 1");

    // One dropped: C-g takes it away and keeps what was typed.
    let size = rng.int(2, 99);
    ed.answer_next(&format!(" :size {size})"));
    ed.new_line_at_end();
    ed.type_text("(add-box");
    ed.wait("(and (harness-ghost) #t)", "a second suggestion", 20);
    ed.key("C-g");
    assert_eq!(ed.ghost(), None);
    assert_eq!(ed.line(), "(add-box)");
    ed.key("M-i");
    assert_eq!(ed.value("(suggest-on?)"), "#f");

    // M-. on the verb: its definition, in verbs.lisp.
    ed.onto_first_name();
    ed.key("M-.");
    ed.wait("(equal? (harness-buffer-name) \"verbs.lisp\")", "M-. to the definition", 10);
    assert!(ed.line().starts_with("(defun add-box"), "{}", ed.line());
    ed.snap("m-dot");

    // A drawn error sent from the file is a break: its message and restarts
    // in the transcript, the REPL's prompt a level down in the scene's
    // package, and left a drawn way at the REPL.
    ed.find_file("scenes/scene.lisp");
    let (form, said) = *rng.pick(&[
        ("(add-ball :radius", "error: odd number of &KEY arguments"),
        ("(add-box :size (car 5", "error: The value 5 is not of type LIST"),
        ("(add-ball :at (/ 1 0", "error: arithmetic error DIVISION-BY-ZERO signalled"),
    ]);
    let leave = *rng.pick(&["a", ":abort", ":top"]);
    eprintln!("  error {form:?}, left with {leave:?}");
    ed.new_line_at_end();
    ed.type_text(form);
    ed.done_typing();
    let n: usize = ed.value(&format!("(harness-count-prefix {})", sq(said))).parse().unwrap();
    ed.key("C-M-x");
    ed.wait(&format!("(> (harness-count-prefix {}) {n})", sq(said)), "the error", 20);
    ed.snap("error-from-file");
    ed.keys(&["C-c", "C-z"]);
    assert_eq!(ed.prompt(), "SHAPES-USER[1]> ", "the break is in the package the form was sent in");
    ed.type_text(leave);
    if leave != "a" {
        ed.key("return");
    }
    ed.wait("(not (string-contains (repl-prompt) \"[\"))", "the break to be left", 10);
    ed.snap("break-left");
}

/// What the REPL test keeps of where it is: the package, the lines entered
/// (the history), and a form still open.
struct Repl {
    package: &'static str,
    history: Vec<String>,
    pending: String,
}

impl Repl {
    fn prompt(&self) -> String {
        format!("{}> ", self.package)
    }
    fn break_prompt(&self) -> String {
        format!("{}[1]> ", self.package)
    }
}

/// A line typed at the REPL and entered, kept as its history keeps it.
fn enter(ed: &mut Edit, repl: &mut Repl, line: &str) {
    ed.type_text(line);
    ed.key("return");
    let src = format!("{}{line}", repl.pending);
    let open = src.matches('(').count() > src.matches(')').count();
    if open {
        repl.pending = format!("{src}\n");
    } else {
        repl.pending.clear();
        repl.history.push(src);
    }
}

/// The steps the REPL test is made of. Each leaves the REPL at its top
/// level, so any order is one a person could have worked in.
#[derive(Clone, Copy, Debug)]
enum Step {
    Arithmetic,
    Output,
    TwoLines,
    History,
    Break,
    UseValue,
    Interrupt,
    Complete,
    Suggest,
    SuggestDropped,
}

fn repl_step(step: Step, ed: &mut Edit, repl: &mut Repl, rng: &mut Rng) {
    match step {
        Step::Arithmetic => {
            let (a, b) = (rng.int(-500, 500), rng.int(-500, 500));
            let (op, v) = *rng.pick(&[("+", a + b), ("-", a - b), ("*", a * b)]);
            let line = format!("({op} {a} {b})");
            let want = format!("=> {v}");
            let n = ed.count(&want);
            enter(ed, repl, &line);
            ed.wait_row(&want, n, "arithmetic");
            assert!(ed.value(&format!("(harness-saw? {})", sq(&format!("{}{line}", repl.prompt())))) == "#t", "the line, under its prompt");
        }
        Step::Output => {
            let word = rng.pick(&["hello", "fallingwater", "lisp", "ray"]).to_string();
            let tag = format!(":said-{}", rng.int(0, 999));
            let n = ed.count(&word);
            let want = format!("=> {}", tag.to_uppercase());
            enter(ed, repl, &format!("(progn (format t \"{word}~%\") {tag})"));
            ed.wait_row(&want, 0, "the value after output");
            assert!(ed.count(&word) > n, "what it printed");
        }
        Step::TwoLines => {
            let xs: Vec<i64> = (0..rng.int(2, 6)).map(|_| rng.int(0, 99)).collect();
            let split = rng.int(1, xs.len() as i64 - 1) as usize;
            let first = format!("(list {}", xs[..split].iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" "));
            let second = format!("{})", xs[split..].iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" "));
            let want = format!("=> {}", list_text(&xs));
            let n = ed.count(&want);
            let width = repl.prompt().len();
            enter(ed, repl, &first);
            assert_eq!(ed.prompt(), " ".repeat(width), "an open form continues under the prompt");
            enter(ed, repl, &second);
            ed.wait_row(&want, n, "the form over two lines");
        }
        Step::History => {
            if repl.history.is_empty() {
                enter(ed, repl, "(+ 40 2)");
                ed.wait("(harness-saw? \"=> 42\")", "a line for the history", 20);
            }
            let ups = rng.int(1, repl.history.len().min(4) as i64) as usize;
            for _ in 0..ups {
                ed.key("up");
            }
            let want = repl.history[repl.history.len() - ups].clone();
            let got = ed.repl_line();
            if got != want {
                let kept = ed.value("*repl-history*");
                panic!("seed {}: up {ups} times: {got:?}, not {want:?}\n  the editor's history: {kept}\n  the test's: {:?}", ed.seed, repl.history);
            }
            if ups > 1 && rng.coin() {
                ed.key("down");
                assert_eq!(ed.repl_line(), repl.history[repl.history.len() - ups + 1], "and down once");
            }
            ed.key("C-g");
            assert_eq!(ed.repl_line(), "", "C-g clears the line");
        }
        Step::Break => {
            let v = rng.int(2, 99);
            let (a, b) = (rng.int(0, 50), rng.int(0, 50));
            let leave = *rng.pick(&["a", ":abort", ":top"]);
            enter(ed, repl, &format!("(car {v})"));
            ed.wait(
                &format!("(harness-saw? {})", sq(&format!("error: The value {v} is not of type LIST when binding LIST"))),
                "the error",
                20,
            );
            assert_eq!(ed.prompt(), repl.break_prompt());
            ed.snap("repl-break");
            let want = format!("=> {}", a + b);
            let n = ed.count(&want);
            enter(ed, repl, &format!("(+ {a} {b})"));
            ed.wait_row(&want, n, "a value inside the break");
            if leave == "a" {
                ed.type_text("a");
                repl.history.push(":abort".into());
            } else {
                enter(ed, repl, leave);
            }
            ed.wait(&format!("(equal? (repl-prompt) {})", sq(&repl.prompt())), "the break to be left", 10);
        }
        Step::UseValue => {
            // USE-VALUE's value is typed at its own prompt -- the hint and
            // the suggester ask nothing of SBCL meanwhile, or what they asked
            // would be taken for the value.
            let k = rng.int(0, 100);
            let (a, b) = (rng.int(1, 12), rng.int(1, 12));
            enter(ed, repl, &format!("(+ {k} nope)"));
            ed.wait("(harness-saw-prefix? \"error: The variable NOPE is unbound.\")", "the unbound variable", 20);
            ed.wait("(and (harness-last-restart \"USE-VALUE\") #t)", "the USE-VALUE restart", 5);
            let num = ed.string("(harness-last-restart \"USE-VALUE\")");
            ed.type_text(&num);
            repl.history.push(num.clone());
            ed.wait("(equal? (repl-prompt) \"USE-VALUE value> \")", "USE-VALUE's prompt", 10);
            ed.snap("use-value-asked");
            let want = format!("=> {}", k + a * b);
            let n = ed.count(&want);
            enter(ed, repl, &format!("(* {a} {b})"));
            ed.wait_row(&want, n, "the original form's value");
            assert_eq!(ed.prompt(), repl.prompt());
        }
        Step::Interrupt => {
            let runaway = *rng.pick(&["(loop)", "(loop for i from 0 do (sqrt i))", "(do () (nil))"]);
            enter(ed, repl, runaway);
            ed.wait("(positive? (sbcl-sends-running))", "the runaway to be running", 5);
            std::thread::sleep(Duration::from_millis(rng.int(50, 400) as u64));
            ed.key("M-x");
            ed.type_text("remote-interrupt");
            ed.key("return");
            ed.wait(&format!("(equal? (repl-prompt) {})", sq(&repl.break_prompt())), "the interrupt's break", 20);
            ed.snap("interrupted");
            ed.keys(&["C-c", "C-z"]);
            ed.type_text("a");
            repl.history.push(":abort".into());
            ed.wait(&format!("(equal? (repl-prompt) {})", sq(&repl.prompt())), "the interrupt's break to be left", 10);
            let size = rng.int(1, 9);
            let want = format!("=> (:BOX {size})");
            let n = ed.count(&want);
            enter(ed, repl, &format!("(shapes:add-box :size {size})"));
            ed.wait_row(&want, n, "SBCL still there");
        }
        Step::Complete => {
            let ball = Ball::draw(rng);
            let typed = *rng.pick(&["add-b", "add-ba", "add-bal", "ad"]);
            let accept = *rng.pick(&["return", "tab"]);
            ed.type_text(&format!("({typed}"));
            ed.key("tab");
            ed.snap("repl-completion-menu");
            ed.take_from_menu("add-ball", accept);
            assert_eq!(ed.repl_line(), "(add-ball");
            ed.type_text(" ");
            ed.wait(&format!("(equal? {} (harness-echo))", sq(ADD_BALL_HINT)), "the argument hint at the REPL", 5);
            let line = format!("{})", ball.args());
            let want = ball.value();
            let n = ed.count(&want);
            ed.type_text(&line);
            let whole = ed.repl_line();
            ed.key("return");
            repl.history.push(whole);
            ed.wait_row(&want, n, "the verb's value");
        }
        Step::Suggest => {
            // Asked at the line's end, told the REPL's earlier lines and the
            // verb's signature; an answer over lines shows on one; typed
            // through or not; TAB takes it, return runs it.
            let size = rng.int(2, 99);
            let blank = rng.coin();
            let lines = rng.coin();
            let answer = format!("{}:size{}{size})", if blank { " " } else { "" }, if lines { "\n   " } else { " " });
            let shown = format!(" :size {size})");
            eprintln!("    suggestion {answer:?}");
            ed.key("M-i");
            ed.answer_next(&answer);
            ed.type_text("(add-box");
            ed.wait("(and (harness-ghost) #t)", "a suggestion at the REPL", 20);
            assert_eq!(ed.ghost().as_deref(), Some(shown.as_str()));
            let asked = ed.last_prompt();
            assert!(asked.contains("file: the REPL (lisp)"), "{asked}");
            assert!(asked.contains("(add-box &key (size 1))\\nAdd a box of SIZE."), "{asked}");
            if let Some(last) = repl.history.last() {
                let last = js(last);
                assert!(asked.contains(&format!("{}\\n", &last[1..last.len() - 1])), "the REPL's last line: {asked}");
            }
            ed.snap("repl-suggestion-shown");
            let through = rng.int(0, 4) as usize;
            if through > 0 {
                let part: String = shown.chars().take(through).collect();
                ed.type_text(&part);
                assert_eq!(ed.ghost().as_deref(), Some(&shown[part.len()..]), "typed through");
            }
            ed.key("tab");
            assert_eq!(ed.repl_line(), format!("(add-box :size {size})"));
            ed.key("M-i");
            let want = format!("=> (:BOX {size})");
            let n = ed.count(&want);
            ed.key("return");
            repl.history.push(format!("(add-box :size {size})"));
            ed.wait_row(&want, n, "the suggested line's value");
        }
        Step::SuggestDropped => {
            ed.key("M-i");
            ed.answer_next(&format!(" :radius {})", rng.int(1, 9)));
            ed.type_text("(add-ball");
            ed.wait("(and (harness-ghost) #t)", "a suggestion to drop", 20);
            ed.key("C-g");
            assert_eq!(ed.ghost(), None);
            assert_eq!(ed.repl_line(), "(add-ball", "C-g dropped only the suggestion");
            ed.key("C-g");
            assert_eq!(ed.repl_line(), "");
            ed.key("M-i");
        }
    }
}

/// The REPL, typed at, its steps in an order drawn from the seed: values,
/// output, a form over two lines, the history walked, a break (an
/// expression inside it, left a drawn way), USE-VALUE's value at its own
/// prompt, a runaway stopped by M-x remote-interrupt; then in-package, and
/// TAB, the hint and suggestions (taken, typed through, dropped) in the
/// REPL's own package, mixed with more of the first kind. The first send
/// asks whether to start SBCL, and is answered y.
#[test]
fn the_repl_typed_at() {
    need_sbcl!();
    let (mut rng, seed) = Rng::new("the_repl_typed_at");
    let _said = SeedOnPanic("the_repl_typed_at", seed);
    let mut ed = Edit::start("repl", "verbs.lisp", seed, rng.coin(), PackageBy::ModeLine, false);
    ed.value("(set! *ask-backend-on-send* #t)");
    ed.keys(&["C-c", "C-b"]);
    ed.answer_start_sbcl();
    ed.wait("(harness-saw-prefix? \"=> #<PACKAGE \\\"SHAPES-USER\\\">\")", "the verbs to load", 30);

    ed.keys(&["C-c", "C-z"]);
    ed.wait("(equal? (%typing-pane) 2)", "the REPL to take the keyboard", 5);
    let mut repl = Repl { package: "CL-USER", history: Vec::new(), pending: String::new() };
    assert_eq!(ed.prompt(), repl.prompt());

    // Before in-package: the steps that need no verbs, drawn and ordered.
    let mut anywhere = vec![Step::Arithmetic, Step::Output, Step::TwoLines, Step::History, Step::Break, Step::UseValue, Step::Interrupt];
    rng.shuffle(&mut anywhere);
    let cut = rng.int(1, anywhere.len() as i64 - 1) as usize;
    let (before, after) = anywhere.split_at(cut);
    let mut later: Vec<Step> = after.to_vec();
    later.extend([Step::Complete, Step::Suggest, Step::SuggestDropped]);
    if rng.coin() {
        later.push(*rng.pick(&[Step::Complete, Step::Suggest, Step::History]));
    }
    rng.shuffle(&mut later);
    eprintln!("  in CL-USER: {before:?}\n  in SHAPES-USER: {later:?}");
    for step in before {
        repl_step(*step, &mut ed, &mut repl, &mut rng);
    }
    ed.snap("before-in-package");

    enter(&mut ed, &mut repl, "(in-package :shapes-user)");
    repl.package = "SHAPES-USER";
    ed.wait("(equal? (repl-prompt) \"SHAPES-USER> \")", "the prompt to follow the package", 20);
    for step in &later {
        repl_step(*step, &mut ed, &mut repl, &mut rng);
    }
    ed.snap("after-everything");
}

/// A file the SLIME tools are tried on (swank-plan W4–W7): a macro taking
/// a body, a leaf and its caller, and a function that breaks.
const TOOLS: &str = "(in-package :shapes)

(defmacro twice (&body body) `(progn ,@body ,@body))

(defun leaf (x) (* x x))

(defun caller (y)
  (+ 1 (leaf y)))

(defun breaks (n)
  (declare (optimize (debug 2)))
  (let ((half n))
    (car half)))
";

/// What the tools test does, each step leaving tools.lisp on screen and
/// SBCL at its top level, so any order is one a person could work in.
#[derive(Clone, Copy, Debug)]
enum Tool {
    Debugger,
    WhoCalls,
    Inspect,
    Macroexpand,
    Trace,
}

impl Edit {
    /// The cursor on line LINE (0-based) of the buffer, COL characters in:
    /// where a person would click. Keys move it as the editor's own keys do
    /// in vi or not; this is the one place the harness does not type.
    fn put_cursor(&mut self, line: usize, col: usize) {
        self.eval(&format!("(%editor-goto-line (editor-pane-id) {line})"));
        for _ in 0..col {
            self.key("right");
        }
    }
    fn page_says(&mut self, text: &str) -> bool {
        self.value(&format!("(and (string-contains (harness-buffer) {}) #t)", sq(text))) == "#t"
    }
}

fn tool_step(tool: Tool, ed: &mut Edit, rng: &mut Rng) {
    match tool {
        // W4: a call that breaks, sent from the file; C-h e is the
        // debugger; v goes to the call's source; a leaves.
        Tool::Debugger => {
            let n: usize = ed.value("(harness-count-prefix \"error: \")").parse().unwrap();
            ed.new_line_at_end();
            ed.type_text("(breaks 4)");
            ed.done_typing();
            ed.key("C-M-x");
            ed.wait(&format!("(> (harness-count-prefix \"error: \") {n})"), "the break", 20);
            ed.keys(&["C-h", "e"]);
            ed.wait("(debugger-showing?)", "the debugger's page", 10);
            assert!(ed.page_says("BREAKS"), "the call is listed: {}", ed.value("(harness-buffer)"));
            ed.snap("debugger");
            ed.key("v");
            ed.wait("(equal? (harness-buffer-name) \"tools.lisp\")", "the call's source", 10);
            let line = ed.line();
            assert!(line.contains("(car half)") || line.contains("(defun breaks") || line.contains("(let ((half"), "at the call: {line:?}");
            ed.keys(&["C-h", "e"]);
            ed.wait("(debugger-showing?)", "the debugger again", 10);
            ed.key("a");
            ed.wait("(zero? *sbcl-level*)", "the break to be left", 10);
            ed.find_file("tools.lisp");
        }
        // W5: who calls LEAF -- CALLER, and RET goes to the call, not to
        // CALLER's defun; M-, comes back.
        Tool::WhoCalls => {
            ed.put_cursor(4, 7);
            ed.keys(&["C-c", "C-w", "c"]);
            ed.wait("(and *edit* (equal? (%edit :pane) (mini-id)) (string-prefix? \"1 calls of leaf\" (%edit :prompt)))", "the callers", 10);
            ed.snap("who-calls");
            let menu = ed.menu();
            assert!(menu.first().is_some_and(|m| m.contains("CALLER")), "{menu:?}");
            let row = menu[0].clone();
            let key = *rng.pick(&["return", "tab"]);
            ed.take_from_menu(&row, key);
            if ed.value("(and *edit* (equal? (%edit :pane) (mini-id)) #t)") == "#t" {
                ed.key("return");
            }
            ed.wait("(and (string-contains (harness-line) \"(leaf y)\") #t)", "the call", 10);
            assert_eq!(ed.value("(cadr (%editor-cursor (editor-pane-id)))"), "7", "on (leaf y), not the defun");
            ed.key("M-,");
            ed.wait("(string-prefix? \"(defun leaf\" (harness-line))", "back from the call", 10);
        }
        // W6: an object inspected, a part of it, back and forward, and out.
        Tool::Inspect => {
            ed.keys(&["C-c", "S-i"]);
            ed.wait("(and *edit* (equal? (%edit :pane) (mini-id)) (string-prefix? \"Inspect\" (%edit :prompt)))", "the inspect prompt", 10);
            ed.keys(&["C-a", "C-k"]);
            ed.type_text("(list \"hello\" (make-hash-table))");
            ed.key("return");
            ed.wait("(inspector-showing?)", "the inspector", 10);
            let list = ed.value("(car *inspector*)");
            ed.snap("inspector");
            // The string's part, as a click on it.
            ed.eval("(inspector-part (inspector-part-named \"hello\"))");
            ed.wait(&format!("(not (equal? (car *inspector*) {list}))"), "into the string", 10);
            let string = ed.value("(car *inspector*)");
            ed.key("l");
            ed.wait(&format!("(equal? (car *inspector*) {list})"), "back to the list", 10);
            ed.key("r");
            ed.wait(&format!("(equal? (car *inspector*) {string})"), "forward to the string", 10);
            ed.find_file("tools.lisp");
        }
        // W7: a use of the macro expanded once, in its page.
        Tool::Macroexpand => {
            ed.new_line_at_end();
            ed.type_text("(twice (print 1))");
            ed.done_typing();
            if ed.vi {
                ed.key("0");
            } else {
                ed.key("C-a");
            }
            ed.keys(&["C-c", "return"]);
            ed.wait("(equal? (harness-buffer-name) \"*macroexpansion*\")", "the expansion", 10);
            assert!(ed.page_says("PROGN") && ed.page_says("(PRINT 1)"), "{}", ed.value("(harness-buffer)"));
            ed.snap("macroexpansion");
            ed.find_file("tools.lisp");
        }
        // W7: LEAF traced, a call of it said in the REPL, untraced.
        Tool::Trace => {
            ed.put_cursor(4, 7);
            ed.keys(&["C-c", "C-t"]);
            ed.wait("(and (string-contains (harness-echo) \"traced\") #t)", "traced", 10);
            ed.keys(&["C-c", "C-z"]);
            ed.wait("(equal? (%typing-pane) 2)", "the REPL", 5);
            ed.type_text("(shapes::caller 3)");
            ed.key("return");
            ed.wait("(and (any (lambda (r) (string-contains r \"LEAF 3)\")) (harness-transcript)) #t)", "the trace", 20);
            ed.snap("trace");
            ed.find_file("tools.lisp");
            ed.put_cursor(4, 7);
            ed.keys(&["C-c", "C-t"]);
            ed.wait("(and (string-contains (harness-echo) \"untraced\") #t)", "untraced", 10);
        }
    }
}

/// SLIME's tools by their keys (swank-plan W4–W7): the debugger, who-calls,
/// the inspector, macroexpand and trace, in an order the seed draws.
#[test]
fn the_slime_tools_by_their_keys() {
    need_sbcl!();
    let (mut rng, seed) = Rng::new("the_slime_tools_by_their_keys");
    let _said = SeedOnPanic("the_slime_tools_by_their_keys", seed);
    let vi = rng.coin();
    let mut ed = Edit::start("tools", "verbs.lisp", seed, vi, PackageBy::ModeLine, false);
    std::fs::write(ed.dir.join("tools.lisp"), TOOLS).unwrap();
    ed.keys(&["C-c", "C-b"]);
    ed.wait("(sbcl-running?)", "SBCL to start", 30);
    ed.wait("(harness-saw-prefix? \"=> #<PACKAGE \\\"SHAPES-USER\\\">\")", "the verbs", 30);
    // Compiled and loaded, C-c C-k: SBCL knows who calls what only of
    // compiled code (C-c C-b evaluates, and who-calls finds nothing then,
    // as it does under SLIME).
    ed.find_file("tools.lisp");
    ed.keys(&["C-c", "C-k"]);
    ed.wait("(and (string-suffix? \"=> BREAKS\" (harness-echo)) (harness-idle?))", "the tools file compiled and loaded", 30);
    let mut tools = vec![Tool::Debugger, Tool::WhoCalls, Tool::Inspect, Tool::Macroexpand, Tool::Trace];
    rng.shuffle(&mut tools);
    eprintln!("  vi {vi}: {tools:?}");
    for tool in tools {
        tool_step(tool, &mut ed, &mut rng);
    }
    ed.snap("after-everything");
}

/// The real `claude`: in the scene and at the REPL, a suggestion shows, it
/// uses the verb's own keywords, and taken, it runs. What it says is the
/// model's, so only that is held to. Ignored by default: slow and billed.
#[test]
#[ignore]
fn the_real_suggester_in_a_file_and_at_the_repl() {
    need_sbcl!();
    let (mut rng, seed) = Rng::new("the_real_suggester_in_a_file_and_at_the_repl");
    let _said = SeedOnPanic("the_real_suggester_in_a_file_and_at_the_repl", seed);
    let vi = rng.coin();
    let mut ed = Edit::start("real-claude", "verbs.lisp", seed, vi, PackageBy::ModeLine, true);
    ed.keys(&["C-c", "C-b"]);
    ed.wait("(sbcl-running?)", "SBCL to start", 30);
    ed.wait("(harness-saw-prefix? \"=> #<PACKAGE \\\"SHAPES-USER\\\">\")", "the verbs to load", 30);
    ed.find_file("scenes/scene.lisp");
    ed.key("M-i");
    ed.new_line_at_end();
    ed.type_text("(add-ball");
    ed.wait("(and (harness-ghost) #t)", "the model's suggestion", 60);
    let ghost = ed.ghost().unwrap();
    ed.snap("real-suggestion");
    eprintln!("the file's suggestion: {ghost:?}");
    assert!(ghost.contains(":at") || ghost.contains(":radius") || ghost.contains(":name"), "the verb's own keywords: {ghost:?}");
    ed.key("tab");
    ed.done_typing();
    if !vi {
        ed.key("left");
    }
    ed.key("C-M-x");
    ed.wait("(harness-saw-prefix? \"=> (:BALL \")", "the suggestion to run", 30);

    ed.keys(&["C-c", "C-z"]);
    ed.type_text("(in-package :shapes-user)");
    ed.key("return");
    ed.wait("(equal? (repl-prompt) \"SHAPES-USER> \")", "the package", 20);
    ed.type_text("(add-box");
    ed.wait("(and (harness-ghost) #t)", "the model's suggestion at the REPL", 60);
    let ghost = ed.ghost().unwrap();
    ed.snap("real-repl-suggestion");
    eprintln!("the REPL's suggestion: {ghost:?}");
    assert!(!ghost.contains('\n'), "one line at the REPL");
    ed.key("tab");
    ed.key("return");
    ed.wait("(harness-saw-prefix? \"=> (:BOX \")", "the REPL's suggestion to run", 30);
}
