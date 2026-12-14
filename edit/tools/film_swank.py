#!/usr/bin/env python3
"""A demo film of edit's SBCL over Swank (k2, 2026-12-14: "make a movie
demo of the swank features ... annotate the video with the keys used").

    python3 edit/tools/film_swank.py OUT.mp4 [--fps 12]

A new Lisp file is made and written, sent every way SLIME sends, broken
into the debugger, inspected, and the small tools run; the caption under
the editor names each key as it is pressed. Driven as film_demo.py drives
the editor (it borrows that film's recorder and hand): edit in film mode,
the keys injected through the same code a real key takes, each frame the
editor's own framebuffer. Needs `sbcl` on the PATH and a release build of
edit (cargo build --release -p edit).

The editor starts with a config of its own (EDIT_INIT): Emacs keys, no vi,
nothing of the account's.
"""

import os
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from film_demo import EDIT, Hand, Recorder, sq  # noqa: E402

PORT = 4133

CODE = """;;;; shapes.lisp -- points and paths, to show edit's SLIME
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


class Edit:
    started = []

    def __init__(self, project, extra_init="", first="README.md"):
        Edit.started.append(self)
        init = project / ".film-init.scm"
        init.write_text(
            f"""(set! *sbcl-init* #f)
(set! *theme-file* {sq(str(project / '.theme.scm'))})
(set! *suggest-log-file* #f)
(%editor-set-vi 0)
(set! %login-shell (lambda () "/bin/sh"))
""" + extra_init)
        env = dict(os.environ, EDIT_FILM_PORT=str(PORT), EDIT_FILM_SIZE="1600x1000", EDIT_FILM_SCALE="1.25",
                   EDIT_INIT=str(init))
        env.update(PS1="$ ", BASH_SILENCE_DEPRECATION_WARNING="1")
        for k in ("ENV", "BASH_ENV"):
            env.pop(k, None)
        self.proc = subprocess.Popen([str(EDIT), first], cwd=project, env=env,
                                     stdout=subprocess.DEVNULL, stderr=open(project / ".edit.log", "w"))
        for _ in range(400):
            if self.proc.poll() is not None:
                raise SystemExit(f"edit exited: is another holding port {PORT}? see {project / '.edit.log'}")
            try:
                self.sock = socket.create_connection(("127.0.0.1", PORT), timeout=60)
                break
            except OSError:
                time.sleep(0.05)
        self._read()

    def _read(self):
        data = ""
        while not data.endswith("edit> "):
            chunk = self.sock.recv(1 << 16).decode(errors="replace")
            if not chunk:
                break
            data += chunk
        return data.replace("edit> ", "").strip()

    def eval(self, form):
        self.sock.sendall((form + "\n\n").encode())
        reply = self._read()
        if reply.startswith("error:"):
            print(f"  [eval error] {form[:70]} -> {reply[:160]}", file=sys.stderr)
        return reply

    def value(self, form):
        r = self.eval(form)
        return r[3:] if r.startswith("=> ") else r

    def close(self):
        if self.proc.poll() is not None:
            return
        try:
            # SBCL first: a terminated edit leaves the one it started running.
            self.eval("(when (sbcl-running?) (remote-stop))")
            self.sock.close()
        finally:
            # edit ends the SBCL it started as it exits.
            self.proc.terminate()
            try:
                self.proc.wait(10)
            except subprocess.TimeoutExpired:
                self.proc.kill()


def wait(h, ed, form, what, secs=30):
    """Film on until FORM is true, as a person waits for the screen."""
    t0 = time.time()
    while ed.value(form) != "#t":
        if time.time() - t0 > secs:
            shot = Path(tempfile.gettempdir()) / "film-swank-stuck.png"
            ed.eval(f"(%screenshot-raw {sq(str(shot))})")
            raise SystemExit(f"waited {secs}s for {what} ({h.said!r}): {form}\n  echo: {ed.value('(echo-text)')}\n  frame: {shot}")
        h.nap(0.1)


def type_code(h, text, cps=32):
    """TEXT typed line by line; RET indents each line, as it does for a
    person, so the lines are typed without their indentation."""
    for line in text.split("\n"):
        h.type(line.strip(), cps=cps)
        h.key("return", 0.06)


class Said(Hand):
    """The hand, remembering its last caption for a failure to name."""

    said = ""

    def say(self, text, hold=0.0):
        self.said = text
        super().say(text, hold)


def film(out, fps):
    root = Path(tempfile.mkdtemp(prefix="edit-film-swank-")) / "shapes"
    root.mkdir(parents=True)
    (root / "README.md").write_text("# shapes\n\nA Lisp file, written in edit and run in SBCL over Swank.\n")
    ed = Edit(root)
    rec = Recorder(ed, out, fps)
    h = Said(ed, rec)
    ed.eval("(define (echo-text) (let ((n (%pane-row-count (mini-id)))) (if (zero? n) \"\" (%pane-row-text (mini-id) (- n 1)))))")
    ed.eval("(define (film-idle?) (and (sbcl-running?) (zero? (sbcl-sends-running))))")
    ed.eval("(define (film-line) (let ((at (%editor-cursor (editor-pane-id)))) (list-ref (string-split (%text (%editor-text (editor-pane-id))) \"\\n\") (car at))))")
    ed.eval("(define (film-buffer) (buffer-name (%editor-active-buffer (editor-pane-id))))")
    ed.eval("(define (film-call) (let ((i (debugger-current-call))) (if (and i *swank-dbg*) (debugger-call-text *swank-dbg* i) \"\")))")

    def idle():
        wait(h, ed, "(film-idle?)", "SBCL to answer", 60)

    def back_to_file():
        if ed.value("(film-buffer)") != '"shapes.lisp"':
            h.keys("C-x", "b", after=0.3)
            h.type("shapes.lisp", cps=20)
            h.key("return", 0.6)

    def search(text):
        h.key("C-s", 0.25)
        h.type(text, cps=16)
        h.key("return", 0.5)

    # ── 1. A new file ────────────────────────────────────────────────────
    h.say("edit + SBCL, SLIME's way: Swank in the image, edit the client", 3.0)
    h.say("C-x C-f  shapes.lisp  —  a new Lisp file", 0.4)
    h.keys("C-x", "C-f", after=0.6)
    h.type("shapes.lisp", cps=12)
    h.key("return", 0.8)
    h.say("Typing: RET indents each line as SLIME would", 0.3)
    type_code(h, CODE)
    h.nap(0.6)
    h.say("C-x C-s  saves it", 0.2)
    h.keys("C-x", "C-s", after=1.2)

    # ── 2. Sending ───────────────────────────────────────────────────────
    h.say("C-c C-b  sends the whole buffer — the first send starts SBCL, with Swank", 0.3)
    h.keys("C-c", "C-b", after=0.5)
    for _ in range(40):
        if ed.value("(and *edit* (equal? (%edit :pane) (mini-id)) (string-prefix? \"Start sbcl\" (%edit :prompt)) #t)") == "#t":
            h.nap(1.0)
            h.key("y", 0.2)
            h.key("return", 0.3)
            break
        if ed.value("(sbcl-running?)") == "#t":
            break
        h.nap(0.1)
    wait(h, ed, "(sbcl-running?)", "SBCL to start", 60)
    idle()
    h.nap(2.0)
    h.say("C-c C-z  the REPL — SBCL's own, and in CL-USER until it is told otherwise", 0.4)
    h.keys("C-c", "C-z", after=1.0)
    h.type("(in-package :shapes)", cps=14)
    h.key("return", 0.3)
    idle()
    h.nap(1.4)
    h.say("C-x o  back to the file", 0.2)
    h.keys("C-x", "o", after=1.0)

    h.say("C-x C-e  evaluates the expression before the cursor", 0.3)
    h.key("M-S-.", 0.3)
    h.key("return", 0.2)
    h.type("(perimeter *square*)", cps=14)
    h.nap(0.4)
    h.keys("C-x", "C-e", after=0.3)
    idle()
    h.nap(2.4)

    h.say("C-M-x  sends the definition around the cursor — compiled", 0.3)
    search("(defun dist")
    h.nap(0.4)
    h.key("C-M-x", 0.3)
    idle()
    h.nap(2.2)

    h.say("C-c C-c  compiles the definition at the cursor (SLIME's compile-defun)", 0.3)
    search("(defun perimeter")
    h.keys("C-c", "C-c", after=0.3)
    idle()
    h.nap(2.2)

    h.say("C-c C-k  compiles the whole file and loads it", 0.3)
    h.keys("C-c", "C-k", after=0.3)
    idle()
    h.nap(2.6)

    # ── 3. The REPL ──────────────────────────────────────────────────────
    h.say("At the REPL (C-c C-z), TAB completes from the running image", 0.3)
    h.keys("C-c", "C-z", after=0.6)
    h.type("(peri", cps=10)
    h.key("tab", 1.6)
    h.key("return", 0.4)
    h.type(" *square*)", cps=12)
    h.key("return", 0.4)
    idle()
    h.nap(1.8)

    # ── 4. The debugger ──────────────────────────────────────────────────
    h.say("An error breaks: the REPL lists the restarts, and the image lives on", 0.3)
    h.type("(dist (make-point :x 1) (first *square*))", cps=16)
    h.key("return", 0.3)
    wait(h, ed, "(and (positive? *sbcl-level*) (debugger-live) #t)", "the break", 30)
    h.nap(3.0)
    h.say("C-x o  to the file, then  C-h e  the debugger: the break as a page, calls and restarts as links", 0.3)
    h.keys("C-x", "o", after=0.6)
    h.keys("C-h", "e", after=0.3)
    wait(h, ed, "(debugger-showing?)", "the debugger's page", 10)
    h.nap(3.0)
    def to_dist():
        for _ in range(8):
            if "DIST" in ed.value("(film-call)"):
                return
            h.key("n", 0.6)
        raise SystemExit(f"n never reached DIST ({h.said!r}): {ed.value('(list (film-buffer) (%editor-cursor (editor-pane-id)) (film-call) (%typing-pane) (editor-typing?) *search-mode* (echo-text))')}")

    h.say("n / p  move between the calls — to DIST", 0.3)
    to_dist()
    h.nap(1.0)
    h.say("t  hides the call's locals, and shows them again", 0.3)
    h.key("t", 1.4)
    h.key("t", 2.0)
    h.say("e  evaluates in the call, its locals in scope", 0.3)
    h.key("e", 0.6)
    h.type("(point-y a)", cps=12)
    h.key("return", 0.3)
    h.nap(2.8)
    h.say("v  goes to the call's source, at the form that broke", 0.3)
    h.key("v", 2.8)
    h.say("C-h e  back to the debugger", 0.3)
    h.keys("C-h", "e", after=0.3)
    wait(h, ed, "(debugger-showing?)", "the debugger again", 10)
    h.nap(0.6)
    to_dist()
    h.nap(0.6)
    h.say("i  inspects a value in the call: here A, the point that has no Y", 0.3)
    h.key("i", 0.6)
    h.type("a", cps=8)
    h.key("return", 0.3)
    wait(h, ed, "(inspector-showing?)", "the inspector", 10)
    h.nap(3.0)
    h.say("C-h e  back, then  a  aborts the break — 0-9 would take a restart", 0.3)
    h.keys("C-h", "e", after=1.0)
    h.key("a", 0.3)
    wait(h, ed, "(zero? *sbcl-level*)", "the break to end", 10)
    h.nap(1.6)
    h.key("q", 0.6)

    # ── 5. The inspector ─────────────────────────────────────────────────
    back_to_file()
    h.say("C-c I  inspects a value: *square*, a list of points", 0.3)
    h.keys("C-c", "S-i", after=0.6)
    h.keys("C-a", "C-k", after=0.2)
    h.type("*square*", cps=12)
    h.key("return", 0.3)
    wait(h, ed, "(inspector-showing?)", "the inspector", 10)
    h.nap(2.6)
    h.say("RET on a part inspects it: the third point", 0.3)
    want = ed.value("(inspector-part-named \":X 3 :Y 4\")")
    # Down to the part's line, then onto its link: the line starts with
    # its number, the link after it.
    for _ in range(40):
        if ed.value("(film-line)").strip('"').startswith(f"{want}:"):
            break
        h.key("down", 0.25)
    h.key("end", 0.3)
    h.key("left", 0.3)
    if not ed.value("(inspector-link-at-point)").startswith('("part"'):
        raise SystemExit(f"not on a part: {ed.value('(film-line)')} {ed.value('(inspector-link-at-point)')}")
    h.nap(0.6)
    h.key("return", 0.3)
    wait(h, ed, "(and (string-contains (car *inspector*) \"POINT\") #t)", "into the point", 10)
    h.nap(2.8)
    h.say("l  goes back,  r  forward again", 0.3)
    h.key("l", 2.0)
    h.key("r", 2.0)
    h.say("q  leaves the inspector", 0.3)
    h.key("q", 1.0)

    # ── 6. Finding, and the small tools ──────────────────────────────────
    back_to_file()
    h.say("M-.  goes to a definition — SBCL is asked where it is;  M-,  comes back", 0.3)
    search("sum (dist")
    h.keys("left", "left", after=0.2)
    h.key("M-.", 2.4)
    h.key("M-,", 2.0)
    h.say("C-c C-w c  who calls DIST — RET would go to the call", 0.3)
    h.keys("C-c", "C-w", "c", after=0.3)
    h.nap(3.0)
    h.keys("C-g", "C-g", after=0.6)

    h.say("C-c C-t  traces DIST: each call and its value are said in the REPL", 0.3)
    h.keys("C-c", "C-t", after=1.4)
    h.keys("C-c", "C-z", after=0.4)
    h.type("(perimeter *square*)", cps=14)
    h.key("return", 0.4)
    idle()
    h.nap(3.2)
    h.keys("C-x", "o", after=0.4)
    h.say("C-c C-t  again untraces it", 0.3)
    h.keys("C-c", "C-t", after=1.6)

    h.say("C-c RET  expands the macro at the cursor — here LOOP;  C-c M-m  all the way", 0.3)
    search("(loop")
    for _ in range(5):
        h.key("left", 0.05)
    h.keys("C-c", "return", after=0.3)
    wait(h, ed, "(equal? (film-buffer) \"*macroexpansion*\")", "the expansion", 10)
    h.nap(3.6)
    h.key("q", 0.6)
    back_to_file()

    h.say("C-c C-d d  the name's signature and docstring", 0.3)
    search("(defun perimeter")
    h.key("left", 0.3)
    h.keys("C-c", "C-d", "d", after=3.2)
    h.key("C-g", 0.6)
    back_to_file()

    # ── 7. All of it, on one page ────────────────────────────────────────
    h.say("M-x view-swank-keybindings  —  every Swank key on one page", 0.3)
    h.key("M-x", 0.4)
    h.type("view-swank-keybindings", cps=16)
    h.key("return", 2.4)
    for _ in range(5):
        h.key("pagedown", 2.4)
    h.say("edit: cargo run --release -p edit -- FILE.lisp", 3.0)
    rec.finish()
    ed.close()
    print(f"{out}: {rec.t:.1f} s of film, {rec.written} frames; the project was {root}")


if __name__ == "__main__":
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    fps = int(sys.argv[sys.argv.index("--fps") + 1]) if "--fps" in sys.argv else 12
    try:
        film(Path(args[0]).resolve(), fps)
    finally:
        # A take that failed leaves no editor holding the port for the next.
        for e in Edit.started:
            e.close()
