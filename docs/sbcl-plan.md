# Common Lisp in `edit`, through SBCL — plan, 2026-11-17

> **Superseded in part (2026-12-13, [swank-plan.md](swank-plan.md) W9).**
> SBCL now runs over Swank, SLIME's server. L1's protocol server and L7's
> break loop are gone from `serve.lisp`, which is a library Swank's
> requests call: the sends, completion, describe, the hints, the read
> check (L4) and the compiler's warnings (L6) below still hold as
> described, served through Swank; L5's M-. asks Swank first. The
> debugger is swank-plan's W4, not L7.

**DONE (2026-11-17).** Every stage — L0 (the measurements), L1 (the
server), L2 (the language), L3 (the shell), L7 (the debugger), L4 (the read
marks), L5 (`M-.`) and L6 (the compiler's warnings) — is built and below. A
`.lisp` file sends to SBCL, an error is a break at the REPL panel, what
SBCL cannot read is marked, `M-.` finds a definition loaded or not, and
what the compiler says of a sent form is marked at it. Stepping and the
inspector stay out (D6). Kevin, 2026-11-17: *"I would probably switch to edit if it
supported all of the L features"* — so all of L1–L7, in D6's order (L1–L3,
L7, L4–L6), with each decision as recommended.

Kevin, 2026-11-17: *"what is the level of effort to support sbcl to the
same level as guile or scm?"* — and, after the Guile reader check landed:
*"then we can plan for sbcl."*

So: a `.lisp` buffer in `edit` whose sends go to an SBCL the editor starts,
with the same keys, transcript, REPL panel, completion, describe and read
marks a Guile buffer has — **about a day of work** — and then SBCL's own
debugger in the REPL panel, half a day more. The stages are below.

**This is not [cl-plan.md](cl-plan.md).** That document proposes a Common
Lisp *implementation* in Rust. This one uses SBCL as it is, as an external
process the editor talks to — the way it uses Guile. Nothing here depends
on that plan or constrains it; a CL built there could later answer the same
protocol and be a second backend for the same buffers.

## What "the same level as Guile" is

What a Guile buffer has today, each with where it comes from:

| | Guile gets it from | size |
|---|---|---|
| sends (`C-x C-e`, `C-M-x`, `C-c C-r`, `C-c C-b`), values and errors in the transcript | `edit/guile/serve.scm`: a server in Guile speaking scm's REPL protocol ([repl.md](repl.md)) | 223 lines |
| the REPL panel, in Guile's prompt | the shell, following the buffer's backend | — |
| completion and describe from the live image | the protocol's `complete` and `describe` | in `serve.scm` |
| interrupt of a runaway | a second connection (`:interrupt` is out of band) | in `serve.scm` |
| highlighting, indentation, structural editing | `language/guile.rs`, over Scheme's scanner | 75 lines |
| read marks | brackets from the editor; the rest from Guile's own reader (2026-11-17) | `readcheck.rs`, 15-guile |
| start, stop, mode, detection | `15-guile.scm` | ~130 lines |

**Not at Guile's level, and so not in this plan's baseline:** scm's
warnings (a name nothing binds, a wrong count of arguments) — though SBCL
turns out to give them for free, which is L6 — and SLIME's inspector and
who-calls. **The debugger IS in the plan** (L7): the first draft left it
out, and Kevin asked why — *"it's built into the sbcl repl"* — which is
right, and the answer is below.

## L0 as measured (2026-11-17)

SBCL 2.6.4 on this machine, by a probe script. Each line is something the
stages below lean on.

| question | answer |
|---|---|
| threads, sockets, introspection | `:sb-thread` is a feature; `sb-bsd-sockets` and `sb-introspect` load with `require`. No library from outside SBCL is needed. |
| start-up | 0.33 s with `~/.sbclrc` (which here loads Quicklisp), 0.02 s with `--no-userinit`. |
| eval, values, output | `(multiple-value-list (eval form))` with `*standard-output*` rebound gives values and what was printed, separately; `(values 1 2)` prints as `1, 2`. |
| an error | a condition, caught by `handler-case`; `princ` of it is SBCL's message (`The value 5 is not of type LIST…`), what was printed before it is kept; `sb-debug:print-backtrace` inside a `handler-bind` gives the calls. |
| completion | `apropos-list` and the package's symbols; symbols are upper case inside and are shown lower case. |
| describe | `(documentation 'sq 'function)` → the docstring; `sb-introspect:function-lambda-list` → `(X)`, and for `mapcar`, `(FUNCTION LIST &REST MORE-LISTS)`. |
| where a function is defined | `sb-introspect:find-definition-source` → the file. (For `M-.`, L5.) |
| interrupt | `sb-thread:interrupt-thread` with a function that signals: a thread in `(loop)` stopped and reported `interrupted`. |
| the reader's verdict, with a place | `reader-error` and `end-of-file` are distinct conditions, and `file-position` of the string stream is where it stopped. Seen: an unmatched `)`, `Package FOO does not exist`, `Symbol "X" not found in the COMMON-LISP package`, `unrecognized character name`, `dot context error`, `illegal sharp macro character`; `end-of-file` for an open list, an open string and an open `#|`. `#+`/`#-`, `\|a b\|`, `#p""`, `#'`, `#(`, `#:x`, `1/2` read. |
| **reading interns** | Reading `(zzprobe-new-symbol 1)` in `CL-USER` left that symbol in `CL-USER`. Read in a temporary package with the same use-list, it did not — and `car` still read. So the read check reads in a throwaway package. |
| **`#.` and the read check** | With `*read-eval*` nil — which a check that must not RUN anything needs — `#.(+ 1 2)` is a reader error ("can't read #. while \*READ-EVAL\* is NIL"). That one message is not the user's mistake and is not marked. |
| **warnings as data** | Compiling `(lambda (x) (undefined-fn-zz x) (car 1 2))` signalled two `warning`s that a handler collected: `The function CAR is called with two arguments, but wants exactly one.` and `undefined function: UNDEFINED-FN-ZZ`. SBCL's `eval` compiles, so a send of a `defun` can report these with no extra pass. |

### The debugger, measured

SBCL's own debugger is a loop on the terminal: it prints the restarts and
reads a choice from standard input. A server has no terminal — started as
this one is, the debugger would wait for a line that never comes and the
send would hang. That is the only reason it does not work "for free", and
it is not a reason to go without: everything the debugger offers is
available to the program that hit the error, **before** the stack unwinds.
Probed (2026-11-17), with the next requests standing in for typed lines:

| case | what happened |
|---|---|
| `(* 2 unbound-thing-zz)`; then evaluate `(+ 1 2)` in the break; then restart `USE-VALUE` with 42 | the restarts listed (`CONTINUE`, `USE-VALUE`, `STORE-VALUE`, ours, SBCL's); `=> 3` while the error stood open; then the ORIGINAL send finished, answering 84 |
| `(car 5)`; then abort | the send answers as given up; the server is at top level |
| `(cerror "Go on anyway." …)`; then `CONTINUE` | the send went on and answered its value |
| `(break "look here")` — which calls the debugger without signalling | caught by `sb-ext:*invoke-debugger-hook*`; `CONTINUE` returned from it |
| an error INSIDE the break | a second level, with its own restarts; aborting it and then the first unwound both |
| the frames, and a local | `sb-di` walked the stack to a function compiled with `(debug 3)` and read its variables: `((DOUBLED 42) (SECRET 21))` |

So the debugger is a **break loop inside the request**: a `handler-bind`
(and the debugger hook, for `break`) that, instead of unwinding, answers
the send with the error, its restarts and its frames, and then serves the
connection's next requests from inside the error — an expression
evaluates there, a number invokes that restart, and the send that broke
either finishes with a value or is given up. It is the built-in debugger's
behaviour, with the REPL panel as its terminal.

## The shape

    edit/sbcl/serve.lisp        the server: scm's REPL protocol, in Common Lisp
    edit/src/language/lisp.rs   highlighting, indentation, bracket marks
    edit/scm/27-lisp.scm        start/stop, the backend, the mode, detection
    scm_binding/readcheck.rs    (as built for Guile) the reader's marks

**The protocol does not change.** `scm --serve`, the Emacs mode and Guile's
`serve.scm` are untouched, and the Rust client (`scm_binding/remote.rs`)
needs nothing new. What Common Lisp needs beyond the six requests —
evaluating in a buffer's PACKAGE, completing and describing there, reading
without evaluating — is asked for as an ordinary `eval` of a call into the
server's own package, the way the Guile read check is an `eval` of a form
that only reads:

    (:op eval :id 7 :code "(edit-serve:in \"MY-PKG\" \"(defun sq (x) (* x x))\")")
    (:op eval :id 8 :code "(edit-serve:read-check \"…buffer text…\" \"MY-PKG\")")

The answer is a value like any other, which the shell reads.

**The buffer's package is the buffer's**, as in SLIME: a send from a file
evaluates in the package of the nearest `(in-package …)` above the point,
found by the shell from the text. The REPL panel keeps its own, changed by
typing `(in-package …)` at it. A package that does not exist yet falls
back to `CL-USER` and the answer says so.

**Above its first `in-package`, a file is in the package its loader gives
it** (2026-12-12). cl-ray's scene files have no `in-package`; the `cl-ray`
command loads them in `CL-RAY-USER`, so asked in `CL-USER` their verbs
named nothing: no completion, no argument hint, and a send of
`(add-sphere …)` was an undefined function. Where a file starts is, in
order: the `Package:` of an Emacs mode line on its first line
(`;;;; -*- Package: CL-RAY-USER -*-`); the package of the first rule in
`*lisp-file-packages*`, `(DIRECTORY . PACKAGE)`, whose directory holds the
file; else `CL-USER`. Sends (a whole buffer's too), completion, describe,
the argument hint, `M-.` and the suggester's hints all ask there. **At the
REPL's line they ask in the REPL's package** (`lisp-ask-package`), which an
`(in-package …)` typed there moves, and the line shows the argument hint
of the form being typed as a buffer does.

**The language is `lisp`, the backend is SBCL.** Nothing in the language
file is SBCL's; everything in `serve.lisp` may be. A second implementation
would be a second server script, not a second language.

## Stages

Each leaves the suite green; the tests that need SBCL skip without it, as
Guile's do without Guile.

| | what | exit criterion |
|---|---|---|
| **L0** ✔ | Measure SBCL (above). | this table |
| **L1** ✔ | **The server.** `edit/sbcl/serve.lisp`: a listener on the address it is given, a thread for each connection; `eval` (every form of the text, in order; the last one's values; what was printed; warnings collected and returned with the output), an error as its message with the calls it raised in, `complete`, `describe`, `parse`, `ping`, and `interrupt` from a second connection. The debugger never opens: `sb-ext:*invoke-debugger-hook*` answers an error instead. `*standard-input*` is empty, so a `(read-line)` ends rather than hangs. | the protocol's own conformance, driven from Rust as `remote.rs`'s tests drive scm and Guile: a value, output with a failure, a multi-form send, completion of a name just defined, describe with docstring and lambda list, an interrupt of `(loop)` that leaves the server up |
| **L2** ✔ | **The language.** `language/lisp.rs`: Scheme's scanner with Common Lisp's differences — `#\|…\|#`, `#\\Space`, `\|a symbol\|`, `#'f`, `#+x`/`#-x`, `:keyword` and `#:uninterned`, `pkg:name`; indentation by a table of body forms (`defun`, `let`, `when`, `flet`, `loop`…); the bracket marks Guile's has. Structural editing allowed for it. | a file of awkward cases highlights and indents as expected; a stray `)` and an open form are marked with no SBCL running |
| **L3** ✔ | **The shell.** `27-lisp.scm`: `sbcl-start`/`-stop`, `lisp-mode`, detection (`.lisp`, `.lsp`, `.cl`, `.asd`), the backend (the remote backend, with `:complete`, `:doc`, `:signature` asking in the buffer's package), the running-process hook so TAB asks SBCL, the buffer's package from its `in-package`, the REPL panel's prompt (`CL-USER> `, following the REPL's package) and its own "is this whole?" (brackets — scm's reader does not read `#'f`). | against a real SBCL: each send key, `=> 49`, `=> SQ` for a `defun` (which Common Lisp answers itself), an error's message, describe on a name and on an argument, TAB in the buffer and at the REPL offering a function just sent, a two-package file sending each form to its own package |
| **L4** ✔ | **Read marks.** SBCL's reader on the buffer's text, through `readcheck.rs` as built: `edit-serve:read-check` reads in a throwaway package with the buffer's use-list and `*read-eval*` nil, and answers where it stopped. | `#\\notachar` and `(foo:bar)` are marked on their line in SBCL's words; `#.(…)` is not; mending clears the mark; reading leaves no symbol behind in the user's package |
| **L5** ✔ | **`M-.`.** Ask SBCL where a name is defined (`sb-introspect`), falling back on the editor's own index of `defun`/`defmacro`/`defvar` forms for a file never loaded. | `M-.` on a call jumps to its `defun` in another file, loaded or not; `M-,` comes back |
| **L6** ✔ | **Warnings — past Guile's level.** What SBCL's compiler says of a form when it is sent (an undefined function, a wrong count of arguments, an unused variable) shown under the send, and marked in the buffer at the form. | sending a `defun` that calls a function that does not exist says so, and the form is marked until it is sent again clean |

| **L7** ✔ | **The debugger.** An error does not unwind: the send is answered with the message, the restarts numbered and the frames, and the connection is in a BREAK — the REPL panel's prompt says so (`CL-USER[1]> `, SBCL's own `0]` counting levels). At it: a number takes that restart (one that wants a value asks for it), an expression evaluates inside the error, `:abort` gives the send up, `:top` gives up every level. The error pane (`C-h e`) shows the frames, with the locals of code compiled with `(debug 2)` or more. A send from a buffer while in a break evaluates in the break too. | the probe's six cases through the editor: `USE-VALUE` finishes the original send with its value; `CONTINUE` after a `cerror`; `(break)`; an error inside a break and out of both; a frame's locals in the error pane; and Escape/interrupt of a runaway lands in a break rather than losing the work |

L1–L4 are "the same level as Guile". L5 is what Guile gets from the
editor's Scheme index and Common Lisp does not. L6 and L7 are where SBCL
gives more than Guile does — and L7 is the part of Common Lisp that people
who use it would miss first.

Sizes, from Guile's: the server about 350 lines (packages, lambda lists and
the debugger hook are what Guile's did not need); the language about 200;
the shell about 200; tests and this document's "as built" sections beside
them.

## L1 as built (2026-11-17)

*Gone in swank-plan W9: the server below was replaced by Swank.*

`edit/sbcl/serve.lisp`, 460 lines, loaded as

    sbcl --noinform --disable-debugger --load serve.lisp --end-toplevel-options 127.0.0.1:PORT

and listening in 0.1 s without an init file. It answers every request the
protocol has, as `edit/guile/serve.scm` does, a thread per connection.

- **Requests are read by a reader of the server's own**, not Common
  Lisp's: the wire spells strings as Scheme does (`\n`, `\t`), which CL's
  reader would take as `n` and `t`. It reads only the plist a request is,
  and interns nothing a client sends.
- **`eval`** reads the text's forms one at a time in the connection's
  `*package*` and evaluates each; the answer is the last one's values,
  printed and joined with `, ` (`; No values` for none), and everything
  printed to standard, error or trace output. `*`, `**`, `/`, `+` and the
  rest are kept as SBCL's REPL keeps them. `(in-package …)` lasts for the
  connection (the REPL panel's), not for a buffer's next send — the
  buffer's own package is L3's.
- **The compiler's warnings** come back in the output, one line each
  (`; warning: The function CAR is called with two arguments…`,
  `; style-warning: undefined function: …`), and as a `:warnings` list,
  which the client ignores today and L6 will read.
- **An error** answers with its report (the reader's `Stream: …` paragraph
  taken off) and the calls it was raised in, from the one that signalled
  outwards, with the server's frames, `EVAL`'s and the signalling
  machinery's taken out: `(INNER 5)`, `(OUTER 4)`. A tail call leaves no
  frame — SBCL's, not the server's. A top-level form `eval` compiled into
  an anonymous function shows as the form, so an interrupted `(loop)` is
  `(LOOP)`. A send whose text does not read answers what is wrong with the
  text and no calls.
- **The debugger never opens.** `sb-ext:*invoke-debugger-hook*` and
  `*debugger-hook*` answer instead, so `(break "look here")` comes back
  as a failure with its message. Standard input is an empty stream, so
  `(read-line)` ends with an end-of-file error instead of waiting for a
  terminal. (L7 replaced the first with a break served over the
  connection: below.)
- **`interrupt`**, from a second connection, interrupts every thread
  evaluating a request: `host-stopped`, message `interrupted`, and the
  calls where it was. The server stays up.
- **`complete`** offers the symbols the package can see that name
  something (a function, macro, variable, class or special operator),
  lower case; `pkg:` completes a package's external symbols and `pkg::`
  all of its own; package names complete as `pkg:`. A name with lower case
  letters of its own comes back `|Like This|`. Keywords are not offered.
- **`describe`** takes `foo`, `pkg:foo` or `|Mixed|` without interning:
  kind (`procedure`, `generic function`, `macro`, `special operator`,
  `variable`, `constant`, `class`), the value, the docstring, and the
  signature from `sb-introspect`, lower case and without package prefixes:
  `(mapcar function list &rest more-lists)`.
- **`parse`** reads in a scratch package with the same use-list, with
  `#.` reading its form and evaluating nothing; a name in a package that
  does not exist yet is complete text, not invalid.
- `ping` and `stream` answer `sbcl 2.6.4`.

Tests (`remote.rs`, `sbcl_tests`, skipped without `sbcl`):
`sbcl_answers_the_protocol` (every case above, through `remote.rs`'s own
`start` and `ask`) and `an_interrupt_stops_sbcl_and_it_stays_up`.
`compile-file` of the server is free of warnings.

## L2 as built (2026-11-17)

`edit/src/language/lisp.rs`, the language `lisp` ("Lisp" on the modeline).

- **Its own tokens.** scm-text reads Scheme, and probing it on Common Lisp
  found three places where that moves brackets: `|a (b|` split at the
  space (and opened a list), `[ ] { }` taken as brackets when CL reads them
  as letters, and `#'f` read as a stray `#` and a quote. So `lisp::tokens`
  splits the text as CL's reader does — `|…|` and `\x` escapes in symbols,
  nesting `#|…|#`, `#\Space`, and `#'`, `#.`, `#+`, `#-`, `#p`, `#c`,
  `#2A`, `#S`, `#1=` and a vector's `#` as PREFIXES of the datum after
  them — into scm-text's own `Token`s. Everything downstream takes them
  as it takes Scheme's.
- **Shared with Scheme, not copied.** `scheme.rs`'s placement, clean line
  starts, scan and incremental re-scan became `Tokens::of` (with a
  `Dialect`), `scan_tokens` and `rescan_with`; Scheme and Lisp both call
  them, and only an atom's colour asks the dialect. The re-scan is checked
  against a full scan over random edits for Lisp as it is for Scheme.
- **Colours**: `:key`, `#:sym` and `&key` as keywords; `t`, `nil`, numbers
  (`1/2`, `2.5d0`, `#x1F`, not `1+`) and characters as literals; a feature
  expression (`#+sbcl`) as a keyword; the name after `#'` as a call; a
  form's head as a call, except a quoted list's or a vector's or an
  array's.
- **Indentation is Emacs's Common Lisp's**: a body form (`defun`, `let`,
  `when`, `handler-case`, anything `def…`, `with-…` or `do-…`) indents its
  body two in; a call's arguments line up under the first when the first
  is on the head's line, and under the head when not; `if` lines up its
  arguments, as CL style has it; a local function in `flet`, `labels` or
  `macrolet` indents its body two in from its `(f`; data (`'(…)`, `#(…)`)
  lines up under its first element.
- **Bracket marks** need no SBCL: Guile's check, now `guile::bracket_marks`
  and shared. A stray `)` is an error where it stands; a form left open is
  marked quietly at its outermost `(`.
- **Structural editing** (the `C-M-` keys, paredit's, pairing, vi's `%`)
  is on for Lisp, over Lisp's tokens (`Sexps::with_tokens`): `|a (b|`,
  `#'g` and `#(1 2)` each move as one expression. `[` and `{` are not
  paired in Lisp, being letters there. Rename stays Scheme's — its scope
  analysis is Scheme's binding forms.
- The agent's replies colour a ```` ```lisp ````, ```` ```common-lisp ````
  or ```` ```cl ```` block as a Lisp buffer is coloured.

Not yet: nothing opens a `.lisp` file as Lisp, and nothing sends — that is
L3's.

## L3 as built (2026-11-17)

`edit/scm/27-lisp.scm`, four prims over the language (`scm_binding/lisp.rs`),
and three entry points in the server.

- **A `.lisp`, `.lsp`, `.cl` or `.asd` file opens as Lisp**; `M-x lisp-mode`
  sets any buffer so. Its sends go to an SBCL the editor starts on the
  first one (`M-x sbcl-start`, `sbcl-stop`, `sbcl-restart`;
  `(remote-start "sbcl")` too), running `edit/sbcl/serve.lisp` — compiled
  in, like Guile's server, for a binary whose tree is gone. With no SBCL a
  send FAILS, saying so; it never falls through to scm's image.
- **D1: `~/.sbclrc` is loaded**, so Quicklisp is there: the server listens
  in 0.22 s with this machine's (0.1 s without). `(set! *sbcl-init* #f)`
  in `init.scm` starts it bare; the tests do.
- **What a send reads** is Lisp's (`define-language-forms!`): C-M-x the
  top-level form at the point, else the nearest before it; C-x C-e the
  expression before the point — both off Lisp's tokens, so `|a (b|` is one
  symbol and `#+sbcl (f)` one form. C-c C-r the selection; C-c C-b the
  buffer.
- **D2, packages, as SLIME has them.** A send from a buffer is read and
  evaluated in the package of the last `(in-package …)` above the point
  (`%lisp-package`, off the tokens): the shell wraps it as
  `(edit-serve:in "SHAPES" "…")` (08-sends' new `*language-send-wrap*`),
  and its values print as that package writes them — `(1 G)`, not
  `(1 SHAPES::G)`. A whole buffer or file starts in CL-USER and its own
  `in-package` forms take effect as they run. A package that does not exist
  yet falls back to CL-USER and the output says so. A `defun` answers
  `=> SQ` by itself.
- **SBCL's reports come on one line** (the server folds them): `error: The
  value 5 is not of type LIST when binding LIST`, where the echo line had
  shown only "The value".
- **Completion and describe ask in the buffer's package** (`complete-in`,
  `describe-in`, through an ordinary eval) — C-c C-d d on a name or on an
  argument of its call shows the docstring and echoes `(sq x)`. TAB in the
  buffer and at the REPL offers SBCL's names once it runs. Before then a
  Lisp buffer offers its own words — hyphenated names whole (`buffer-words`
  takes a Lisp's word characters now) — and no signatures: scm's names
  mean nothing in Common Lisp.
- **The REPL panel** evaluates in the REPL's own package, `CL-USER> ` to
  start; `(in-package :shapes)` typed there makes it `SHAPES> ` (the
  backend's new `:prompt`). A line whose brackets are still open waits for
  the rest (`%lisp-complete?`, Lisp's tokens: scm's reader does not read
  `#'f`).
- `M-x remote-interrupt` stops a runaway send, from a second connection.

Tests (`remote.rs`, `sbcl_tests`): `a_lisp_file_is_lisps_and_never_runs_as_scm`
(always) and `a_lisp_buffer_sends_to_sbcl` (with `sbcl`): every send key in a
two-package file, an error, describe both ways, TAB, the REPL's prompt
following its package, a line continued. `language::lisp`'s
`what_a_send_reads` and `whole_text` hold the cutting.

## L6 as built (2026-11-17)

- **Each warning knows its form.** The server's `eval-forms` binds
  `*form-start*` — where the form being evaluated begins in the text it was
  given, past blank lines and comments — and the warning handler keeps it:
  an eval answer's `:warnings` has `:warning-at` beside it, an offset each.
  Inside `edit-serve:in` that is an offset into the buffer's own text as
  sent, so a whole-buffer send says which `defun` each warning is of.
- **Marked at the form** (`%lisp-warned`, `scm_binding/lisp.rs`, a watcher
  beside the reader's): a warned form is kept by its KEY (`defun bad` — its
  head and the name it defines, `language::lisp::form_key`; a form that
  defines nothing by its text), not by its place, and its mark is placed in
  the file's newest text at that form's first line, in the warning ink,
  every warning of it on one mark (`warning: The function CAR is called
  with two arguments … · style-warning: The variable Y is defined but never
  used.`). So the mark follows its form as lines come and go above it, and
  stays while the form is mended until it is sent again — then every form
  the send held loses its old marks, and only what the compiler says now is
  marked. M-g n goes to them as to any mark.
- **Under the send**: the warnings were already in the transcript as
  `; warning: …` lines (L1); unchanged.
- **Which send it was**: the send wrap (L3's) queues (file . text) for each
  buffer send, and the backend's `:eval-async` takes its entry when it
  sends — dropping any older one that never got there.
- **"redefining F in DEFUN" is muffled**, in the transcript and as a mark:
  sending a `defun` again is how a file is worked on here.

Test (`remote.rs`, `sbcl_tests`): `sbcl_warnings_mark_the_form_until_it_is_sent_clean`
— C-c C-b of a file with an undefined function in one `defun` and a
wrong count and an unused variable in another: the warning under the send,
both forms marked in SBCL's words (the second's two on one mark); a line
added above moves both marks; mending the first leaves its mark until C-M-x
sends it, when it goes and the other stays.

## L5 as built (2026-11-17)

`M-.` (and `C-M-.`'s jump, and `M-,` back — 10-xref's, unchanged) in a
Lisp buffer asks two places, through 10-xref's new `*language-definitions*`
(language → where its names are defined), which `27-lisp` fills.

- **The project's own files** (`%lisp-definitions`, `scm_binding/lisp.rs`):
  every `.lisp`, `.lsp`, `.cl` and `.asd` under the nearest directory above
  the file holding a `.asd` or `.git` (else the file's own; hidden
  directories and `target`/`build` skipped, at most 3000 files), the buffer
  on screen as it stands. A definition is a top-level form whose head
  begins `def` — `defun`, `defmacro`, `defvar`, `defclass`, `defmethod`,
  `define-condition`, a `defwidget` of the program's own — naming the name:
  `(defstruct (point …))` names `point`, `(defun (setf x) …)` `x`. Names
  match without their package prefix and case (`geo::Area` is `area`); a
  `|Mixed|` name only itself (`language::lisp::definitions`). This finds
  what was never loaded, and what was SENT — SBCL keeps no file for a form
  evaluated from a string, so an editor send has no location in SBCL.
- **SBCL, when it is running and idle** (`edit-serve:definitions-in`,
  `sb-introspect`): what was LOADED from a file — a Quicklisp library,
  SBCL's own source (`mapcar` opens `src/code/list.lisp` at the
  `macrolet` that defines it). SBCL's character offset is where its reader
  BEGAN the top-level form, so before the blank lines and comments above
  it; the server steps past those to the form. With no offset, the
  top-level form number is counted off with `*read-suppress*`, which
  interns nothing.
- The project's sites come first; one SBCL names on the same line is not
  said twice. Several ask which, by number, as Scheme's do. None started to
  ask; none says "no definition of NAME found".

Tests: `language::lisp`'s `where_a_name_is_defined` (the forms and names),
and `m_dot_finds_a_lisp_definition_loaded_or_not` (with `sbcl`): from a
project's `main.lisp`, `M-.` on a call opens `src/geo.lisp` at its `defun`
with no SBCL running and none started; `M-,` returns; a library outside the
project that SBCL compiled and loaded is found through SBCL; a name defined
nowhere says so.

## L4 as built (2026-11-17)

`edit-serve:read-check` in the server (about 60 lines), `sbcl-read-poll` in
`27-lisp.scm`, and `readcheck.rs` unchanged — Guile's watcher, now
watching `lisp` too.

- **SBCL's reader reads each Lisp file** whenever its text changes and SBCL
  is idle: the kernel keeps the newest text, the shell puts it to the
  running SBCL as `(edit-serve:read-check "…")`, and where the reader
  stopped comes back a mark in SBCL's words — `unrecognized character
  name: "notachar"`, `Package FOO does not exist.`, `Symbol "X" not found
  in the COMMON-LISP package.` None is started to ask; one question at a
  time; none while a restart waits for its value's form (L7), which would
  take the question for its answer.
- **Packages as loading would see them.** Each form is read in a throwaway
  package with the use-list of the package the last `(in-package …)` above
  it names (CL-USER's before any), so `car` is CL's and the file's own
  names intern in the throwaway. A package that does not exist yet leaves
  the reading where it was.
- **Nothing is evaluated and nothing is left behind.** `#.` reads its form
  and runs nothing (the parse's readtable). `pkg::new-name` would intern in
  the real package — SBCL's reader interns a double-colon name it has not
  seen — so every unlocked package is locked for the read (and unlocked
  after): the reader signals instead, and that form is read again with
  `*read-suppress*` for its syntax alone. A single-colon name that is not
  there is marked, never continued past, so it interns nothing either.
- **A bug from L2, found here**: a file whose name was not Scheme's
  (`.scm`, `.ss`, `.sld`, `.sls`) never showed its language's own marks —
  `Doc::reads` held them back from a `.txt` read as Scheme, and so from a
  `.lisp` read as Lisp. The bracket marks L2 tested in the language never
  reached a `.lisp` file's pane. A buffer set to a language other than the
  default now reads as it.

Tests (`remote.rs`, `sbcl_tests`): `sbcl_reads_a_lisp_buffer_and_marks_what_it_cannot`
— before SBCL a stray `)` marked by the editor and nothing started to ask;
then `#\notachar` marked on its line in SBCL's words, mended and cleared,
`#.(error …)` neither run nor marked, `shapes::brand-new` and the file's
own `f` not interned in SHAPES, `(foo:bar)` marked, and a string never
closed marked quietly.

## L7 as built (2026-11-17)

*Gone in swank-plan W9: Swank serves the break, and the debugger is
swank-plan's W4.*

The server (`serve.lisp`, about 130 lines more), `27-lisp.scm`'s prompt and
restart list, and three keys the Rust client passes through.

- **An error is a break**, in the server, without SBCL's debugger: the
  handler answers the request — the message, the calls, each call's locals
  (`:locals`, beside `:backtrace`), the restarts (`:restarts`, innermost
  first), the level (`:level`) — and then serves the connection's next
  requests from inside the handler, a level deeper. Whatever finally
  finishes answers the request read LAST (`*owed*`), so a USE-VALUE's line
  is answered with the value of the send it broke. `cerror`, `break`,
  `invoke-debugger` and `signal`ed errors all come the same way. Stack
  exhaustion still unwinds: there is no room to serve a break from.
- **At a break** a line that is a number takes that restart; one that
  wants a value (`USE-VALUE`, `STORE-VALUE` — SBCL marks them with an
  interactive function) answers `:asking` and reads the next line as the
  value's form, or takes it on the same line, `1 (* 6 7)`. `:abort` (`:a`,
  `:q`) invokes the innermost `ABORT`, `:top` the outermost. Each send,
  and each line inside a break, has an `ABORT` of its own ("Give this send
  up.", "Return to break level 1."), so SBCL's list reads as its own REPL's
  does. Anything else evaluates inside the error, in its dynamic
  environment — and a send from a buffer while in a break does too, as the
  plan said, since it is the same connection.
- **Single keys at a break** (2026-12-12; Kevin: "in sbcl repl, add quick
  single stroke commands for the debugger (abort, retry etc.)"). At the
  REPL's EMPTY prompt in a break, with no restart waiting for its value, a
  key is a command with no RET, as in SLIME's debugger: a digit takes that
  restart, `a` is `:abort`, `q` is `:top`, `c` and `r` take `CONTINUE` and
  `RETRY` when the break lists them, `e` shows the calls (`C-h e`). The
  line it stands for is submitted, so the transcript shows `CL-USER[1]> 0`.
  Any other key types as before; a line that must start with one (a local
  named `a`, or `1 42` on the line) starts with a space. `sbcl-break-key`
  (27-lisp) says what a key does; the standalone's text handler
  `:sbcl-break-keys` takes it.
- **Every eval answer says the package** the connection reads in
  (`:package`, its shortest name), and the shell's prompt is
  `PACKAGE> `, `PACKAGE[N]> ` N breaks down, or `USE-VALUE value> ` while a
  restart waits. L3's separate "which package now?" request after an
  `in-package` is gone.
- **The restarts are listed** under the error in the transcript, numbered,
  with a line saying what a number, `:abort` and anything else do; the
  echo line says the send is in a break. `C-h e` shows each call with its
  locals — whatever SBCL kept, which `(debug 2)` makes more of (`x = 4`).
  The error pane's "the send has already stopped" became "a snapshot,
  taken when it raised": an SBCL send is still live, at the REPL.
- **An interrupt is a break too** (`M-x remote-interrupt`; the ask
  timeout's interrupt): `CONTINUE` ("Go on with the evaluation.") resumes
  the runaway where it was, and anything evaluated first sees its work so
  far. A thread waiting for its next request inside a break is not
  interrupted.
- **Backtraces inside a break.** SBCL's backtrace starts by default at the
  newest frame a trap interrupted — inside a `(car 5)` break, that one,
  whatever signalled since — so every later error showed `(CAR 5)`. Each
  request binds `*stack-top-hint*` to nil and the walk starts at the hint
  resolved, which is the signalling call's frame.
- **The client** (`remote.rs`) keeps each answer's text beside the parsed
  `Response` and reads the keys scm's protocol does not have from it
  (`extra_keys`: `level`, `restarts`, `locals`, `asking`, `package`), so scm's
  `Response` and its tests are untouched. `remote-result` (14-remote) passes
  them on; Guile and scm send none.
- `edit-serve:*break-on-error*`, nil, gives L1's behaviour back: an error
  answers and unwinds.

Not done: a sync question the editor asks itself (completion's
`complete-in` through `%remote-eval`, 5 s) that times out would leave the
connection in a break nobody listed — the next send's answer says the
level, so the prompt catches up, but no restarts are shown for it. Stepping
and the inspector stay out (D6).

Tests (`remote.rs`, `sbcl_tests`): `a_lisp_error_is_a_break` — the six
cases through the editor: a call's locals in the error pane, evaluating
inside a break and `:abort`, USE-VALUE asking for its value and finishing
the original send (`=> 43`), CONTINUE after `cerror`, out of `(break)`, two
breaks deep and out of both, and an interrupted `(loop (incf *n*))` looked
at (`*n*` > 0), resumed, interrupted again and given up with `:top`.
`a_lisp_buffer_sends_to_sbcl` now finds itself two breaks down after its
two errors, and leaves with `:top`.

## The main thread (2026-11-20)

macOS lets only the process's main thread open a window or run an event
loop — Cocoa, and SDL and GLFW over it — and a send runs on its
connection's thread, so a program that opens a window worked from a
terminal SBCL and not from the editor. SLIME's `:spawn` has the same
problem (it is what the server already did); its users hand the work over
with `trivial-main-thread`. The server now does that itself:

- **The main thread evaluates no request.** `main` accepts on a thread of
  its own ("edit-serve accept") and keeps the main thread for jobs.
- **`(edit-serve:with-main-thread () body…)`**, or
  `(edit-serve:on-main-thread fn)`, runs the body there in the send's
  package and waits: its values are the send's, what it prints is the
  send's output, and an error it raises is raised in the send — a break
  like any other. Giving that break up, or an interrupted runaway, gives
  the job up too (the waiter interrupts the main thread on its way out), so
  the main thread is free for the next one. On the main thread already, it
  just calls.
- **`(:wait nil)`** returns at once and leaves the body running — for an
  event loop that never returns. Its output goes to the process's own
  streams, which nothing reads, and its last error is in
  `edit-serve:*main-thread-error*`. Jobs run one at a time, so while such a
  loop runs, a waited job queues behind it; the loop has to return (or
  poll for work of its own) before another runs.

Test (`remote.rs`, `sbcl_tests`): `a_send_reaches_the_main_thread` — a
plain send is not on it and a `with-main-thread` one is; values, output
and package come back; an error is a break; `:wait nil` returns before
the job finishes; an interrupted `(loop)` there, given up with `:abort`,
leaves the main thread free.

## Risks

- **A break holds the connection.** While an error stands open the
  connection is inside it, and so is whatever the buffer sends next — which
  is what a debugger is, and is a surprise if the prompt does not say so
  plainly. The prompt, the modeline and the echo all have to.
- **A break left open forever.** Nothing times it out; `:abort`, `:top`, a
  restart or `sbcl-stop` end it. The agent's `eval` tool must never be left
  in one: its call gives the send up if it breaks, and says what the
  restarts were.
- **An interrupt is not safe at every point.** `interrupt-thread` runs a
  function wherever the thread happens to be, and unwinding from there can
  leave a lock held or a structure half-updated. SLIME lives with the same.
  The server interrupts only the thread that is evaluating a request.
- **The user's `.sbclrc` runs.** With it (D1) the REPL has Quicklisp and
  whatever else the user loads, and anything it prints or breaks is the
  server's start-up. The server is given no terminal, so an init file that
  asks a question gets end-of-file.
- **Output from other threads is lost.** `*standard-output*` is rebound for
  the thread evaluating the request; a thread the user's code starts
  prints to the process's own, which nothing reads.
- **The read check sees the image as it is.** A file's `(foo:bar)` is
  marked until package `FOO` exists — which is right before the file is
  loaded and noise if the user reads it that way. It clears on the first
  check after the `defpackage` is sent.
- **The reader is programmable.** A file that installs reader macros reads
  correctly only after that part of it has been sent. Same remark.
- **Symbol case.** Names are shown lower case and looked up case-insensitively
  for an ordinary symbol; a `|Mixed Case|` one must survive the round trip.
- **`defined-name` and friends are Scheme's.** The shell has places that
  assume `(define …)`; Common Lisp mostly does not need them (a `defun`
  answers its own name), but each such place has to be checked, not
  assumed.

## Decisions for Kevin

- **D1 — does the server load `~/.sbclrc`?** With it, `(ql:quickload …)`
  works at the REPL as it does in a terminal, for 0.3 s at start here.
  Without it the server is the same on every machine and starts in 0.02 s.
  *Recommend loading it* — an SBCL without the user's Quicklisp is not the
  SBCL they use — with `*sbcl-args*` there to say otherwise.
- **D2 — packages in the first cut?** Sending every form to `CL-USER` is
  simpler and wrong for any file that begins `(in-package …)`.
  *Recommend doing it in L3*, since the server needs the package-taking
  entry points anyway for completion and the read check.
- **D3 — what is the language called?** `lisp` (the mode `lisp-mode`, the
  modeline "Lisp"), with the commands named for the program (`sbcl-start`).
  *Recommended.* The alternative, `commonlisp`, is more exact and longer.
- **D4 — which files are Common Lisp?** `.lisp`, `.lsp`, `.cl`, `.asd`.
  *Recommended.* A `.scm` is never Common Lisp; `M-x lisp-mode` is there
  for anything else.
- **D5 — how far past Guile?** L5 (`M-.`) and L6 (compiler warnings) are
  each a few hours and each is something a Lisp programmer will reach for
  on the first day. *Recommend both*, after L1–L4 are in use.
- **D6 — the debugger: IN (Kevin, 2026-11-17).** The first draft
  recommended leaving it out, as a design of its own. The probe says it is
  half a day, not a design problem: SBCL hands the program everything its
  debugger shows, and a break is the connection's next requests served
  from inside the error. What is still a choice is the ORDER: L7 can come
  straight after L3, before the read marks and `M-.`, if the debugger is
  what you want to use first. *Recommend L1–L3, then L7, then L4–L6.*
  Two things stay out: stepping (SBCL's stepper is its own protocol), and
  SLIME's inspector.

## The harness: SBCL as a person uses it (2026-12-12)

`edit/tests/sbcl_harness.rs` runs the real `edit` binary in film mode
(`EDIT_FILM_PORT`): window hidden, keys injected one at a time through the
code the window's own key events take, a real SBCL behind it, and the
editor's config the harness's own (`EDIT_INIT`, which keeps HOME and so the
`claude` login). It asserts what a person looks at -- the buffer, the REPL's
transcript and prompt, the echo line, the completion menu, the dimmed
suggestion -- and saves a frame at each step to
`target/tmp/edit-sbcl-harness/<test>/`.

- **A file**: C-c C-b loads the verbs (SBCL starting unasked), C-x C-f
  opens a scene, and with vi's keys: TAB's menu of the package's names, the
  argument hint, C-M-x and C-x C-e, a suggestion taken with TAB (and one
  answered with no blank before its keyword, shown with one) and one dropped
  with C-g, M-. to a definition, an error sent from the file served as a
  break at the REPL and left with `a`.
- **The REPL**: the start question answered `y`, values and output, a form
  over two lines, the history, C-g, in-package, TAB and the hint in the
  REPL's package, a suggestion shown, typed through, taken, dropped, a
  break, USE-VALUE's value at its own prompt, and M-x remote-interrupt of a
  runaway.
- **The real `claude`**, ignored by default (slow, billed, not repeatable
  word for word): `cargo test --release -p edit --test sbcl_harness --
  --ignored`.

Suggestions otherwise come from a stand-in `claude` the harness writes,
which records each prompt and answers what the test chose, so the whole
path runs and what the model was told is checked exactly. Every test skips,
saying so, without `sbcl` on the PATH.

What it found on its first runs: up at the REPL brought back the FIRST line
entered, not the last (the REPL kept its history newest first, the line
editor reads it oldest first); and the real model's `:at …` after
`(add-ball` was taken as `(add-ball:at …`, a symbol of a package ADD-BALL
(27-lisp's lisp-keyword-spacing now puts the blank in unless SBCL says the
word names a package); and the argument hint went missing at random, half
the runs, as a form was typed -- every edit puts the buffer to SBCL's
reader (L4), and a question asked while that was out was refused as "SBCL
is busy", so the hint (which asks once a form) never came. lisp-ask now
waits behind the reader's check, which is milliseconds, and still refuses
behind a send that may run for ever.

**Each run is different** (Kevin, 2026-12-12: "modify it to use different
combinations so the test is different each time"). A seed draws how the
person works: vi or Emacs keys; the scene's package by its mode line or by
a directory rule in the config; how much of a name is typed before TAB and
whether return or tab takes the row; the numbers, which keywords are given
and in what order; a suggestion with its blank or without, over lines or
on one, typed partly through or not; which error is sent from the file and
how its break is left (`a`, `:abort`, `:top`); and the REPL's steps
themselves, shuffled, some before `in-package` and some after, a step
sometimes twice. The seed is printed; `EDIT_HARNESS_SEED=N` repeats a run,
and a failure says the command that does. 25 runs in a row (50 sessions)
passed after the two faults the drawn runs found:

- **M-. from a scene could not reach the verbs** when the project has no
  `.asd` or `.git`: only the buffer on screen and the files under its
  project root were searched, and a scene in `scenes/` had `scenes/` for
  its root. Every run failed this way, because the fixed test had opened
  the verbs file first. Every open Lisp buffer visiting a file is now
  searched as it stands (`%buffer-text`, new).
- **Up after walking the history and C-g showed the wrong line**: C-g
  cleared the line but kept its place in the history, so Up after walking
  back three lines showed the fourth. A cleared line now starts again from
  the last line entered (04-minibuffer, edit-quit), and standalone.rs's REPL
  test pins it.

**A verb asked for where its package is not used** (Kevin, 2026-12-12: "the
add-sphere syntax came from the suggestor in edit but it doesn't compile").
At a REPL still in CL-USER, `(add-sphere` names nothing, so SBCL told the
suggester nothing and the model wrote ray's call,
`(add-sphere :center (make-point 0 0 0) :radius 1.0)`: there is no
`make-point` and cl-ray's keyword is `:at`. serve.lisp's `seen-from-here`
now finds, for a name the package cannot see, the function ONE loaded
package exports (not CL's, not SBCL's own). The argument hint and the
suggester are given its real signature, written `cl-ray:add-sphere`, and the
line "add-sphere is CL-RAY's and not seen from COMMON-LISP-USER:
(in-package :cl-ray-user) first, or write cl-ray:add-sphere." remote.rs's
package test covers it.
