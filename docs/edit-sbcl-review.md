# A Lisp UI toolkit under the modeler and the editor — review, 2026-12-15

**A REVIEW, nothing built.** It began as "what would porting `edit` to
SBCL take" and was rewritten the same day around what Kevin decided as it
went:

- *"the lisp editor would replace scm's edit"* — one editor, in Lisp;
- *"we are porting ray's modeler to lisp; that includes all of the menus,
  status, toolbars, view panes, pane layout, outliner etc."*;
- *"so I would have a shared UI toolkit that supports all of the same UI
  gizmos that modeler needs rather than replicate it."*

**The plan in one paragraph.** One UI toolkit in Common Lisp: the window,
the framebuffer and its painters, text, pane layout, the input shell
(keymaps, handlers, minibuffer, menus) and the common widgets. The modeler
and the editor are both clients of it, and neither depends on the other.
No Rust is kept: the editing half of `cosmic-text` that `edit` uses is
small, and what is left under it (a window, glyph shapes, a pseudo-
terminal) is a little foreign code that SBCL already reaches through CFFI
— `cl-gpu` has an SDL3 binding. The measurements say it will be fast
enough, and pure Lisp draws text the way `edit` draws it now (§4).

The first version of this review recommended a Lisp shell over the Rust
widget kept as a C library. **That is withdrawn.** It made sense for an
editor alone; with the modeler's panes drawn in Lisp it would put two text
renderers, two framebuffers and two event loops in one program.

Measured today on the M4 Pro: `edit` at `0ef6ad7`, ray at `0fce6845`,
SBCL 2.6.9. The harness is not in the tree (a scratch crate and two
`.lisp` files); §3 describes each run well enough to repeat it.

## 1. What exists today, and where each part goes

### What is under `edit` (other people's code)

| what it does | crate | lines | in Lisp |
| --- | --- | --- | --- |
| buffer, cursor, selection, layout, undo records | `cosmic-text` | 11,805 | **written**: the buffer kernel (§2) |
| shaping under it | `harfrust` | 32,537 | **dropped**: one monospace face, no fallback, as `edit` configures it now |
| font tables, outlines, hinting, rasterizing | `skrifa`, `swash`, `zeno` | 69,083 | `zpb-ttf` and `cl-vectors`, pure Lisp: drawn and compared (§4) |
| vi's state machine | `modit` | 1,181 | written |
| the terminal: VT emulation, pty | `alacritty_terminal`, `vte` | 15,883 | written, with libc's pty calls |
| markdown parsing | `pulldown-cmark` | 13,321 | a library, or a parser for the subset the pages use |
| window, keys, IME | `winit` | 57,387 | SDL3 through CFFI (`cl-gpu/sdl3`) |
| presenting the framebuffer | `softbuffer` | 4,851 | SDL3 |
| clipboard | `arboard` | 4,117 | SDL3 |
| PNG and JPEG | `image` | — | `pngload`, `zpng` (cl-ray has them); a JPEG reader |

`cosmic-text` is used narrowly: 25 methods of `Editor`/`Buffer`, 12
`Motion`s, 8 other `Action`s. It inserts, deletes, moves, selects, lays
out and records changes. Everything that makes the editor what it is —
undo's grouping, vi, structural editing, pairing, indent, search, rename,
highlighting, the ghost — is already `edit`'s own code on top of it.

### What is ours, by where it lands

Lines are today's, in Rust or Scheme, tests left out where a file's test
module is large. They size the work; they are not a promise of Lisp lines.

**The toolkit** — needed by the modeler whether or not there is an editor:

| part | from `edit` | from ray's modeler |
| --- | --- | --- |
| framebuffer, rects, lines, glass | `framebuffer.rs` 317 | |
| text: glyph cache, mono grid, labels, tips | `text.rs` 732 | `scene/glyphs.rs` 266 |
| theme and its slots | `theme.rs` 115, `host/themes.scm` 191 | `theme.rs` 314, `04-theme.scm` 325 |
| pane layout, dividers, focus | `app.rs` 771, `host.rs` 194 | `panes.rs` 1,460, `script/panes.rs` 645, `05-panes.scm` 905 |
| keys, keymaps, handler chains | `keys.rs` 103, `00`–`02` 449 | `00-decls.scm` 283 |
| menus, the marking menu | `03-menus.scm` 339 | `09-menus.scm` 118 |
| the minibuffer, completion in it | `04-minibuffer.scm` 809 | |
| transcript panes, the input line, popups | `textpane.rs` ~1,600 | |
| value fields, settings pages | `valuefield.rs` 122, `29-settings.scm` 705 | `18-ui-config.scm` 767, `17-settings.scm` 109 |
| toolbars, the options strip, spotlight | | `toolbox.rs` 1,673, `optionstrip.rs` 329, `spotlight.rs` 814 |
| tabs, scrollbar | in `editorpane.rs`, `35-tabs.scm` 128 | |

About 6,600 lines from `edit` and 8,000 from the modeler.

**The editor, on the toolkit:**

| part | today |
| --- | --- |
| the buffer kernel (new: replaces `cosmic-text`) | — |
| the editor pane: draw, row cache, vi, undo, search, ghost, markdown view | `editorpane.rs` ~5,000 without tests |
| structural editing | `sexp.rs` 948 |
| languages: Scheme, Lisp, Rust lexing and indent | `language/` 3,020, and `scm-text`'s scan |
| buffers, files, search, ex, completion, xref, help | shell `05`–`11`, `16`–`19`, `23`, `24`: ~4,100 |
| Lisp in the image: sends, debugger, inspector, xref, tools | `27`, `30`–`34`: 2,475 today, **smaller in Lisp** — its own image it asks directly; the Swank client is only for another image |
| the terminal pane | `termpane.rs` 568, `13-term.scm` 201 |
| the agent pane and suggestions | `agent.rs` 1,817, `suggest.rs` 1,066, shell 2,127 |
| language servers, file watching, pipes | `lsp.rs` 1,243, `watch.rs` 435, `pipe.rs` 361 |
| movies, pictures | `video.rs` 356 |

**The modeler, on the toolkit** — its own port, not sized here: the 3D
view panes and their rasterizer (`raster.rs`, 4,841), picking, tools,
the outliner, the scene bridge, and about 20,000 lines of Scheme.

**What goes:** `scm_binding/` (11,386, the binding to scm), the Scheme
shell once ray's Rust modeler is retired, and scm run INSIDE the editor
(the editor's image as a Scheme backend, the reader's warnings, the break
pane). Scheme stays an edited language, sent to a separate `scm` as now.

## 2. The buffer kernel

What replaces `cosmic-text`, and all it has to be:

- lines of text; insert and delete a range;
- a cursor and a selection; the twelve motions; click, double-click,
  triple-click and drag;
- a change record per edit, applied and reversed (undo's stacks and
  grouping are the editor's, as now);
- layout: character to pixel and back. On one monospace face that is a
  grid, plus wrapping, plus the markdown view's lines of mixed size;
- per-span colour and style, which the lexers set.

Not in it: shaping, bidirectional text, font fallback. A character the
face lacks draws as a box, as it does today.

**What it buys:** the buffer is a Lisp object. An extension holds it and
walks it; nothing is asked for through a foreign call.

## 3. Speed

**The bar** — `edit` now, a 12,745-line Scheme file, 2880×1800 at scale 2:

| | now |
| --- | --- |
| start, to the file open | 419 ms |
| first draw | 14.5 ms |
| a redraw with nothing changed | 1.2 ms |
| a typed character: handled / drawn | 2.35 ms / 6.6 ms |
| a wheel step: handled / drawn | 0.01 ms / 1.6 ms |

Most of the 419 ms is scm's interpreter reading the shell, and the
2.35 ms is the shell's handlers interpreted. Compiled Lisp from a saved
core does both faster: a bare SBCL starts in 36 ms.

**Painting.** `text::blend` over every pixel of that window (5.18 Mpx),
the same code in each language, best of 20:

| | blend | a solid fill |
| --- | --- | --- |
| Rust (`-O3`, vectorized) | 2.39 ms, 0.46 ns/px | 0.15 ms |
| SBCL (`speed 3`, typed arrays, scalar) | 9.04 ms, 1.74 ns/px | 0.72 ms |

3.8 times slower, because SBCL does not vectorize. In absolute terms:
blending EVERY pixel of a retina window is 9 ms, and a text frame blends
a small part of them. The toolkit holds 60 frames a second without
tricks; it should cache drawn rows, as `editorpane.rs` does, and repaint
only panes that changed, as the modeler does.

**The collector.**

| heap | a nursery collection after a burst of garbage | a full collection |
| --- | --- | --- |
| 34 MB (an editor's) | 0.34 ms | 1.8 ms |
| + 180 MB boxed (a scene's) | 0.56 ms | 52.8 ms |
| + 400 MB unboxed (meshes, pixels) | 0.87 ms | 50.3 ms |

Nursery collections are invisible at every size. A full one costs by the
BOXED data alive: about 50 ms at 180 MB, three frames. Unboxed data is
nearly free. So the rule for everything in the modeler's image is
cl-ray's rule already: scene data in unboxed arrays, nothing allocated
per frame.

**Not measured, and the larger risk:** the modeler's 3D view. Its CPU
rasterizer is the heaviest per-frame code in either program, and it is
pixel loops of the kind SBCL ran 3.8 times slower here, not the scalar
floating-point kernels where cl-ray reached 1.03× of Rust
(`cl-ray/docs/performance-history.md`). That belongs to the modeler's
plan, and should be the first thing that plan measures.

## 4. Glyphs: pure Lisp matches what `edit` draws now

**Drawn and compared 2026-12-15** (T0's first experiment). The premise of
this section's first version was wrong: `edit`'s default text mode is
`:smooth` — NO hinting, the pen on quarter pixels, coverage through a 0.65
gamma (`text.rs`; Kevin's pick from the four-way comparison of
2026-09-14, "at every scale he tried"). So hinting is not what there is
to match, and FreeType buys nothing the default uses.

The same four lines and the tab's label, three ways, at scale 1 and 2:
[`glyphs-scale-1.png`](edit-sbcl-review/glyphs-scale-1.png),
[`glyphs-scale-2.png`](edit-sbcl-review/glyphs-scale-2.png).

- **A** — `edit` today, its default: the real editor pane, screenshotted.
- **B** — pure Lisp: `zpb-ttf` reads the outlines, `cl-vectors`
  antialiases them, the same recipe as `:smooth`
  ([`glyphs.lisp`](edit-sbcl-review/glyphs.lisp), 110 lines, from
  Quicklisp, no foreign code).
- **C** — `edit`'s hinted mode (`:crisp`), for reference.

To my eye A and B are the same text at both scales, in both faces
(JetBrains Mono and IBM Plex Sans). **Kevin's eye decides**, on the Mac
and on kevinixpc's monitor; view them at actual size.

**One real difference: ligatures — and they are KEPT** (Kevin,
2026-12-15: *"I love ligatures"*). A draws `->`, `<=`, `/=`, `!=`, `=>`
as JetBrains Mono's joined forms; B draws the characters
([`ligatures-scale-2.png`](edit-sbcl-review/ligatures-scale-2.png)).
That is `cosmic-text`'s shaping, the one thing it does for the editor
pane that the kernel of §2 would not.

What keeping them takes, read from the font itself: JetBrains Mono has
no `liga` feature. Its ligatures are the `calt` feature — 154 lookups of
chained context (GSUB type 6, formats 1, 2 and 3) that call single
substitutions (type 1, formats 1 and 2), the usual way a coding font
does it: `-` becomes a spacer and `>` the long arrow. So the Lisp
renderer needs that much of the substitution table and no more: coverage
tables, class definitions, lookup types 1 and 6, applied in order along
a line. `zpb-ttf` reads none of it. It is a bounded piece of the
OpenType specification — some hundreds of lines — and it has an exact
test: the picture above, B made to match A.

**A glyph costs 67 µs to rasterize** in Lisp at 13 px and 73 µs at 26
(the 94 printable ASCII glyphs, 20 times over, nothing cached). With a
cache keyed by glyph, size and quarter-pixel, as swash's is, that is paid
once: about 25 ms for a face's ASCII at four positions.

## 5. Order of work

**T0 — two experiments, before any plan.**

1. *Glyphs.* **Done, §4**: pure Lisp draws what `edit` draws. Left:
   the `calt` substitutions in Lisp, so ligatures draw (§4).
2. *The loop.* An SDL3 window from SBCL showing a Lisp buffer of that
   12,745-line file through the chosen glyphs; a typed character
   inserted by a Lisp handler; §3's four timings taken again. A go if a
   key is handled and drawn no slower than now, and a handler can be
   redefined from a second thread while the window is up.

**T1 — the toolkit's floor:** window, framebuffer, painters, text, theme.
**T2 — the input shell:** keys, keymaps, handlers, minibuffer, menus.
**T3 — layout and the common widgets:** panes, transcripts, popups, value
fields, toolbars, tabs.

Then the two clients, in either order or together:

- **the modeler's panes** (its own plan);
- **the editor:** the buffer kernel, the editor pane, the languages, and
  then terminal, agent and the rest by how much they are used.

**The editor is never in the modeler's way.** Today's `edit` attaches to
a running SBCL over Swank (`M-x sbcl-connect`), so the Lisp modeler is
written, run and debugged from it until the Lisp editor can take over.

**Extract, do not design.** Each toolkit part is a port of something in
the tables of §1 that is already written and tuned. What the modeler
actually uses decides what goes in.

**The tests are the specification.** `edit`'s session tests drive the
whole shell (press, key, draw, read the pixels); each part moves with its
tests rewritten against the Lisp one.

## 6. Decisions

- **Taken (Kevin, 2026-12-15):** ligatures are kept (§4); unhinted text
  is the look to match — *"the hinted mode looks the worst"*; the Lisp
  editor replaces scm's `edit`;
  ray's modeler is ported to Lisp; one shared toolkit under both.
- **Taken (Kevin, 2026-12-15): the repositories.** ONE NEW repository
  holds the toolkit and the editor, as separate ASDF systems (they change
  together; the editor is the toolkit's most demanding client). The
  modeler lives in cl-ray and depends on the toolkit. The editor never
  depends on cl-ray, nor the modeler on the editor. scm keeps Scheme, and
  the Rust `edit`, frozen, until ray's Rust modeler is retired; this
  document moves to the new repository when it exists.
- **Taken (Kevin, 2026-12-15): the names.** No hyphens — *"I don't
  really like cl-ray or cl-edit or cl-gpu because you have to type '-'"*.
  The new repository is **`deck`**; the toolkit is the system and package
  **`deck`**; the editor is the system and package **`edit`** (its own
  `edit.asd` in the `deck` repository). cl-ray keeps its name for now and
  is renamed later — to `ray`, which no renderer is called, once the Rust
  one has given the name up.
- **Open:**
  - the SDL3 binding: left in cl-wgpu (`cl-wgpu/sdl3`) and depended on,
    or moved to the new repository with cl-wgpu depending on it;
  - the new repository private or public;
  - the editor in the modeler's image or its own. The toolkit makes it
    the same code either way; §3's full-collection figure is the reason
    to measure cl-ray's boxed heap with a real scene before making
    in-image the default;
  - what of scm-in-the-editor is kept by moving it to the separate `scm`
    process (warnings, the break pane), feature by feature.
