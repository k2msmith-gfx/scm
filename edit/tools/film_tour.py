#!/usr/bin/env python3
"""The whole of edit in about five minutes (k2, 2026-12-14: "a complete
demo of edit ... emacs and vi modes, the outliner, pop-up and marking
menus, the terminal, agent and REPL, swank with the debugger and the
inspector, scheme in the editor and in an scm process, rust with its lsp,
the suggester, the theme pages and the help pages").

    python3 edit/tools/film_tour.py OUT.mp4 [--fps 12]

Driven as film_demo.py and film_swank.py drive the editor, whose recorder,
hand and editor this borrows: edit in film mode, input injected through the
code a real event takes, each frame the editor's own framebuffer, and the
caption in a band of its own under the editor, so it never covers what it
explains. Needs sbcl, rust-analyzer and claude on the PATH, a release build
of edit and of scm (cargo build --release), and claude logged in: the agent
and the suggester are the real ones. Their waits are fast-forwarded, and the
caption says so.
"""

import re
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from film_demo import PROJECT as DEMO, Recorder, sq  # noqa: E402
from film_swank import Edit, Said, wait  # noqa: E402

SCM = Path(__file__).resolve().parents[2] / "target" / "release" / "scm"

README = """# shapes

A small project to show **edit** on, one file a language:

- `shapes.scm` -- Scheme, run in the editor's own image or in an `scm` process
- `shapes.lisp` -- Common Lisp, run in SBCL over Swank
- `crate/` -- a Rust crate, read by rust-analyzer

`C-h b` lists every key; `M-x view-swank-keybindings` the Lisp ones.
"""


def project():
    root = Path(tempfile.mkdtemp(prefix="edit-film-tour-")) / "shapes"
    files = {
        "README.md": README,
        "shapes.scm": DEMO["shapes.scm"],
        "shapes.lisp": LISP_FILE,
        "crate/Cargo.toml": DEMO["crate/Cargo.toml"],
        "crate/src/main.rs": DEMO["crate/src/main.rs"],
    }
    for rel, text in files.items():
        f = root / rel
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(text)
    return root


# shapes.lisp as a person would have it on disk: indented.
LISP_FILE = """;;;; shapes.lisp -- points and paths
(defpackage :shapes (:use :cl))
(in-package :shapes)

(defstruct point x y)

(defun dist (a b)
  "From point A to point B."
  (sqrt (+ (expt (- (point-x b) (point-x a)) 2)
           (expt (- (point-y b) (point-y a)) 2))))

(defun perimeter (points)
  "Around POINTS and back to the first."
  (loop for (a b) on (append points (list (first points)))
        while b sum (dist a b)))

(defparameter *square*
  (list (make-point :x 0 :y 0) (make-point :x 3 :y 0)
        (make-point :x 3 :y 4) (make-point :x 0 :y 4)))
"""


class Paced(Said):
    """A caption is up for a moment before the action it explains."""

    def say(self, text, hold=0.0):
        super().say(text, hold + (0.9 if text else 0.0))


RECORDERS = []   # a take that fails still leaves a film to look at


def nums(v):
    return [float(x) for x in re.findall(r"-?\d+(?:\.\d+)?", v)]


def film(out, fps):
    root = project()
    init = f"""(set! *remote-program* {sq(str(SCM))})
(set! *agent-grants-file* {sq(str(root / '.agent-grants.scm'))})
(set! *agent-session-file* {sq(str(root / '.agent-sessions.scm'))})
(set! *suggest-file* {sq(str(root / '.suggest.scm'))})
"""
    ed = Edit(root, extra_init=init, first="README.md")
    rec = Recorder(ed, out, fps)
    RECORDERS.append(rec)
    h = Paced(ed, rec)
    E = 1
    for form in [
        "(define (echo-text) (let ((n (%pane-row-count (mini-id)))) (if (zero? n) \"\" (%pane-row-text (mini-id) (- n 1)))))",
        "(define (film-idle?) (and (sbcl-running?) (zero? (sbcl-sends-running))))",
        "(define (film-buffer) (buffer-name (%editor-active-buffer (editor-pane-id))))",
        "(define (film-lines) (string-split (%text (%editor-text (editor-pane-id))) \"\\n\"))",
        "(define (film-line-of s) (let loop ((ls (film-lines)) (i 0)) (cond ((null? ls) -1) ((string-contains (car ls) s) i) (else (loop (cdr ls) (+ i 1))))))",
        "(define (film-call) (let ((i (debugger-current-call))) (if (and i *swank-dbg*) (debugger-call-text *swank-dbg* i) \"\")))",
        "(define film-agent-done #f)",
        "(set! *agent-turn-ended* (let ((old *agent-turn-ended*)) (lambda (s) (set! film-agent-done #t) (old s))))",
    ]:
        ed.eval(form)

    def rect(pane):
        return nums(ed.value(f"(%pane-rect {pane})"))

    def fast_forward(form, what, secs=90):
        """Wait for FORM with the film's clock stopped: the time a real
        program takes to answer is not shown, and the caption says so."""
        t0 = time.time()
        while ed.value(form) != "#t":
            if time.time() - t0 > secs:
                shot = Path(tempfile.gettempdir()) / "film-tour-stuck.png"
                ed.eval(f"(%screenshot-raw {sq(str(shot))})")
                raise SystemExit(f"waited {secs}s for {what} ({h.said!r}): {form}\n  echo: {ed.value('(echo-text)')}\n  frame: {shot}")
            time.sleep(0.2)
        h.nap(0.2)

    def click_on(text, button=0, after=0.8, nth_after=None):
        """A click on TEXT in the editor's page, where it is drawn."""
        line = int(ed.value(f"(film-line-of {sq(text)})"))
        if nth_after is not None:
            line = int(ed.value(f"(let loop ((ls (list-tail (film-lines) {line})) (i {line})) (cond ((null? ls) -1) ((string-contains (car ls) {sq(nth_after)}) i) (else (loop (cdr ls) (+ i 1)))))"))
            text = nth_after
        if line < 0:
            raise SystemExit(f"no {text!r} on the page ({h.said!r})")
        col = int(ed.value(f"(string-contains (list-ref (film-lines) {line}) {sq(text)})"))
        ed.eval(f"(%editor-goto-line (editor-pane-id) {line})")
        ed.eval(f"(let loop ((k 0)) (when (< k {col + 1}) (%editor-act (editor-pane-id) \"right\") (loop (+ k 1))))")
        x, y = nums(ed.value("(%editor-cursor-xy (editor-pane-id))"))[:2]
        h.move(x + 4, y - 12, 0.5)
        h.click(button=button, after=after)

    def tree_row(name):
        i = int(ed.value(
            "(let loop ((rs (vector->list *files-rows*)) (i 0))"
            "  (cond ((null? rs) -1)"
            f"        ((equal? (files-base (car (car rs))) {sq(name)}) i)"
            "        (else (loop (cdr rs) (+ i 1)))))"))
        if i < 0:
            raise SystemExit(f"no row {name} in the tree")
        x, y, w, hh = rect(4)
        for yy in range(int(y), int(y + hh), 3):
            r = ed.value(f"(%pane-row-at 4 {x + 30} {yy})")
            if r == str(i):
                return x + 60, yy + 8
        raise SystemExit(f"row {name} is not on screen")

    def to_file(name):
        if ed.value("(film-buffer)") != sq(name):
            h.keys("C-x", "b", after=0.3)
            h.type(name, cps=24)
            h.key("return", 0.6)

    def focus_editor():
        """The keyboard to the editor, as a person gives it: a click in
        the text, at the end of its last line."""
        x, y, w, hh = rect(E)
        h.move(x + w * 0.7, y + hh * 0.93, 0.4)
        h.click(after=0.4)

    def search(text):
        """C-s to TEXT, the cursor at the match's end with nothing
        selected: the search leaves its match selected, and a motion after
        it would stretch the selection, so C-g twice (the search's keys,
        then the selection)."""
        h.key("C-s", 0.2)
        h.type(text, cps=18)
        h.key("return", 0.4)
        h.keys("C-g", "C-g", after=0.15)

    def idle():
        wait(h, ed, "(film-idle?)", "SBCL to answer", 60)

    # ── 0. ────────────────────────────────────────────────────────────────
    h.say("edit — an editor for Lisp, Scheme and Rust, Emacs keys or vi, in a window of its own", 3.2)

    # ── 1. The file tree and markdown pages ──────────────────────────────
    h.say("The file tree: a click opens a file. A markdown file opens as a page", 0.4)
    h.move(*tree_row("README.md"), 0.6)
    h.click(after=2.2)
    h.say("C-c C-v  flips a page to its source and back", 0.2)
    h.keys("C-c", "C-v", after=1.6)
    h.keys("C-c", "C-v", after=0.8)
    h.say("Right-click a file for the tree's menu: load into the image opens it and runs it", 0.3)
    h.move(*tree_row("shapes.scm"), 0.6)
    h.click(button=2, after=1.8)
    h.key("down", 0.6)
    h.key("return", 1.0)
    h.keys("C-c", "C-z", after=0.4)
    h.type("(volumes sizes)", cps=14)
    h.key("return", 1.6)
    h.say("…it ran in the editor's own Scheme image: the REPL (C-c C-z) has what it defined", 1.4)
    h.keys("C-x", "o", after=0.4)

    # ── 2. Menus ─────────────────────────────────────────────────────────
    ex, ey, ew, eh = rect(E)
    h.say("Right-click in the editor for its menu: each command with its key", 0.2)
    h.move(ex + ew * 0.6, ey + eh * 0.42, 0.5)
    h.click(button=2, after=2.4)
    h.key("escape", 0.5)
    h.say("Hold the right button for the marking menu, and flick toward a command", 0.2)
    ed.eval('(%inject-mouse "press" 2)')
    h.nap(0.9)
    cx, cy = h.at
    for dx, dy in [(80, -40), (90, 40), (-80, 50), (-80, -40)]:
        h.move(cx + dx, cy + dy, 0.3)
        h.nap(0.4)
    h.move(cx, cy, 0.25)
    ed.eval('(%inject-mouse "release" 2)')
    h.nap(0.4)
    h.say("M-x runs any command by name, completing as you type", 0.2)
    h.key("M-x", 0.4)
    h.type("view-ed", cps=10)
    h.nap(1.2)
    h.type("itor-settings", cps=18)
    h.key("return", 1.4)

    # ── 3. Emacs keys and vi ─────────────────────────────────────────────
    h.say("The settings page: click a value to change it — here, vi keys on", 0.3)
    click_on("Vi keys", nth_after="off", after=1.4)
    if ed.value("(%editor-vi?)") != "1":
        raise SystemExit("the click did not turn vi on")
    to_file("shapes.scm")
    focus_editor()
    h.say("vi: G goes to the end, o opens a line in insert mode, Escape is normal mode", 0.3)
    h.key("G", 0.5)
    h.key("o", 0.4)
    h.type("(display (square 7))", cps=14)
    h.key("escape", 1.0)
    h.say("0 w w moves by words; ciw changes the word under the cursor", 0.3)
    h.keys("0", "w", "w", after=0.5)
    h.keys("c", "i", "w", after=0.4)
    h.type("cube", cps=10)
    h.key("escape", 1.2)
    h.say("dd deletes the line. The Emacs chords keep working in vi", 0.3)
    h.keys("d", "d", after=1.4)
    h.say("And back to Emacs keys, on the same page", 0.2)
    h.key("M-x", 0.3)
    h.type("view-editor-settings", cps=24)
    h.key("return", 1.0)
    click_on("Vi keys", nth_after="on", after=1.4)
    if ed.value("(%editor-vi?)") != "0":
        raise SystemExit("the click did not turn vi off")
    to_file("shapes.scm")

    # ── 4. Scheme: the editor's image, then an scm process ───────────────
    h.say("Scheme: C-M-x sends the definition at the cursor to the editor's own image", 0.3)
    search("(define (cube")
    h.key("C-M-x", 1.6)
    h.say("C-c C-d d  describes the name at the cursor: its signature and docstring", 0.3)
    search("(define (area")
    h.key("left", 0.2)
    h.keys("C-c", "C-d", "d", after=2.4)
    h.key("C-g", 0.4)
    h.say("TAB completes from the image the file runs in: volumes and sizes live only there", 0.3)
    h.key("M-S-.", 0.3)
    h.key("return", 0.2)
    h.type("(volu", cps=10)
    h.key("tab", 1.4)
    h.key("return", 0.3)
    h.type(" siz", cps=10)
    h.key("tab", 1.2)
    h.key("return", 0.3)
    h.type(")", cps=10)
    h.key("return", 0.3)
    h.say("Mistakes are underlined before anything runs; M-g n goes to each and says why", 0.3)
    h.type("(dispaly (cube 1 2))", cps=13)
    h.nap(1.4)
    h.keys("M-g", "n", after=2.2)
    h.keys("M-g", "n", after=2.2)
    h.keys("C-a", "C-k", "C-k", after=0.3)
    h.keys("up", "C-a", "C-k", "C-k", after=0.6)
    h.say("M-. jumps to a definition, M-, comes back", 0.3)
    search("map cube")
    h.key("left", 0.4)
    h.key("M-.", 1.8)
    h.key("M-,", 1.4)
    h.say("M-x scm-start  runs scm in a process of its own: the file's sends go there now", 0.3)
    h.key("M-x", 0.3)
    h.type("scm-start", cps=16)
    h.key("return", 0.4)
    wait(h, ed, "(and (remote-running) #t)", "scm to start", 20)
    h.nap(1.0)
    h.keys("C-c", "C-b", after=1.6)
    h.say("At its REPL, TAB completes from that scm; an error says where it was raised", 0.2)
    h.keys("C-c", "C-z", after=0.4)
    h.type("(scale", cps=10)
    h.key("tab", 1.4)
    h.key("return", 0.3)
    h.type(" 10 sizes)", cps=12)
    h.key("return", 1.6)
    h.type("(cube 'two)", cps=12)
    h.key("return", 2.4)
    h.key("M-x", 0.3)
    h.type("remote-stop", cps=16)
    h.key("return", 1.0)
    focus_editor()

    # ── 5. The suggester ─────────────────────────────────────────────────
    h.say("M-i  turns on suggestions: Claude offers the rest of the line, dimmed; TAB takes it", 0.3)
    h.key("M-i", 0.8)
    h.key("M-S-.", 0.3)
    h.key("return", 0.2)
    h.type("(define (circle-area r)", cps=12)
    h.key("return", 0.4)
    h.say("…Claude is asked as you pause (the wait is cut here)", 0.0)
    fast_forward("(and (%editor-ghost (editor-pane-id)) #t)", "a suggestion", 60)
    h.nap(2.6)
    h.say("TAB  takes the suggestion", 0.2)
    h.key("tab", 2.0)
    h.key("M-i", 0.6)
    h.keys("C-x", "C-s", after=0.4)

    # ── 6. Common Lisp over Swank ────────────────────────────────────────
    h.say("Common Lisp: the tree's l loads shapes.lisp into SBCL, started with Swank", 0.3)
    x, y = tree_row("shapes.lisp")
    h.move(x, y, 0.5)
    h.click(after=0.8)
    ed.eval("(files-focus)")
    h.key("l", 0.4)
    for _ in range(60):
        if ed.value("(and *edit* (equal? (%edit :pane) (mini-id)) (string-prefix? \"Start sbcl\" (%edit :prompt)) #t)") == "#t":
            h.nap(0.8)
            h.key("y", 0.2)
            h.key("return", 0.3)
            break
        if ed.value("(sbcl-running?)") == "#t":
            break
        h.nap(0.1)
    wait(h, ed, "(sbcl-running?)", "SBCL to start", 60)
    idle()
    h.nap(1.0)
    h.say("SBCL's REPL: an error breaks, lists its restarts, and the image lives on", 0.3)
    h.keys("C-c", "C-z", after=0.4)
    h.type("(in-package :shapes)", cps=16)
    h.key("return", 0.3)
    idle()
    h.type("(dist (make-point :x 1) (first *square*))", cps=18)
    h.key("return", 0.3)
    wait(h, ed, "(and (positive? *sbcl-level*) (debugger-live) #t)", "the break", 30)
    h.nap(2.0)
    h.say("C-h e  the debugger: n / p walk the calls, t the locals, e evaluates in a call", 0.3)
    h.keys("C-x", "o", after=0.4)
    h.keys("C-h", "e", after=0.3)
    wait(h, ed, "(debugger-showing?)", "the debugger's page", 10)
    h.nap(1.4)
    for _ in range(8):
        if "DIST" in ed.value("(film-call)"):
            break
        h.key("n", 0.6)
    h.nap(0.8)
    h.key("e", 0.5)
    h.type("(point-x a)", cps=12)
    h.key("return", 2.0)
    h.say("i  inspects a value in the call — A, the point with no Y", 0.3)
    h.key("i", 0.5)
    h.type("a", cps=8)
    h.key("return", 0.3)
    wait(h, ed, "(inspector-showing?)", "the inspector", 10)
    h.nap(2.4)
    h.say("C-h e  back, and  a  aborts the break", 0.2)
    h.keys("C-h", "e", after=0.8)
    h.key("a", 0.3)
    wait(h, ed, "(zero? *sbcl-level*)", "the break to end", 10)
    h.nap(1.0)
    h.key("q", 0.4)
    to_file("shapes.lisp")
    h.say("C-c I  the inspector: *square*, its parts as links; RET goes in, l comes back", 0.3)
    h.keys("C-c", "S-i", after=0.4)
    h.keys("C-a", "C-k", after=0.2)
    h.type("*square*", cps=12)
    h.key("return", 0.3)
    wait(h, ed, "(inspector-showing?)", "the inspector", 10)
    h.nap(1.2)
    want = ed.value("(inspector-part-named \":X 3 :Y 4\")")
    for _ in range(40):
        line = ed.value("(let ((at (%editor-cursor (editor-pane-id)))) (list-ref (film-lines) (car at)))")
        if line.strip('"').startswith(f"{want}:"):
            break
        h.key("down", 0.2)
    h.keys("end", "left", after=0.3)
    h.key("return", 0.3)
    wait(h, ed, "(and (string-contains (car *inspector*) \"POINT\") #t)", "into the point", 10)
    h.nap(2.0)
    h.key("l", 1.4)
    h.key("q", 0.5)
    to_file("shapes.lisp")
    h.say("C-c C-k  compiles the file and loads it — SBCL then knows who calls what", 0.3)
    h.keys("C-c", "C-k", after=0.3)
    idle()
    h.nap(1.6)
    h.say("C-c C-w c  who calls DIST: its callers, RET goes to the call", 0.3)
    search("sum (dist")
    h.keys("left", "left", after=0.3)
    h.keys("C-c", "C-w", "c", after=2.8)
    h.keys("C-g", "C-g", after=0.5)
    h.say("C-c C-t  traces DIST: each call and its value are said in the REPL", 0.3)
    h.keys("C-c", "C-t", after=1.0)
    h.keys("C-c", "C-z", after=0.3)
    h.type("(perimeter *square*)", cps=16)
    h.key("return", 0.3)
    idle()
    h.nap(2.8)
    h.keys("C-x", "o", after=0.3)
    h.keys("C-c", "C-t", after=1.0)
    h.say("M-x view-swank-keybindings  —  every Lisp key on one page", 0.3)
    h.key("M-x", 0.3)
    h.type("view-swank-keybindings", cps=24)
    h.key("return", 2.0)
    h.key("pagedown", 2.0)
    h.key("q", 0.4)

    # ── 7. Rust with rust-analyzer ───────────────────────────────────────
    h.say("Rust: rust-analyzer starts by itself; saved, cargo check's errors are underlined", 0.4)
    ed.eval("(files-focus)")
    for name in ("crate", "src"):
        x, y = tree_row(name)
        h.move(x, y, 0.4)
        h.click(after=0.5)
    x, y = tree_row("main.rs")
    h.move(x, y, 0.4)
    h.click(after=1.0)
    search("let sizes")
    h.key("C-e", 0.2)
    h.key("return", 0.2)
    h.type('let n: u32 = "four";', cps=16)
    h.keys("C-x", "C-s", after=0.2)
    h.say("…cargo check runs (the wait is cut here); M-g n goes to the error and says why", 0.0)
    fast_forward("(and (any (lambda (d) (string-contains (caddr d) \"mismatched\")) (%editor-diagnostics 1)) #t)", "the compiler's error", 90)
    h.nap(1.2)
    h.keys("M-g", "n", after=2.6)
    h.say("M-. asks rust-analyzer where a name is defined; M-, comes back", 0.3)
    search("cube(*s)")
    h.keys("left", "left", "left", "left", after=0.3)
    h.key("M-.", 2.0)
    h.key("M-,", 1.4)
    search("four")
    h.say("TAB completes from rust-analyzer; inside a call, the signature is shown", 0.3)
    h.key("C-e", 0.2)
    h.key("return", 0.2)
    h.type("let c = cu", cps=12)
    h.key("tab", 1.6)
    h.key("return", 0.4)
    h.type("(2", cps=10)
    h.nap(2.2)
    for _ in range(6):
        h.key("C-/", 0.12)
    h.keys("C-x", "C-s", after=0.6)

    # ── 8. The terminal ──────────────────────────────────────────────────
    h.say("The terminal is a pane too — one click on the strip, bottom right", 0.3)
    h.icon("terminal")
    h.nap(0.8)
    h.type("cd crate && cargo run -q\n", cps=14)
    h.say("…cargo builds (the wait is cut here)", 0.0)
    fast_forward("(and (any (lambda (r) (string-contains r \"4 cubed is 64\")) (%term-screen (*term-pane*))) #t)", "cargo run", 120)
    h.nap(2.4)
    h.icon("terminal")
    h.nap(0.4)

    # ── 9. The agent ─────────────────────────────────────────────────────
    h.say("M-a  the agent: Claude Code in a column, seeing the file you are in", 0.4)
    to_file("shapes.lisp")
    h.key("M-a", 0.8)
    h.type("In one sentence: what does perimeter compute for *square*?", cps=22)
    h.key("return", 0.4)
    h.say("…Claude answers (the wait is cut here)", 0.0)
    ed.eval("(set! film-agent-done #f)")
    t0 = time.time()
    while ed.value("film-agent-done") != "#t":
        if ed.value("(pair? *agent-asks*)") == "#t":
            h.key("y", 0.4)
        if time.time() - t0 > 150:
            raise SystemExit("the agent did not answer")
        time.sleep(0.3)
    h.nap(0.3)
    h.say("Its answer, in the pane; code blocks in it can be copied or inserted", 4.0)
    h.key("M-a", 0.6)

    # ── 10. Themes and help ──────────────────────────────────────────────
    h.say("M-x view-themes: the window in every theme — click one to use it", 0.3)
    to_file("shapes.lisp")
    h.key("M-x", 0.3)
    h.type("view-themes", cps=20)
    h.key("return", 0.3)
    wait(h, ed, "(equal? (film-buffer) \"*themes*\")", "the themes page", 60)
    h.nap(1.6)
    ex, ey, ew, eh = rect(E)
    h.move(ex + ew * 0.5, ey + eh * 0.5, 0.3)
    h.wheel(6, 0.25)
    h.nap(0.6)
    theme = "dracula" if ed.value("(film-line-of \"## dracula\")") != "-1" else None
    if theme:
        click_on("## dracula", nth_after="use this theme", after=2.0)
    h.say("C-h b  every key, each with what its command does; C-h k a key describes it", 0.3)
    h.keys("C-h", "b", after=1.6)
    h.move(ex + ew * 0.5, ey + eh * 0.5, 0.3)
    h.wheel(10, 0.2)
    h.nap(1.2)
    h.key("q", 0.4)
    to_file("shapes.lisp")
    h.say("edit: in the scm repository, cargo run --release -p edit -- FILE", 3.0)
    rec.finish()
    RECORDERS.clear()
    print(f"{out}: {rec.t:.1f} s of film, {rec.written} frames; the project was {root}")


def helpers():
    """The rust-analyzer processes running now: edit, terminated, leaves its
    own running, so a film ends the ones it started."""
    import subprocess
    out = subprocess.run(["/bin/ps", "-axo", "pid,command"], capture_output=True, text=True).stdout
    return {int(l.split()[0]) for l in out.splitlines()[1:] if "rust-analyzer" in l}


if __name__ == "__main__":
    import os
    import signal
    before = helpers()
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    fps = int(sys.argv[sys.argv.index("--fps") + 1]) if "--fps" in sys.argv else 12
    try:
        film(Path(args[0]).resolve(), fps)
    finally:
        for r in RECORDERS:
            r.finish()
        for e in Edit.started:
            e.close()
        for pid in helpers() - before:
            try:
                os.kill(pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
