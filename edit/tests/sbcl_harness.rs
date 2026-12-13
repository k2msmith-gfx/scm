//! **SBCL in `edit`, as a person at the keyboard uses it** (Kevin,
//! 2026-12-12: "write a test harness for edit that tests the sbcl
//! integration the same way a human would; include typing lisp expressions
//! in a file and sending them. making sure completion and suggestions work.
//! also a full test of the repl").
//!
//! The REAL `edit` binary runs in film mode (`EDIT_FILM_PORT`, src/film.rs):
//! its window hidden, its keys injected one at a time through the same code
//! the window's own key events take (`%inject-key`), with a real SBCL behind
//! it. What a test asserts is what a person would look at: the buffer, the
//! REPL's transcript and prompt, the echo line, the completion menu and the
//! dimmed suggestion. A frame is saved at each step, to
//! `target/tmp/edit-sbcl-harness/<test>/`, to look at when one fails.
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

/// A small verb library in the shape of cl-ray's: verbs with keywords and a
/// parameter block, exported from a package, and a user package that uses
/// it, which a scene file names in its mode line.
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

const SCENE: &str = ";;;; -*- Mode: Lisp; Package: SHAPES-USER -*-\n;;;; a scene\n\n(add-box :size 1)\n";

/// The `edit` under test, and the stand-in `claude` it asks.
struct Edit {
    child: Child,
    sock: TcpStream,
    dir: PathBuf,
    shots: PathBuf,
    shot: usize,
}

impl Edit {
    /// Start `edit FILE` in DIR (the project, written first), its config the
    /// harness's own. REAL_CLAUDE: suggestions from the account's `claude`
    /// rather than the stand-in.
    fn start(name: &str, file: &str, real_claude: bool) -> Edit {
        let dir = std::env::temp_dir().join(format!("edit-sbcl-harness-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("verbs.lisp"), VERBS).unwrap();
        std::fs::write(dir.join("scene.lisp"), SCENE).unwrap();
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
{bin}
;; What a person would look at, for the harness to read.
(define (harness-rows id)
  (let loop ((i (- (%pane-row-count id) 1)) (out '()))
    (if (< i 0) out (loop (- i 1) (cons (%pane-row-text id i) out)))))
(define (harness-transcript) (harness-rows 2))
(define (harness-saw? s) (and (member s (harness-transcript)) #t))
(define (harness-saw-prefix? s)
  (let loop ((rows (harness-transcript)))
    (cond ((null? rows) #f) ((string-prefix? s (car rows)) #t) (else (loop (cdr rows))))))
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
"#,
            suggest = d("suggest.scm"),
            grants = d("agent-grants.scm"),
            sessions = d("agent-sessions.scm"),
            theme = d("theme.scm"),
            bin = if real_claude { String::new() } else { format!("(set! *suggest-bin* {})", d("claude-stub")) },
        );
        std::fs::write(dir.join("init.scm"), init).unwrap();

        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let log = std::fs::File::create(dir.join("edit.log")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_edit"))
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
            match TcpStream::connect(("127.0.0.1", port)) {
                Ok(s) => break s,
                Err(_) if t0.elapsed() < Duration::from_secs(30) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => panic!("edit did not open its film port: {e}"),
            }
        };
        sock.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let mut ed = Edit { child, sock, dir, shots, shot: 0 };
        ed.read_reply();
        ed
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
                panic!("waited {secs}s for {what} ({form})\n  transcript: {t}\n  echo: {e}\n  frames: {}", self.shots.display());
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    /// Save the frame as it is now, numbered in order.
    fn snap(&mut self, name: &str) {
        self.shot += 1;
        let path = self.shots.join(format!("{:02}-{name}.png", self.shot));
        self.eval(&format!("(%screenshot-raw {})", sq(&path.to_string_lossy())));
    }

    fn echo(&mut self) -> String {
        self.string("(harness-echo)")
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

    fn menu(&mut self) -> String {
        self.value("(harness-menu)")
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

    /// Open FILE as a person does: C-x C-f, its name, return.
    fn find_file(&mut self, file: &str) {
        self.keys(&["C-x", "C-f"]);
        self.wait("(and *edit* (equal? (%edit :pane) (mini-id)))", "the find-file prompt", 10);
        // The prompt is filled with the project's directory: clear it and
        // type the whole path, as one would after C-a C-k.
        self.keys(&["C-a", "C-k"]);
        let path = self.dir.join(file).to_string_lossy().into_owned();
        self.type_text(&path);
        self.key("return");
        self.wait(&format!("(equal? (harness-buffer-name) {})", sq(file)), file, 10);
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

macro_rules! need_sbcl {
    () => {
        if !sbcl_on_path() {
            eprintln!("sbcl is not on the PATH: skipped");
            return;
        }
    };
}

/// A Lisp file, as one is worked in: the verbs loaded with C-c C-b (and the
/// question whether to start SBCL answered), a scene opened with C-x C-f,
/// and in it, typed with vi's keys: TAB's menu of the package's names, the
/// argument hint in the echo line, C-M-x and C-x C-e, a suggestion taken
/// with TAB and one dropped with C-g, M-. to a verb's definition, and an
/// error sent from the file, which is a break the REPL serves.
#[test]
fn a_lisp_file_typed_and_sent_with_completion_and_suggestions() {
    need_sbcl!();
    let mut ed = Edit::start("file", "verbs.lisp", false);
    assert_eq!(ed.string("(harness-vi)"), "NORMAL", "vi is on, as it starts");
    ed.snap("verbs-open");

    // C-c C-b: the whole file. The first send starts SBCL, unasked (the
    // default; the REPL's test answers the question instead).
    ed.keys(&["C-c", "C-b"]);
    ed.wait("(sbcl-running?)", "SBCL to start", 30);
    ed.wait("(harness-saw-prefix? \"=> #<PACKAGE \\\"SHAPES-USER\\\">\")", "the file's last value", 30);
    ed.snap("verbs-loaded");

    // The scene: its mode line puts it in SHAPES-USER.
    ed.find_file("scene.lisp");
    assert_eq!(ed.string("(lisp-buffer-package)"), "SHAPES-USER");

    // A new line at the end, and a verb by TAB.
    ed.keys(&["G", "o"]);
    assert_eq!(ed.string("(harness-vi)"), "INSERT");
    ed.type_text("(add-ba");
    ed.key("tab");
    let menu = ed.menu();
    assert!(menu.contains("\"add-ball\""), "TAB's menu is the package's names: {menu}");
    ed.snap("completion-menu");
    ed.key("return");
    assert_eq!(ed.line(), "(add-ball)", "the name taken, the bracket typed paired");
    // The argument hint, as the form's arguments begin.
    ed.type_text(" ");
    ed.wait("(string-prefix? \"(add-ball &key\" (harness-echo))", "the argument hint", 5);
    assert_eq!(ed.echo(), "(add-ball &key (at '(0 0 0)) (radius 1) name)");
    ed.snap("argument-hint");
    ed.type_text(":at '(1 2 3) :radius 2");
    assert_eq!(ed.line(), "(add-ball :at '(1 2 3) :radius 2)");
    ed.key("escape");

    // C-M-x sends the form, in the scene's package.
    ed.key("C-M-x");
    ed.wait("(harness-saw? \"=> (:BALL (1 2 3) 2)\")", "the form's value", 20);
    ed.snap("sent-c-m-x");
    // C-x C-e, the expression before the point: (1 2 3) is quoted, so the
    // one before the closing bracket is the number 2.
    ed.keys(&["A"]);
    ed.key("left");
    ed.keys(&["C-x", "C-e"]);
    ed.wait("(harness-saw? \"=> 2\")", "C-x C-e's value", 20);
    ed.key("escape");

    // A suggestion: on with M-i, asked as the next form is typed, told the
    // verb's signature and its documentation, and taken with TAB.
    ed.key("M-i");
    assert_eq!(ed.value("(suggest-on?)"), "#t");
    // Answered as the real model once did, with no blank before the
    // keyword: shown with one, or `(add-ball:at` would read as a symbol
    // of a package ADD-BALL.
    ed.answer_next(":at '(0 1 0) :radius 3)");
    ed.keys(&["o"]);
    ed.type_text("(add-ball");
    ed.wait("(and (harness-ghost) #t)", "a suggestion to show", 20);
    assert_eq!(ed.ghost().as_deref(), Some(" :at '(0 1 0) :radius 3"), "shown without the bracket the line has");
    let asked = ed.last_prompt();
    assert!(asked.contains("Defined in the running Lisp:"), "{asked}");
    assert!(asked.contains("(add-ball &key (at '(0 0 0)) (radius 1) name)\\nAdd a ball."), "{asked}");
    assert!(asked.contains("scene.lisp (lisp)"), "{asked}");
    ed.snap("suggestion-shown");
    // After a package's name, glued is meant: `shapes:add-box` -- when SBCL
    // is free to say SHAPES is one (busy, reading the buffer, it is not
    // asked, and the blank goes in).
    ed.wait("(zero? (%remote-running (sbcl-conn)))", "SBCL to be idle", 10);
    assert_eq!(ed.string("(lisp-keyword-spacing \"(shapes\" \":add-box\")"), ":add-box");
    assert_eq!(ed.string("(lisp-keyword-spacing \"(add-ball\" \":at 1\")"), " :at 1");
    ed.key("tab");
    assert_eq!(ed.line(), "(add-ball :at '(0 1 0) :radius 3)");
    assert_eq!(ed.ghost(), None);
    ed.key("escape");
    ed.key("C-M-x");
    ed.wait("(harness-saw? \"=> (:BALL (0 1 0) 3)\")", "the suggested form's value", 20);
    ed.snap("suggestion-taken-and-sent");

    // One dropped: C-g takes it away and keeps what was typed.
    ed.answer_next(" :size 5)");
    ed.keys(&["o"]);
    ed.type_text("(add-box");
    ed.wait("(and (harness-ghost) #t)", "a second suggestion", 20);
    ed.key("C-g");
    assert_eq!(ed.ghost(), None);
    assert_eq!(ed.line(), "(add-box)");
    ed.key("M-i");
    assert_eq!(ed.value("(suggest-on?)"), "#f");

    // M-. on a verb: its definition, in verbs.lisp.
    ed.key("escape");
    ed.keys(&["0", "l"]);
    ed.key("M-.");
    ed.wait("(equal? (harness-buffer-name) \"verbs.lisp\")", "M-. to the definition", 10);
    assert!(ed.line().starts_with("(defun add-box"), "{}", ed.line());
    ed.snap("m-dot");

    // An error sent from the file is a break: its message and restarts in
    // the transcript, the REPL's prompt a level down, and `a` at the
    // REPL's empty prompt leaves it.
    ed.find_file("scene.lisp");
    ed.keys(&["G", "o"]);
    ed.type_text("(add-ball :radius");
    ed.key("escape");
    ed.key("C-M-x");
    ed.wait("(harness-saw-prefix? \"error: odd number of &KEY arguments\")", "the error", 20);
    ed.wait("(harness-saw-prefix? \"  0: [ABORT]\")", "the restarts", 5);
    ed.snap("error-from-file");
    ed.keys(&["C-c", "C-z"]);
    assert_eq!(ed.prompt(), "SHAPES-USER[1]> ", "the break is in the package the form was sent in");
    ed.type_text("a");
    ed.wait("(not (string-contains (repl-prompt) \"[\"))", "the break to be left", 10);
    ed.snap("break-left");
}

/// The REPL, typed at: values and output, a form over two lines, the
/// history, C-g, in-package moving the prompt, TAB and the argument hint in
/// the REPL's own package, a suggestion shown, taken and run, one dropped,
/// an error's break (an expression inside it, `a` to leave), USE-VALUE's
/// value typed at its own prompt, and a runaway stopped by
/// M-x remote-interrupt, with SBCL still there after.
#[test]
fn the_repl_typed_at() {
    need_sbcl!();
    let mut ed = Edit::start("repl", "verbs.lisp", false);
    // With the question turned on (init.scm's *ask-backend-on-send*), the
    // first send asks whether to start SBCL, and y starts it.
    ed.value("(set! *ask-backend-on-send* #t)");
    ed.keys(&["C-c", "C-b"]);
    ed.answer_start_sbcl();
    ed.wait("(harness-saw-prefix? \"=> #<PACKAGE \\\"SHAPES-USER\\\">\")", "the verbs to load", 30);

    ed.keys(&["C-c", "C-z"]);
    ed.wait("(equal? (%typing-pane) 2)", "the REPL to take the keyboard", 5);
    assert_eq!(ed.prompt(), "CL-USER> ");
    let enter = |ed: &mut Edit, line: &str| {
        ed.type_text(line);
        ed.key("return");
    };

    // A value; output and its value; a form over two lines.
    enter(&mut ed, "(+ 1 2)");
    ed.wait("(harness-saw? \"=> 3\")", "(+ 1 2)", 20);
    assert_eq!(ed.value("(harness-saw? \"CL-USER> (+ 1 2)\")"), "#t", "the line, under its prompt");
    enter(&mut ed, "(progn (format t \"hello~%\") :said)");
    ed.wait("(harness-saw? \"=> :SAID\")", "the value after output", 20);
    assert_eq!(ed.value("(harness-saw? \"hello\")"), "#t", "what it printed");
    enter(&mut ed, "(list 1");
    assert_eq!(ed.prompt(), " ".repeat("CL-USER> ".len()), "an open form continues under the prompt");
    enter(&mut ed, "2)");
    ed.wait("(harness-saw? \"=> (1 2)\")", "the two-line form", 20);
    ed.snap("values-output-two-lines");

    // The history: up brings the last line back; C-g clears it.
    ed.key("up");
    assert_eq!(ed.repl_line(), "(list 1\n2)");
    ed.key("C-g");
    assert_eq!(ed.repl_line(), "");

    // in-package moves the prompt, and what is asked from the REPL.
    enter(&mut ed, "(in-package :shapes-user)");
    ed.wait("(equal? (repl-prompt) \"SHAPES-USER> \")", "the prompt to follow the package", 20);

    // TAB, in the REPL's package (the buffer is in SHAPES); the hint.
    ed.type_text("(add-ba");
    ed.key("tab");
    let menu = ed.menu();
    assert!(menu.contains("\"add-ball\""), "{menu}");
    ed.snap("repl-completion-menu");
    ed.key("return");
    assert_eq!(ed.repl_line(), "(add-ball");
    ed.type_text(" ");
    ed.wait("(string-prefix? \"(add-ball &key\" (harness-echo))", "the argument hint at the REPL", 5);
    ed.snap("repl-argument-hint");
    ed.type_text(":at '(1 1 1))");
    ed.key("return");
    ed.wait("(harness-saw? \"=> (:BALL (1 1 1) 1)\")", "the verb's value", 20);

    // A suggestion at the REPL: asked at the line's end, told the REPL's
    // earlier lines and the verb's signature, shown after the line; TAB
    // takes it, return runs it.
    ed.key("M-i");
    ed.answer_next(" :size 2)");
    ed.type_text("(add-box");
    ed.wait("(and (harness-ghost) #t)", "a suggestion at the REPL", 20);
    assert_eq!(ed.ghost().as_deref(), Some(" :size 2)"));
    let asked = ed.last_prompt();
    assert!(asked.contains("file: the REPL (lisp)"), "{asked}");
    assert!(asked.contains("(add-box &key (size 1))\\nAdd a box of SIZE."), "{asked}");
    assert!(asked.contains("(in-package :shapes-user)\\n"), "the REPL's earlier lines: {asked}");
    ed.snap("repl-suggestion-shown");
    ed.key("tab");
    assert_eq!(ed.repl_line(), "(add-box :size 2)");
    ed.key("return");
    ed.wait("(harness-saw? \"=> (:BOX 2)\")", "the suggested line's value", 20);
    // Typing what it says keeps the rest; C-g drops it, the line kept, and
    // C-g again clears the line.
    ed.answer_next(" :radius 4)");
    ed.type_text("(add-ball");
    ed.wait("(and (harness-ghost) #t)", "another suggestion", 20);
    ed.type_text(" :r");
    assert_eq!(ed.ghost().as_deref(), Some("adius 4)"), "typed through");
    ed.key("C-g");
    assert_eq!(ed.ghost(), None);
    assert_eq!(ed.repl_line(), "(add-ball :r");
    ed.key("C-g");
    assert_eq!(ed.repl_line(), "");
    ed.key("M-i");

    // An error is a break: the prompt a level down, an expression inside
    // it, `a` at the empty prompt to leave.
    enter(&mut ed, "(car 5)");
    ed.wait("(harness-saw? \"error: The value 5 is not of type LIST when binding LIST\")", "the error", 20);
    assert_eq!(ed.prompt(), "SHAPES-USER[1]> ");
    ed.snap("repl-break");
    enter(&mut ed, "(+ 2 2)");
    ed.wait("(harness-saw? \"=> 4\")", "a value inside the break", 20);
    ed.type_text("a");
    ed.wait("(equal? (repl-prompt) \"SHAPES-USER> \")", "the break to be left", 10);

    // USE-VALUE: its number, its own prompt, the value typed there -- the
    // hint and the suggester ask nothing of SBCL meanwhile, or what they
    // asked would be taken for the value.
    enter(&mut ed, "(+ 1 nope)");
    ed.wait("(harness-saw-prefix? \"error: The variable NOPE is unbound.\")", "the unbound variable", 20);
    let rows = ed.value("(harness-transcript)");
    let n = rows
        .split("\" \"")
        .find_map(|r| r.trim_start_matches(['(', '"']).trim().split_once(": [USE-VALUE]").map(|(n, _)| n.trim().to_string()))
        .expect("a USE-VALUE restart is listed");
    ed.type_text(&n);
    ed.wait("(equal? (repl-prompt) \"USE-VALUE value> \")", "USE-VALUE's prompt", 10);
    ed.snap("use-value-asked");
    enter(&mut ed, "(* 6 7)");
    ed.wait("(harness-saw? \"=> 43\")", "the original form's value, with NOPE as 42", 20);
    assert_eq!(ed.prompt(), "SHAPES-USER> ");

    // A runaway: running, then stopped by M-x remote-interrupt, which is a
    // break; leave it, and SBCL answers again.
    enter(&mut ed, "(loop)");
    std::thread::sleep(Duration::from_millis(300));
    ed.wait("(positive? (%remote-running (sbcl-conn)))", "the loop to be running", 5);
    ed.key("M-x");
    ed.type_text("remote-interrupt");
    ed.key("return");
    ed.wait("(equal? (repl-prompt) \"SHAPES-USER[1]> \")", "the interrupt's break", 20);
    ed.snap("interrupted");
    ed.keys(&["C-c", "C-z"]);
    ed.type_text("a");
    ed.wait("(equal? (repl-prompt) \"SHAPES-USER> \")", "the interrupt's break to be left", 10);
    enter(&mut ed, "(add-box)");
    ed.wait("(harness-saw? \"=> (:BOX 1)\")", "SBCL still there", 20);
    ed.snap("after-everything");
}

/// The real `claude`: in the scene and at the REPL, a suggestion shows, it
/// uses the verb's own keywords, and taken, it runs. What it says is the
/// model's, so only that is held to. Ignored by default: slow and billed.
#[test]
#[ignore]
fn the_real_suggester_in_a_file_and_at_the_repl() {
    need_sbcl!();
    let mut ed = Edit::start("real-claude", "verbs.lisp", true);
    ed.keys(&["C-c", "C-b"]);
    ed.wait("(sbcl-running?)", "SBCL to start", 30);
    ed.wait("(harness-saw-prefix? \"=> #<PACKAGE \\\"SHAPES-USER\\\">\")", "the verbs to load", 30);
    ed.find_file("scene.lisp");
    ed.key("M-i");
    ed.keys(&["G", "o"]);
    ed.type_text("(add-ball");
    ed.wait("(and (harness-ghost) #t)", "the model's suggestion", 60);
    let ghost = ed.ghost().unwrap();
    ed.snap("real-suggestion");
    eprintln!("the file's suggestion: {ghost:?}");
    assert!(ghost.contains(":at") || ghost.contains(":radius") || ghost.contains(":name"), "the verb's own keywords: {ghost:?}");
    ed.key("tab");
    ed.key("escape");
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
