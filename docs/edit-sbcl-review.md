# `edit` in SBCL — architecture review, 2026-12-15

**A REVIEW, nothing built.** Kevin: *"can we do an architecture review to
look at a port of edit to sbcl. in this case the embedded language is lisp
itself. My major concern is the editor crate that we use in rust and how
much work it would be to reimplement that. Also performance. we would want
it to be just as fast (from a user's perspective)."*

**The short answer.** Port the SHELL to Lisp and keep the Rust widget
underneath it as a C library. The Rust text stack is about 200,000 lines of
other people's code, and it is the part with no Common Lisp equal; the part
that is ours to port is about 8,000 lines of Scheme. `edit` was laid out for
this: outside `scm_binding`, no file names the VM (`layering.rs` checks
it), and the plan said why — *"a second extension language would be a
second binding over the same widget, not a rewrite."* Done that way the
drawing is the same code at the same speed, and the handlers get faster,
not slower. A rewrite of the whole thing in Lisp is possible and would be
fast enough, but it would look and behave worse for a long time.

Everything measured here was measured today on the M4 Pro, `edit` at
`0ef6ad7`, SBCL 2.6.9. The harness is not in the tree (a scratch crate and
two `.lisp` files); the numbers are repeatable from the descriptions.

## 1. What "the editor crate" is

It is not one crate. `cosmic-text` is the one `editorpane.rs` names, but it
stands on three more, and the editor has other dependencies as deep:

| what it does | crate | lines (its `src/`) |
| --- | --- | --- |
| buffer, cursor, selection, layout, wrapping, hit-testing, undo records | `cosmic-text` 0.19 | 11,805 |
| shaping (which glyph, where) under cosmic-text | `harfrust` | 32,537 |
| font tables, outlines, hinting | `skrifa` | 36,526 |
| glyph rasterizing, hinted, subpixel | `swash` + `zeno` | 32,557 |
| vi's state machine | `modit` | 1,181 |
| the terminal: VT emulation, pty, scrollback | `alacritty_terminal` + `vte` | 15,883 |
| markdown parsing (help, settings, the agent's replies) | `pulldown-cmark` | 13,321 |
| the window, keys, IME, on macOS, Wayland, X11 | `winit` | 57,387 |
| putting the framebuffer on screen | `softbuffer` | 4,851 |
| the clipboard, on three systems | `arboard` | 4,117 |

About 210,000 lines. Against that, what `edit` itself is:

| | lines |
| --- | --- |
| the widget (`src/widget/`: editorpane, textpane, text, termpane, video, framebuffer) | 10,319 |
| the languages (`src/language/`: Scheme, Lisp, Rust lexing and indent) | 3,020 |
| agent, suggest, lsp, watch, pipe, app, sexp, … (`src/*.rs`) | 8,247 |
| the binding to scm (`src/scm_binding/`), over half of it tests | 11,386 |
| the shell, in Scheme (`edit/scm/`) | 13,921 |

**How much of cosmic-text the editor uses is small**: 25 methods of
`Editor`/`Buffer` (the commonest are `with_buffer`, `cursor`, `set_cursor`,
`set_selection`, `shape_as_needed`, `layout_runs`, `insert_at`,
`delete_range`), 12 `Motion`s and 8 other `Action`s. The buffer and cursor
half of that could be written in Lisp in a couple of thousand lines. What
could not be is what is UNDER it: hinted glyphs at the quality the editor
has now. That was worked for (`text.rs`: "the CoreText gap, narrowed";
the hinting and subpixel switches), and the Common Lisp font libraries I
know of (zpb-ttf with cl-vectors) rasterize outlines without hinting. *I
have not checked today what else exists; that is from memory.*

## 2. The speed to match

A 12,745-line Scheme file (all of `edit/scm/` joined), a 2880×1800 window
at scale 2, through the standalone's own `Session` and `app::draw`:

| | now |
| --- | --- |
| start, to the file open | 419 ms |
| first draw | 14.5 ms |
| a redraw with nothing changed | 1.2 ms |
| a typed character: handled | 2.35 ms |
| a typed character: drawn | 6.6 ms |
| a wheel step: handled / drawn | 0.01 ms / 1.6 ms |

Two things in that are not about Rust. The 2.35 ms to HANDLE a key is the
Scheme shell running its handlers in scm's interpreter; and most of the
419 ms start is that interpreter reading 14,000 lines of shell. Compiled
Lisp does both faster: an SBCL with nothing loaded starts in 36 ms, and a
saved core starts with the shell already compiled.

## 3. What SBCL does with the same work

**The pixel loop.** `text::blend` over every pixel of that window
(5.18 Mpx), the same code in each, best of 20:

| | blend | a solid fill |
| --- | --- | --- |
| Rust (`-O3`, which vectorizes it) | 2.39 ms (0.46 ns/px) | 0.15 ms |
| SBCL (`speed 3`, typed arrays, scalar) | 9.04 ms (1.74 ns/px) | 0.72 ms |

SBCL is 3.8 times slower here because it does not vectorize, where
cl-ray's kernels reached 1.03× of Rust (`cl-ray/docs/performance-history.md`)
on scalar floating-point code. But the absolute figure is what a user
feels: blending EVERY pixel of a retina window is 9 ms, and a text frame
blends a small part of them. A pure-Lisp painter would hold 60 frames a
second; at 120 it would need the row cache the Rust one has.

**The collector.** A pause is the other way an editor feels slow.

| heap | a nursery collection after a burst of garbage | a full collection |
| --- | --- | --- |
| 34 MB (an editor's) | 0.34 ms | 1.8 ms |
| + 180 MB of boxed data (a scene's) | 0.56 ms | 52.8 ms |
| + 400 MB unboxed (meshes, pixels) | 0.87 ms | 50.3 ms |

Nursery collections are under a millisecond at every size: nothing a user
sees. A FULL collection costs by the boxed data alive, about 50 ms at
180 MB — three frames, noticed if it lands on a keystroke. Unboxed data
is nearly free. So an editor in its own image never pauses visibly, and
an editor INSIDE a modeler's image is as smooth as that image's boxed heap
is small. cl-ray's kernels already allocate nothing per frame; its scene
data is the thing to watch.

## 4. The three ways

### A. A Lisp shell over the Rust widget — recommended

`edit`'s widget, languages and window become a C library (a `cdylib`); SBCL
loads it with CFFI; the shell is Lisp.

- **What is reused, unchanged:** everything in §1's first table, and
  `src/widget/`, `src/language/`, the agent, suggest, lsp, watch — about
  21,000 lines of ours on top of the 210,000.
- **What is written:**
  - *The C face of the prims.* There are 257. 147 are declared with
    `prim!`, whose bodies were written "against no VM" (`core()` takes
    numbers and strings), so a second arm of that macro can emit the
    `extern "C"` function beside the Scheme one. The other 110 (agent,
    remote, swank, the session) are written against `scm::Val` and need
    doing by hand, or are not needed (below).
  - *The shell.* 13,921 lines of Scheme. About 7,900 are the editor proper
    (keymaps, handlers, minibuffer, menus, buffers, files, search, ex,
    completion, settings, tabs, the host); 2,100 are the agent pane and
    suggestions. The rest reaches other processes: 2,475 for SBCL over
    Swank, 850 for scm, Guile and ray. In a Lisp editor the Swank CLIENT
    is only wanted for attaching to ANOTHER image; its own image it asks
    directly. Scheme to Lisp is close to transliteration for this code
    (closures, lists, hash tables, `match`), and cl-ray already reads
    Scheme.
  - *The loop.* winit must own the main thread on macOS. So SBCL's main
    thread calls the library's `run`, and the library calls back into Lisp
    for each key, press and wake — one thread, as the shell is now. Swank
    runs on another thread, which is what makes the editor redefinable
    while it runs.
- **Speed:** the drawing is the same machine code. Handling a key is
  compiled Lisp instead of interpreted Scheme. A CFFI call costs tens of
  nanoseconds and a key makes a few dozen.
- **Unknowns, each small enough to spike:** SBCL and AppKit on one main
  thread (float traps have to be masked around foreign calls; cl-wgpu's
  spike has already put a window up from SBCL on macOS); callbacks into
  Lisp only ever from the main thread (the library's reader threads —
  terminal, agent, Swank — already hand over through `wake`, so this is
  how it works now); strings across the boundary as UTF-8 buffers.
- **What it is not:** "the editor in Lisp". The buffer is a Rust object;
  Lisp code asks it for text, it does not hold the text. An extension
  walks the buffer through calls, as the Scheme shell does today.

### B. All of it in Lisp

- Buffer, cursor, undo, layout for a monospace face: tractable, a few
  thousand lines.
- Glyphs: unhinted outlines unless hinting is written, or FreeType is
  called through CFFI — which is option A's foreign code again, with a
  worse library than the one we have.
- The terminal: a VT emulator and pty handling to write or adopt.
- The window, keys, IME and clipboard: no pure-Lisp route on macOS or
  Wayland. GLFW or SDL through CFFI, so B needs foreign code too.
- Markdown, vi's state machine, image decoding: each rewritten or found.
- **Speed: enough** (§3), with care about allocation per frame.
- **Cost:** the largest by far, and most of it is spent getting back to
  what the editor does today. Its one real gain over A is that the buffer
  is a Lisp object.

### C. Leave `edit` as it is

It already edits Lisp well over Swank (W0–W9) and attaches to a running
image. It costs nothing. What it does not give is the thing asked for:
the editor extended in the language being edited, from the image itself.

## 5. Recommendation

**A, behind a spike.** Before any plan:

- **L0, the spike.** The library as a `cdylib` with a dozen prims; a
  window opened from SBCL; a file shown; a typed character inserted by a
  Lisp handler; the same four timings as §2. A go if a key is handled and
  drawn no slower than now, and a second Lisp thread can redefine the
  handler while the window is up. Its size is days, not weeks.
- If it is a go, the port is the shell, file by file in the order they
  load, each with its tests moved — the standalone's session tests are
  the specification, and there are a great many of them.

**Two things the review left open.**

- *One editor or two.* **DECIDED 2026-12-15 (Kevin): "the lisp editor
  would replace scm's edit."** One shell, in Lisp. What follows from it:
  - Scheme stays an EDITED language: its lexer and indent are in the
    library, and a Scheme buffer sends to a separate `scm`, which is
    already the default (`files_default_to_a_separate_scm`).
  - What runs scm INSIDE the editor goes, or moves to that separate
    process: the editor's own image as a Scheme backend
    (`run-in-editor-image`), warnings from scm's reader (22-warnings,
    `warn.rs`), the break pane (12-error-pane, `breaks.rs`). To settle in
    the plan, feature by feature.
  - The Scheme shell cannot be deleted the day the Lisp one works: ray's
    Rust modeler loads it. It is frozen then, and goes when cl-ray's
    modeler replaces that one.
  - The library need not link scm at all, which removes the second
    collector from the process.
- *In the modeler's image, or beside it.* A makes either possible. §3's
  collector figures are the argument for beside it until cl-ray's boxed
  heap is measured with a real scene loaded.
