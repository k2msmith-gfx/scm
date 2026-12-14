# Swank in `edit` — plan, 2026-12-13

**DONE (2026-12-13).** Every stage is built: W0 (the measurements), W1
(the client), W2 (where Swank comes from), W3 (SBCL over Swank: parity, D2,
the sends), W4 (the debugger), W5 (finding things), W6 (the inspector), W7
(the small ones), W8 (attaching) and W9 (serve.lisp's own wire taken out).
SBCL runs over Swank only. Kevin took D1–D3 as recommended (2026-12-13) and
kept `C-c C-b` as eval-buffer (below). Not tried yet: attaching to a real
cl-ray (W8's exit names one), and k2's own use.

Kevin, 2026-12-13: *"we have been adding interactive sbcl functionality to
edit. it's difficult to beat what slime/sly does already. What is the best
method today of getting that functionality into edit at least for sbcl —
maybe we don't do it for scheme"* — and then: *"lets write a detailed plan
for an interface to swank in edit."*

So: `edit` stops growing a server of its own for Common Lisp
(`edit/sbcl/serve.lisp`, [sbcl-plan.md](sbcl-plan.md)) and becomes a
**client of Swank**, the Lisp half of SLIME, loaded into the SBCL it
starts or already running in an image it attaches to. What a Lisp buffer
does today keeps working, on the same keys; what SLIME has and `edit` does
not — the inspector, who-calls, evaluating in a frame, restarting a frame,
macroexpansion, `M-.` on a form that was sent, attaching to a live image —
becomes a call and a view each, with no server work.

**Scheme is not part of this.** scm's own protocol ([repl.md](repl.md))
serves scm, Guile and lux, and continuations that only escape leave a
SLIME-style debugger little to show. Nothing here changes it.

## Why Swank and not more of `serve.lisp`

`serve.lisp` is 994 lines and has, each built by hand: eval with values
and output, completion, describe and the argument hint, `M-.`, the
compiler's warnings, and a break loop with restarts and locals. Swank's
SBCL side is about 8,000 lines doing the same and the rest, used daily by
most people who write Common Lisp, and editors other than Emacs drive it
unmodified (Vlime and Slimv for Vim, Conjure for Neovim, SLIMA for Atom).

Not taken, and why:

| alternative | why not |
|---|---|
| Slynk (SLY's server) | stickers and several REPLs are good, but its clients are Emacs; Swank is the one other editors have proven |
| micros (Lem's fork of Swank) | made for an editor that is not Emacs, but one project's fork and not what an image already running has loaded |
| LSP (alive-lsp, cl-lsp) | the protocol has no restart, no inspector and no live image; every interesting part would be an extension |
| `serve.lisp` calling `swank/backend` as a library | keeps scm's protocol, and still rewrites the debugger, the inspector and their plumbing |

## W0 as measured (2026-12-13)

SLIME **v2.32** as Quicklisp has it here
(`~/.quicklisp/dists/quicklisp/software/slime-v2.32`), SBCL 2.6.9, driven
by a 200-line Python client with no Emacs anywhere. Each line is something
a stage below leans on.

### Starting, and the wire

| question | answer |
|---|---|
| how it loads | `sbcl --load swank-loader.lisp --eval '(swank-loader:init)' --eval '(swank:start-server "PORTFILE" :dont-close t)'`. No Quicklisp needed. |
| start-up | listening **0.34 s** after launch with `~/.sbclrc` and compiled files in place; a first compile of the whole of it took 1.3 s. Compiled files go under `~/.slime/fasl/` unless `swank-loader:*fasl-directory*` says otherwise. |
| the frame | six hexadecimal digits of length, then one datum, both ways. |
| a request | `(:emacs-rex FORM PACKAGE THREAD ID)` → `(:return (:ok VALUE) ID)`, or `(:return (:abort "…") ID)`. FORM is **any form**: `eval-for-emacs` evaluates it, so a function of our own loaded beside Swank is called the same way. |
| the thread field | `t` is a fresh worker for each request; `:repl-thread` is the REPL's, and **exists only after** `(swank-repl:create-repl nil)` — before it, `(:invalid-rpc ID "Thread not found: :REPL-THREAD")`. A number is that thread. |
| **output is acknowledged** | `(:write-string "hi\n" nil THREAD)` — and the thread that printed then WAITS for `(:write-done THREAD)`. The first probe hung at its first `format` until it sent one. Values at the REPL come as `(:write-string "1\n" :repl-result)`, with no thread and no wait. |
| **the calls are not a stable protocol** | `swank:interactive-eval` takes `(string lines width)` and `swank:eval-string-in-frame` takes `(string frame package lines width)` in v2.32; both failed with the argument lists I remembered. A client is written against ONE version's source. |
| the main thread | untouched: a request ran on a thread named `worker`, and `(swank:list-threads)` showed `main thread` beside `control-thread`, `reader-thread` and the listener. |
| the user's init file | `~/.sbclrc` here sets `*debugger-hook*` to print and abort. Swank replaces it: after start, `*debugger-hook*` is `swank:swank-debugger-hook` and errors reach the client. Quicklisp is loaded as before. |
| a second client | a second connection to the same server saw a function the first had defined. Emacs and `edit` can be attached to one image together. |

### What a Lisp buffer has today

| today | Swank's | measured |
|---|---|---|
| a send with values and output | `(swank:interactive-eval "…" LINES WIDTH)` | `(:write-string "printed" nil T)` then `(:return (:ok "=> 1, 2") ID)` |
| the REPL's line | `(swank-repl:listener-eval "…")` on `:repl-thread` | output, then each value as `:repl-result`, then `(:return (:ok nil) ID)` |
| `in-package` at the REPL | the same call | `(:new-package "SB-INTROSPECT" "SB-INTROSPECT")` arrives as an event: the prompt's name |
| a buffer's package | the request's PACKAGE field | completion, the hint and a send all read it |
| completion | `swank:simple-completions`, `swank:completions` (compound), `swank:fuzzy-completions` | `m-v-b` → `multiple-value-bind`; `mvbind` fuzzily the same, with the matched spans; each with flags saying function, macro, bound |
| the argument hint | `(swank:autodoc '("make-array" "3" ":element-type" "" swank::%cursor-marker%) :print-right-margin N)` | `(make-array dimensions &rest args &key ===> (element-type t) <=== initial-element …)` — **the argument the cursor is on is marked**, inside a nested `with-open-file` binding too |
| a keyword to complete | `swank:completions-for-keyword` | `:ele` in `make-array` → `:element-type` |
| describe | `swank:documentation-symbol`, `swank:describe-symbol` | the docstring; SBCL's whole `describe` |
| `M-.` on a loaded name | `swank:find-definitions-for-emacs` | `(:location (:file "…/list.lisp") (:position 58578) (:snippet "…"))`, every definition of the name |
| the compiler's warnings | `(swank:compile-string-for-emacs STRING BUFFER '((:position P) (:line L C)) FILENAME POLICY)` | each note with `:severity` and `(:location (:buffer "probe.lisp") (:offset 101 41) nil)` — **the offset of the offending subform**, not of the `defun` |
| a whole file | `swank:compile-file-for-emacs FILE LOAD-P` | notes with `(:file …) (:position …)`; it compiles and does **not** load — the fourth value says loading was asked for and the client then calls `swank:load-file` |
| interrupt | `(:emacs-interrupt :repl-thread)` on the same connection | a `(loop)` became a break, "Interrupt from Emacs", with `CONTINUE`. No second connection. |
| `(read-line)` | `(:read-string THREAD TAG)` → `(:emacs-return-string THREAD TAG "line\n")` | read and returned |

### The debugger

An error does not answer its request. It sends

    (:debug THREAD LEVEL (MESSAGE TYPE-LINE EXTRAS) RESTARTS FRAMES PENDING-IDS)
    (:debug-activate THREAD LEVEL nil)

and the request stays open until something unwinds it — the shape L7 has,
with the thread named.

| case | what happened |
|---|---|
| the calls | `(swank:backtrace 0 6)` on the debug thread: `((0 "(FR 21)" (:restartable t)) (1 "(SB-INT:SIMPLE-EVAL-IN-LEXENV …)") …)`, Swank's own frames included |
| a call's locals | `(swank:frame-locals-and-catch-tags 0)` → `((:name "X" :id 0 :value "21") (:name "Y" :id 0 :value "42"))`, for code compiled with `(debug 3)` |
| where a call is | `(swank:frame-source-location 0)` → `(:location (:buffer "p.lisp") (:offset 1 64) (:snippet "(car y)))"))` — **the subform, in the buffer it was sent from** |
| evaluate in a call | `(swank:eval-string-in-frame "(list x y (+ x y))" 0 "COMMON-LISP-USER" 10 80)` → `"=> (21 42 63)"` |
| a line at the REPL while in a break | evaluated INSIDE the break: an error there was level 3 with `ABORT "Return to sldb level 2."` in its restarts. The REPL-in-a-break model of L7 carries over. |
| a restart by number | `(swank:invoke-nth-restart-for-emacs LEVEL N)`. A LEVEL that is not the current one is **ignored and answers nil** — a stale key press cannot take a restart of a newer break. |
| a restart that asks | `USE-VALUE`: `(:write-string "Enter a form to be evaluated: " nil T)` then `(:read-string T 1)`; answered `21`, the original send finished with `42` |
| abort, and to the top | `(swank:sldb-abort)`, `(swank:throw-to-toplevel)`: `(:debug-return THREAD LEVEL nil)`, then every request the break held answers `(:return (:abort "#<UNBOUND-VARIABLE …>") ID)`, innermost first |
| restart a call | `(swank:restart-frame 0)` ran `(fr 21)` again (and broke again); refused, in words, for a frame SBCL cannot restart |
| return from a call | `(swank:sldb-return-from-frame 0 "(quote returned)")` → the send finished with `RETURNED` |
| a local, inspected | `(swank:inspect-frame-var FRAME VAR)` → an inspector page |

### What `edit` does not have

| | Swank's | measured |
|---|---|---|
| **`M-.` on a form that was sent** | compiled with `compile-string-for-emacs`, it has a place | `(:location (:buffer "probe.lisp") (:offset 101 2) (:snippet "(defun zz-leaf …"))`. sbcl-plan L5 says "SBCL keeps no file for a form evaluated from a string"; Swank keeps the buffer. |
| who calls | `(swank:xref ':calls '"zz-leaf")` | `(("ZZ-CALLER" (:location (:buffer "probe.lisp") (:offset 300 21) (:snippet "(zz-leaf (* 2 y))"))))` — the call site itself. `:callers`, `:references`, `:binds`, `:sets`, `:macroexpands`, `:specializes` (methods on `stream`: found) are the others. `:macroexpands` of `with-open-file` and `:callers` of the leaf found nothing; why was not looked into. |
| the inspector | `swank:init-inspector`, `inspect-nth-part`, `inspector-pop`, `quit-inspector` | a page is `(:title "…" :id 0 :content ((text… (:value "\"two\"" 2) …) LENGTH START END))`: strings, and `(:value PRINTED ID)` parts to open |
| macroexpand | `swank:swank-macroexpand-1` | the expansion, pretty-printed |
| apropos | `swank:apropos-list-for-emacs` | `(:designator "MAPCAR" :function "Apply FUNCTION to …")` |
| trace | `swank:swank-toggle-trace` | `"ZZ-LEAF is now traced."` |
| threads | `swank:list-threads`, `kill-nth-thread`, `debug-nth-thread` | the list above |

### Measured and not good

- **Stepping.** `(step (fr2 1))` broke once, with `STEP-INTO`, `STEP-NEXT`
  and `STEP-OUT` among the restarts; `(swank:sldb-step 0)` from there ran
  to the end without stopping inside `fr2`, compiled `(debug 3)`. Stepping
  stays out, as D6 of sbcl-plan left it.
- **Output from a thread the user starts** did not arrive, with
  `swank-repl::*globally-redirect-io*` at its default and again set to `t`
  after the REPL existed. It may need setting before the server starts.
  Open; sbcl-plan lists the same loss as a risk today.
- **A value at the REPL is text.** With `swank-presentations` loaded the
  values still came as plain `:repl-result` strings here; presentations
  (a printed value that is still the object) are not in this plan.

### Licences, for a copy in this tree

`swank.lisp`, `swank-loader.lisp`, `swank/backend.lisp`, `swank/sbcl.lisp`,
`swank/rpc.lisp`, `swank/gray.lisp`, the two source-location files, and the
contribs named below each say public domain in their headers. GPL is
mentioned only in `swank/ccl.lisp`, `swank/clisp.lisp` and
`contrib/swank-media.lisp`, none of which SBCL loads. `xref.lisp` (CMU's,
with its own terms) and `metering.lisp` are for other implementations.

The SBCL set — loader, packages, backend, the SBCL backend and its helpers,
`swank.lisp`, and the contribs `swank-util`, `-repl`, `-c-p-c`,
`-arglists`, `-fuzzy`, `-fancy-inspector`, `-asdf`, `-sbcl-exts`,
`-indentation`, `-trace-dialog`, `-macrostep`, `-package-fu` — is
**14,712 lines**.

## The shape

    edit/src/scm_binding/swank.rs   the client: frames, a reader of what Swank prints,
                                    the reader thread, requests by id, events
    edit/scm/30-swank.scm           the backend, the break, the views (inspector, xref)
    edit/scm/27-lisp.scm            (as built) the mode, packages, start/stop — now
                                    choosing its server
    edit/sbcl/extras.lisp           what Swank does not do: serve.lisp's remainder
    edit/sbcl/swank/                Swank v2.32's SBCL set (D1)

**A second client, not a change to the first.** `remote.rs` speaks scm's
protocol with scm's own `Request` and `Response` types, so that it cannot
come to disagree with `scm --serve`; Swank's wire shares nothing with it
but a socket. `swank.rs` is beside it and borrows its structure — a reader
thread per connection, an answer matched to its request by id, the host
woken, the shell draining with a poll.

**Above the client nothing knows.** A backend is an alist of procedures
(07-backend): `:eval-async`, `:complete`, `:doc`, `:signature`, `:prompt`,
`:whole?`, `:definition-sites`. `swank-backend` in `30-swank.scm` fills
the same keys, so the sends (08), completion (09), xref (10), the error
pane (12), the REPL panel and the suggester (28) are untouched at first
and gain keys as stages add them (`:inspect`, `:who-calls`, `:frame-eval`).

**What Swank prints is read by a reader of the client's own.** A message
is Common Lisp data printed in Swank's package: lists, strings with only
`\"` and `\\` escaped, integers, floats (`8.51e-4`), keywords, and symbols
(`nil`, `t`, `swank:foo`). `swank.rs` reads that into `Val` — a keyword as
scm's keyword, `nil` as the empty list, `t` as `#t`, any other symbol as a
symbol — and nothing else; `#<…>` appears only inside strings. Requests go
the other way as text the shell builds, strings escaped as CL reads them
(`lisp-string`, already in 27-lisp).

**`extras.lisp` is `serve.lisp` with its wire taken off.** Swank evaluates
any form a request holds, so what `edit` has that SLIME does not stays as
functions in `edit-serve` and is called through `:emacs-rex`:

| stays | because |
|---|---|
| `read-check` (L4) | SBCL's reader over a buffer in a throwaway package, interning nothing: Swank has no such thing |
| `hints-in`, `seen-from-here` (G7, 2026-12-12) | what the suggester is told, and "add-sphere is CL-RAY's and not seen from here" |
| `on-main-thread`, `with-main-thread` | the macOS window case; Swank leaves the main thread free and gives it nothing to do |
| the file's-package rules | in the shell already (`lisp-file-package`), handed over as the request's PACKAGE |

What goes: the request reader, the replies, `eval` and its warnings,
`complete`, `describe`, `definitions-in`, the frames, and the break loop —
about 550 of the 994 lines.

**The threads, as SLIME has them and as `edit` needs them.**

- The REPL's line, and a send from a buffer, go to `:repl-thread`. So
  there is ONE stack of breaks, a send while in a break evaluates in it,
  and the REPL's prompt counts the levels — what L7 does today and what
  the harness asserts. (SLIME sends a buffer's form to a fresh worker, so
  breaks can stand open on several threads at once; that is D3.)
- A question the editor asks itself — completion, the hint, describe,
  `M-.`, the read check — goes to `t`, a worker of its own. **It answers
  while a send runs.** Today such a question is refused as "SBCL is busy"
  behind a send, and waits behind the reader's check (2026-12-12).
- An interrupt is `(:emacs-interrupt :repl-thread)`, on the one connection.

**Output is acknowledged when the shell has taken it**, not when the
reader thread has read it: `(:write-done T)` goes out as the poll hands
the text to the transcript. A `(loop (print 1))` is then held to the pace
the editor shows it at, the queue cannot grow without bound, and the
interrupt gets through — which is what the wait is for on Swank's side.

**Every event has an answer, including the ones meant for Emacs.**

| event | `edit` |
|---|---|
| `:write-string` | the transcript; `:repl-result` as a value |
| `:debug`, `:debug-activate`, `:debug-return` | the break (W3, W4) |
| `:new-package` | the REPL's prompt |
| `:read-string`, `:read-aborted` | the REPL's line, at a prompt of its own |
| `:y-or-n-p`, `:read-from-minibuffer` | the minibuffer |
| `:ping` | `(:emacs-pong THREAD TAG)`, from the reader thread, at once |
| `:ed` | open the file (`(ed "x.lisp")` at the REPL works) |
| `:inspect` | the inspector (W6) |
| `:background-message` | the echo line |
| `:indentation-update` | kept for the indenter (W7): a macro's `&body` position, from the image |
| `:new-features` | kept: what `#+` means in this image |
| `:eval`, `:eval-no-wait`, `:ed-rpc` | a request to run Emacs Lisp. Never run; answered as refused, in the form `swank.lisp` reads (to be taken from its source in W1, not from memory). |
| `:invalid-rpc`, `:reader-error` | the request fails, saying so |
| `:presentation-*`, `:channel-send`, `:write-image` | not sent: their contribs are not loaded |

**Started or attached.** `sbcl-start` runs SBCL with the copy of Swank
this plan pins (D1), `extras.lisp` after it, and the main thread in
`edit-serve`'s job loop. `M-x sbcl-connect HOST:PORT` attaches to a Swank
some other program started — cl-ray rendering, a cl-wgpu window — reads
its version from `swank:connection-info`, loads `extras.lisp` into it
through the connection, and says so when the version is not the one the
client was written against. `~/.slime-secret`, where there is one, is sent
first, as Swank expects.

## The sends (Kevin, 2026-12-13: "can we support all the send functions in slime")

Every SLIME send is one Swank call, so each is a key and a few lines in
`30-swank.scm`, no server work. **`C-c C-b` stays eval-buffer** (Kevin),
where SLIME has interrupt; the whole-buffer send is on `C-c C-k` too, and
interrupt stays `M-x remote-interrupt`. `C-c C-c` in a Lisp buffer becomes
SLIME's compile; in a Scheme buffer it stays eval-defun.

| key | what | Swank's call |
|---|---|---|
| `C-x C-e` | the expression before the point | `interactive-eval` |
| `C-M-x` | the top-level form: compiled when its head begins `def` (D2), else evaluated | `compile-string-for-emacs` / `interactive-eval` |
| `C-c C-c` | the top-level form, compiled | `compile-string-for-emacs` |
| `C-c C-r` | the region, evaluated | `interactive-eval-region` |
| `C-c M-c` | the region, compiled | `compile-string-for-emacs` |
| `C-c C-b` | the buffer (as today) | `compile-string-for-emacs` of its text |
| `C-c C-k` | the file, compiled and loaded (a buffer with no file: as `C-c C-b`) | `compile-file-for-emacs`, `load-file` |
| `C-c M-k` | the file, compiled, not loaded | `compile-file-for-emacs` |
| `C-c C-l` | a file, loaded | `load-file` |
| `C-c :` | an expression typed in the minibuffer | `interactive-eval` |
| `C-c C-p` | the expression before the point, pretty-printed into a pane | `pprint-eval` |
| `C-u C-x C-e` | the expression's value inserted at the point | `eval-and-grab-output` |
| `C-c E` | a variable's value, edited in the minibuffer | `value-for-editing`, `commit-edited-value` |
| `C-c C-u` | undefine the function at the point | `undefine-function` |

## W1 as built (2026-12-13)

`edit/src/scm_binding/swank.rs`, about 600 lines with its tests.

- **The reader** reads what Swank prints into an `Sx` (it can cross
  threads), and that into a `Val` on the UI thread: `nil` the empty list,
  `t` `#t`, a keyword a keyword, any other symbol a symbol as printed,
  `(a . b)` a `Val::Pair`. Pinned by every message shape W0 recorded and
  2,000 random data printed and read back.
- **The reader thread** answers `:ping` itself, acknowledges output
  (`:write-done`) at once while the shell's queue is under 256 unread
  messages and at the next poll past that, and routes a `:return` to the
  one waiting for it.
- **A question's break is aborted by the client.** `%swank-ask` asks on a
  worker of its own; a `:debug` whose pending ids are only questions (or
  questions given up after their timeout) is answered with
  `throw-to-toplevel` on its thread, and its `:debug-*` events never reach
  the shell. The ask answers `(:abort …)`.
- **A request's FORM is read by Swank in its I/O package, which uses no
  other** — found here: `(list …)` raised "undefined function EQ" from
  inside `with-main-thread`. Every form the shell builds names each symbol
  with its package (`swank:`, `cl:`, `edit-serve:`) and carries the user's
  code as strings, as SLIME does.
- The prims: `%swank-start`, `-connect`, `-address`, `-closed`, `-close`,
  `-rex` (async; its `:return` comes through the poll), `-ask` (waits),
  `-send` (a message as it is: `:emacs-interrupt`, `:emacs-return-string`),
  `-poll`, `-pending`, `-home`, and `%lisp-string`. `~/.slime-secret` is
  sent first when there is one.

Tests (`swank.rs`, `sbcl_tests`, skipped without `sbcl`):
`swank_answers_as_w0_measured` — connection-info says 2.32; the REPL's
output and values; `interactive-eval`'s `=> 1, 2`; a question answered in
under a second while the REPL thread sleeps 1.5 s; a break, a restart at a
stale level ignored, out by `sldb-abort`; `(read-line)` answered; a
runaway interrupted to a break with CONTINUE; a flood of output
interrupted; a question that breaks answering `(:abort …)` with no break
reaching the shell; a second client seeing the first's definition. And
`a_closed_swank_fails_what_is_out`: the image exits under a running send,
which fails, and the connection says it closed.

## W2 as built (2026-12-13)

- **`edit/sbcl/swank/`** holds v2.32's SBCL set unmodified (27 files,
  15,162 lines with the contribs `swank-loader:*contribs*` names, which its
  setup compiles), `VENDORED.md` saying where each came from and the one
  file whose licence is not public domain (`swank/match.lisp`: keep its
  notice), and a stand-in `slime.el` carrying only the version line
  `swank-loader` reads.
- **Compiled in** (`SWANK_FILES`), and written out under
  `~/.cache/edit/swank-2.32/src` when the tree is gone, a file only when it
  differs. Compiled files go to `~/.cache/edit/swank-2.32/fasl` either way.
  `every_swank_file_is_compiled_in` fails until a new file is in both.
- **`serve.lisp` loads beside Swank as a library**, before Swank listens,
  with `:edit-serve-compile-only` on `*features*` so it does not start its
  own server; the main thread then runs its job loop
  (`edit-serve::run-main-thread-jobs`). So `read-check`, `hints-in`,
  `with-main-thread` and the rest are there from W3's first send, and the
  cut to `extras.lisp` is W9's.
- `--disable-debugger` stays: an init file that breaks exits. Swank's
  threads bind a debugger hook of their own, so a request's break still
  reaches the editor.

Test: `swank_starts_from_the_copy_compiled_in` — written out to a fresh
directory, started twice; Swank's version and `with-main-thread` on the
main thread answer both times, and the second start is under 1.5 s.

## W3 as built, first half: parity (2026-12-13)

SBCL in `edit` now runs over Swank by default (`*sbcl-server*` is
`'swank`; `'serve` brings back `serve.lisp`'s own server until W9). Every
`sbcl_tests` test and the harness pass over Swank: the harness 40 drawn
runs in a row across two sittings, the break test 15. What is not built
yet is the second half of W3: D2's compile of def-forms, the sends table
above, and the TAB-during-a-send test.

- **`30-swank.scm`** is the backend `lisp-backend` builds on: a buffer's
  send is `(edit-serve:send PKG TEXT)` on `:repl-thread` (its own restart,
  `[ABORT] Give this send up.`, as L7 had); a REPL line is
  `swank-repl:listener-eval` in the REPL's package; the editor's questions
  run on a worker of their own (`t`), so they are answered while a send
  runs. One handler takes every event (`swank-event!`, a wake hook).
- **What is owed**, `*swank-out*`: each request the shell waits on, its
  kind (`send`, `repl`, `cmd`, `call`), whether its break has answered it,
  and the level it is parked at. A send answered with its break is the
  break's and not "running"; once its break is left it is owed its late
  return again. A break's command (a restart, `:abort`, `:top`, a value
  typed for a restart) is seen through when the break changes, not by its
  own answer, which comes first. `Session::settle` waits on this too
  (`swank-owed`).
- **A break shown again** — Swank re-sends level 1's `:debug` as level 2 is
  left, sometimes twice, and late — is recognised by level and message and
  says nothing; it must not see a command through (a late one settled the
  next `:top` before it ran, the first intermittent fault).
- **A send's break is in the send's package**, shown by its shortest name
  (asked once, cached), and lines typed in it are read there; out of every
  break the REPL's own package comes back.
- **A question that breaks** on a worker is aborted at its own level only
  (`sldb-abort` on that thread, its events quiet): `throw-to-toplevel` took
  the user's break below it too. The pending list is innermost first, so
  the request that raised a `:debug` is its first id.
- **Swank reads a request in a package that uses nothing**: plain Common
  Lisp from `lisp-ask` goes through `edit-serve::evaluated`, read in
  CL-USER; NIL comes back as `()` and T as `#t` (`lisp-said`,
  `lisp-true?`).
- **Three faults the concurrency found, all in `serve.lisp`'s
  assumptions.** Under its own server one request ran at a time; under
  Swank they run side by side.
  1. The read check locks every package, KEYWORD too, while it reads; a
     send interning a keyword meanwhile broke ("Lock on package KEYWORD
     violated when interning ALLOW-REPEATING"). Now user code (sends, and
     REPL lines through `swank-repl::*listener-eval-function*`) and the read
     check hold `*eval-lock*`, and the shell asks for a read only with
     nothing running and no break open.
  2. Swank's indentation thread walks every package and broke on the read
     check's scratch package, deleted as it looked. edit has no use for
     the indentation updates: `*configure-emacs-indentation*` is nil.
  3. The same race in `serve.lisp`'s own walks (completion's package names,
     `find-named`): scratch packages are made and dropped under
     `*packages-lock*`, and the walks leave them out (`user-packages`).
- **Words that changed in the tests** are Swank's: the interrupt's restart
  is `[CONTINUE] Continue from break.`, and a symbol nobody interned is
  `()`, not `NIL`.
- `EDIT_SWANK_TRACE=FILE` appends every message to and from Swank to FILE:
  each of the faults above was read off one.

## W3 as built, second half: D2 and the sends (2026-12-13)

W3 is done. Its new thing works: **TAB completes while a `(sleep 30)` send
runs** (`tab_completes_while_a_send_runs`, which fails against
`serve.lisp`).

- **D2.** `edit-serve:send` takes a MODE and the buffer's file: `defs`
  (C-M-x) compiles a form whose head begins `def` and evaluates anything
  else; `compile` always compiles; `pprint` pretty-prints. Compiling is
  Swank's own `swank-compile-string`, so Swank knows a definition's file
  (`find-definitions-for-emacs` names it), and each compiler condition
  becomes an L6 warning at its offset. The value of a compile is the name
  defined (`=> TWICE`), as an evaluated defun's was. One trap: Swank
  re-signals a warning outwards *before* making its condition, so send's
  own warning handler must decline while compiling, or nothing is said.
  The compiler's account of its temporary file is kept out of the
  transcript.
- **The sends**, in 27-lisp: C-c C-c compiles in a Lisp buffer (eval-defun
  elsewhere), C-c M-c the region, C-c C-k the buffer compiled and loaded,
  C-c M-k the saved file to a fasl, C-c C-p pretty-printed, C-u C-x C-e
  the value inserted (as a paste: one undo, any vi mode), C-c : from the
  minibuffer, C-c E a value edited (`value-for-editing`), C-c C-u undefine.
  C-c C-b stays eval-buffer and evaluates (values shown), not a compile.
  Key names are physical: C-c : is `C-c S-;`, C-c E is `C-c S-e`.
- Test: `c_m_x_compiles_a_definition_and_the_slime_sends_work` (D2, the
  note's mark, C-c C-c, C-c C-p, C-u C-x C-e, C-c C-u). C-c E, C-c :,
  C-c M-c, C-c C-k and C-c M-k are loaded and bound but not driven by a
  test.
- Gates: `cargo test -p edit` (239) twice, the harness 25 drawn runs in a
  row, clippy clean.

## W4 as built (2026-12-13)

**The debugger, live, as a page** (`31-debugger.scm`): C-h e during an
SBCL break opens `*debugger*` (after the break, C-h e is still the
snapshot). It shows the condition, its type, the restarts and the user's
calls, each a link, and is written again in place as the break changes (a
call opened, a break inside it, the break left, which the page then says).

| on the page | does |
|---|---|
| RET, `v` | goes to the call's source -- the subform, in the buffer it was sent from or the file it was loaded from; M-, comes back. RET on a restart takes it |
| `t` | shows or hides the call's locals (each printed: the inspector is W6) |
| `e` | evaluates an expression in the call, in its package, locals in scope |
| `r` | restarts the call |
| `R` | returns a value from the call; the send goes on with it |
| `n`, `p` | the next, previous call |
| digit, `a`, `q` | a restart, abort, leave the page |
| click | a call becomes current; a restart is taken |

The keys act on the call under the cursor, else the last one the page was
on. Each is a procedure of a call's number -- `debugger-source`,
`debugger-eval-in`, `debugger-restart-call`, `debugger-return-from`,
`debugger-toggle-locals` -- which is what the test drives.

- **Each break keeps a record** (30-swank, `*swank-dbg*`; a stack beside
  `*swank-breaks*`): thread, level, condition, restarts, the user's calls
  with Swank's frame numbers, and which are open. Locals are asked for the
  four innermost calls as it breaks (the snapshot needs them), the rest on
  `t`. It had been twelve, eagerly; a frame with no debug info answers
  with a break of its own (aborted, but noise).
- **A call's source is a place in the buffer** because the compile is told
  where the sent text begins (`edit-serve:send`'s POSITION, from 27-lisp's
  wrap): Swank's location is `(:offset START OFF)`, START the position given
  and OFF the subform's within the text.
- Wording that is SBCL's: compiled code's type error reads "Value of Y in
  (CAR Y) is 42, not a LIST."; `eval-string-in-frame` answers as SLIME's
  echo area does, "=> 63 (6 bits, #x3F, #o77, #b111111)".
- Test: `the_debugger_goes_to_a_call_evaluates_in_it_restarts_it_and_returns_from_it`
  -- `(fr 21)` compiled `(debug 3)` and sent: its source is `(car y)` at its
  column, `(+ x y)` is 63, restart breaks again at level 1, returning
  `'returned` finishes the send (`=> RETURNED`) and the break is gone; `t`
  typed on the page hides and shows the locals.

## W5 as built (2026-12-13)

`32-lisp-xref.scm`. **M-.** asks Swank (`find-definitions-for-emacs`)
first, then the project's index and the open buffers (27-lisp), each place
once. A place is `(:offset START OFF)` into the text as it was compiled;
when it no longer begins with Swank's `:snippet` (lines moved, unsaved),
the snippet's first line nearest it is the place. **Who-calls** and its
family (`swank:xref`) list in the minibuffer as M-? does: C-c C-w c calls,
w callees, r references, b binds, s sets, m macroexpands, a specializes.
SBCL's xref gives the caller's definition; the place is moved to the first
`(NAME` inside that form, so RET lands on the call.

Test: `m_dot_and_who_calls_go_where_swank_says` -- two lines added above a
sent defun, unsaved, and Swank's place is found at its new line; who-calls
LEAF gives CALLER at `(leaf y)`'s line and column.

## W6 as built (2026-12-13)

`33-inspector.scm`: Swank's inspector page (`:title`, `:content` of text,
`(:value TEXT N)` parts and `(:action TEXT N)` buttons) as a markdown page,
`*inspector*`, each part a link. RET or a click inspects a part or does an
action; `l` `r` back and forward, `g` again, `m` the next 500 parts of a
long object (`inspector-range`), `*` a part to the REPL as its `*`, `q`
leaves. Opened by C-c I (`C-c S-i`; an expression, the one before the point
offered), by `i` on the debugger's page (a local of the current call,
`inspect-in-frame`), and by Swank's `:inspect` event, which is answered at
once (SLIME answers when its inspector closes). Text that markdown would
read as markup is put in a code span; a link's brackets become ⁅ ⁆.

Test: `the_inspector_goes_into_parts_and_back_and_pages_a_long_vector`.

## W7 as built (2026-12-13)

`34-lisp-tools.scm`, SLIME's keys: C-c RET macroexpands the form at the
point once and C-c M-m fully (`*macroexpansion*`); C-c M-d disassembles;
C-c C-d a is apropos with each name's kinds and docs; C-c C-d f is SBCL's
whole describe; C-c C-t traces or untraces, the calls said in the REPL;
`M-x lisp-threads` lists the image's threads, RET on one's [kill] kills it;
`M-x lisp-load-system` loads an ASDF system (the nearest `.asd` offered),
its output and any break as a send's.

**The indenter learns `&body`.** Swank tells Emacs which macros take a
body (`symbol-indentation`); edit's indenter (`language/lisp.rs`) keeps a
table of such names, filled by `%lisp-body-form`. After a send that holds a
`defmacro`, `edit-serve::body-macros` names those of its macros with
`&body`; after a system loads, `all-body-macros` names every one in the
image's own packages. Their uses then indent two in, as `when` does, where
before they lined up as a call's arguments. The names are kept without a
package: two packages' macros of one name indent alike, as they would in
Emacs with one `common-lisp-indent-function` property per symbol name.

Test: `the_small_ones_each_answer`, one check each, the indent before and
after the macro is sent and of a loaded system's macro.

## W8 as built (2026-12-13)

`M-x sbcl-connect HOST:PORT` (30-swank) attaches to a Swank some program
started -- `(swank:create-server :port 4005 :dont-close t)` in a cl-ray or
cl-wgpu image -- as the SBCL Lisp buffers send to. In order: the
connection (`~/.slime-secret` first, W1), `connection-info` for the
version (a Swank other than 2.32 is said in the echo, not refused), the
contribs edit uses (each `ignore-errors`: one missing costs what it gives),
**serve.lisp sent as text** and loaded compile-only (the image may be on
another machine; it is what completion, describe, the sends and a
buffer's package are answered by), then the REPL. `M-x remote-stop`
detaches: the close kills only a process edit started, and says "detached
from SBCL at …, which runs on".

What differs in an image edit did not start:

- **The read check is off** (brackets only): it locks every package for a
  moment, which the program's own threads would trip on.
- **Swank's settings are left as they are.** Edit's own SBCL turns off
  `*configure-emacs-indentation*` and routes the REPL through
  `locked-repl-eval`; an attached image may have Emacs on it as well, which
  wants both as SLIME set them.
- **`with-main-thread` raises** rather than waits: the main thread is the
  program's, and nothing there runs edit's jobs (`*jobs-running*`).

Test: `sbcl_connect_attaches_and_detaches_leaving_the_image_running` -- an
SBCL started with `create-server` stands in for cl-ray: attach, a name it
defined completes, a defun sent from a buffer is called by a second client
connected at the same time (Emacs's place), `on-main-thread` refuses, and
after detaching the image runs and answers. Not tried against a real
cl-ray: the plan's exit names one, and k2's own use is that check.

## W9 as built (2026-12-13)

**serve.lisp is a library now**, 1,233 lines to 711: its wire (a reader of
its own, the request loop, the listener), its break loop (the numbered
restarts, `:abort`, `:top`, a value read for a restart) and the old
protocol's `in`, `answer`, `framing` and `definitions-in` are gone, with
`sb-bsd-sockets`. What stays is what edit asks of it over Swank: `send`,
completion, describe, the argument hints, the read check, body macros and
the main thread's jobs. It compiles with no warnings; the 15 style
warnings it had were the break loop's forward references.

**The switch is gone** (`*sbcl-server*`, `swank-server?`, 21 uses): each
place keeps its Swank half. With it go `sbcl-idle?` (a question runs on a
worker of its own, so the suggester's hints are asked while a send runs),
the SBCL branch of `lisp-ask` and of the read check, and M-.'s `loaded`
sites (Swank's `find-definitions-for-emacs` answers them).

**remote.rs** loses `extra_keys` and its reader: the keys only serve.lisp
sent (`:level`, `:restarts`, `:locals`, `:asking`, `:package`,
`:warnings`, `:warning-at`), and so the answer's raw text, which the
inbox carried beside each `Response` for them. Its three tests of the old
wire go: `sbcl_answers_the_protocol` became
`serve_answers_values_and_completion_over_swank` (values as edit prints
them, completion of a name sent and of SBCL's own; warnings and describe
were already tested over Swank); `a_send_reaches_the_main_thread` is the
same checks over Swank; `an_interrupt_stops_sbcl_and_it_stays_up` is
`a_lisp_error_is_a_break`'s interrupted runaway.

**The harness draws W4–W7**: `the_slime_tools_by_their_keys` loads a file
with C-c C-k and, in an order the seed draws, takes a break to the
debugger's page and `v` to the call's source; who-calls to the call and
M-, back; inspects a list, a part of it, `l` and `r`; expands a macro with
C-c RET; and traces a function, sees its call in the REPL and untraces it.

Found by the harness: **who-calls finds nothing of evaluated code.** SBCL
keeps who calls what only for compiled code, so after C-c C-b (an
evaluation, as SLIME's eval-buffer is) the list is empty; it says so now,
and names the keys that compile. And **C-c C-k does not load a file that
fails to compile** (a full warning: `(car (/ n 2))`), where SLIME asks
whether to load it anyway. Left as it is; the warnings are marked at their
forms.

## After W9: the keys page and the demo film (2026-12-14)

- **`M-x view-swank-keybindings`** (`34-lisp-tools.scm`): every Swank
  function and its key on one markdown page, by what it is for -- starting
  and connecting, sending, the REPL, the debugger, the inspector, finding,
  the tools, the threads page. The keymap's keys are looked up as the page
  is made, and one a host does not bind says so;
  `the_swank_keys_page_lists_only_what_is_there` fails if a listed key is
  unbound or a named command is not defined.
- **The demo film**, `edit/tools/film_swank.py OUT.mp4`: a new Lisp file
  typed, sent every way, broken into the debugger, inspected, and the small
  tools, each key in the caption. Filming it found four bugs, all fixed
  with tests:
  - the debugger's **`n`/`p` did nothing**: a markdown page refused every
    key motion, and the walk they did (down, home, until a call's link)
    stuck on the page's paragraph wrapped over two rows. A page's cursor
    now moves by the arrows (`editorpane::act`), and `n`/`p` go by the
    break's list of calls straight to the call's link;
  - the debugger's **`i` read its expression in CL-USER**, the page being
    no Lisp buffer, so a local of a call in another package was "it
    raised": it reads in the call's package now, as `e` does;
  - the debugger's page set a condition's **`*SQUARE*` in italic** as
    SQUARE: its text is escaped now (`md-escape`, `12-error-pane.scm`);
  - and a film's `C-h e` typed at the REPL during a break is the REPL's `e`
    (its own break key): the film goes to the file first. Not a bug, but
    worth knowing.
- **The whole-editor tour**, `edit/tools/film_tour.py OUT.mp4` (about five
  minutes; the real claude, rust-analyzer, scm and SBCL). It found two
  more, fixed with tests:
  - **a file's package from its first line was CL-USER**: the point above
    the file's `(in-package …)` read in CL-USER, so `C-c I` on `*square*`
    from the top of shapes.lisp could not find it. SLIME looks below when
    nothing is above (`slime-find-buffer-package`); edit does now;
  - the file tree had no way to **load a file into its image**: `l`, and
    "load into the image" in the tree's menu, open the file and run it
    whole in its language's image (`files-load`, `17-files.scm`).
  - Not fixed, noted: after `C-s … RET` the match stays selected, and a
    motion (`C-e`, `end`) stretches the selection, so typing replaces the
    line; Emacs's isearch leaves no active region. `C-g C-g` drops it.

## Stages

Each leaves the suite green; what needs SBCL skips without it. The
existing SBCL tests — `remote.rs`'s `sbcl_tests` (nine) and
`edit/tests/sbcl_harness.rs`, whose sessions are drawn differently each
run — are the measure of "nothing was lost": **W3 is done when they pass
against Swank.**

| | what | exit criterion |
|---|---|---|
| **W0** ✔ | Measure Swank (above). | this document |
| **W1** ✔ | **The client.** `swank.rs`: frames; the reader of printed data into `Val`; a reader thread; `%swank-rex` (async, by id) and `%swank-ask` (waits for its own answer, with a timeout); events queued for the poll; pong at once; `:write-done` on drain; `%swank-interrupt`. Start by `swank-loader` from a directory. | the probe's cases as Rust tests against a real SBCL: connection-info, a send with output, values, an error to `:debug` and out by abort, a restart at a stale level ignored, `(read-line)`, an interrupt of `(loop)`, a flood of output interrupted, two clients on one image. The reader: every message W0 recorded reads back, and random nested data round-trips. |
| **W2** ✔ | **Where Swank comes from** (D1). The pinned copy in the tree, compiled in for a binary whose tree is gone and written out once to `~/.cache/edit/swank-2.32/`, compiled files beside it; `extras.lisp` cut from `serve.lisp`. | `sbcl-start` listens with no Quicklisp and no network, from a binary run outside the tree; second start under 0.5 s; `every_shell_file_is_compiled_in`'s like for the Lisp files |
| **W3** | **What a Lisp buffer has today, over Swank.** `swank-backend`: sends (D2), the REPL's line and prompt, packages, completion, describe, the hint (`autodoc`, its marked argument shown as the hint marks one), the compiler's notes as marks (L6, now at the subform), `M-.`, the read check and the suggester's hints through `extras`, the main thread. The break as L7 has it: listed restarts, single keys, a value asked for at its own prompt, `C-h e` with calls and locals. A switch, `*sbcl-server*`, keeps `serve.lisp` selectable until W9. | `sbcl_tests` and the harness pass with Swank, 25 drawn runs in a row, changed only where the words are Swank's (its restart list has `RETRY` and `*ABORT`; a send given up answers `(:abort "#<UNBOUND-VARIABLE …>")`, the condition printed, where `serve.lisp` gave a message). And one thing new: TAB completes while a `(sleep 30)` send runs. |
| **W4** | **The debugger past L7.** In the error pane: a call opens to its locals on demand; RET on a call goes to its source (a file, or the buffer it was sent from); evaluate in a call; restart a call; return a value from a call; a local to the inspector (after W6: until then, its printed value). | each against a function compiled `(debug 3)` and sent from a buffer: the pane's line for `(fr 21)` jumps to `(car y)`; `(+ x y)` there is 63; restart-frame breaks again at the same place; return-from-frame finishes the send |
| **W5** | **Finding things.** `M-.` through `find-definitions-for-emacs` first, the project's own index (L5) after it, a `(:buffer …)` place found again by its snippet when lines have moved. Who-calls, who-references, who-binds, who-sets, who-macroexpands, who-specializes into 10-xref's list. | `M-.` on a name sent with C-M-x and never saved finds it; who-calls on a leaf lists the call site and RET goes to the call, not the `defun` |
| **W6** | **The inspector.** A pane: a page's text, its parts as places RET opens, back, forward, refresh, a part to the REPL as `*`. From a value at the REPL, an expression (`C-c I`), a frame's local, and the `:inspect` event. | a list holding a string and a hash table: into the string, back, into the table; a CLOS object's slots; a 10,000-element vector pages (`inspector-range`) instead of arriving whole |
| **W7** | **The small ones.** Macroexpand once and fully, in a pane (`C-c RET`); disassemble; apropos; SBCL's full `describe`; trace on and off; threads, listed and killed; `load-system` for an `.asd`; the indenter told a macro's `&body` from `:indentation-update`. | one test each; a `defmacro` with `&body` sent from a buffer indents its uses as a body form with no table entry |
| **W8** | **Attach.** `M-x sbcl-connect`, the version check, `extras` loaded over the wire, the secret, detach without killing the image. | a cl-ray started in a terminal with `(swank:create-server)`: attach, complete a verb, send a form, detach, and it still runs; Emacs attached at the same time sees the definition |
| **W9** | **Take out what Swank replaced.** `serve.lisp`'s wire and break loop, `remote.rs`'s `extra_keys` and the SBCL half of its tests' scaffolding, the switch. [sbcl-plan.md](sbcl-plan.md) marked superseded where it is; [agent.md](agent.md) and the manual's SBCL section rewritten to what is. The harness draws W4–W7's steps too. | about 550 lines of Lisp and the switch gone; the gates |

W1–W3 are the migration and buy one new thing (questions answered during
a send) and two better ones (notes at the subform, `M-.` on a sent form).
W4–W7 are what the question asked for. W8 is small once W2 exists. W9 is
the simplification that pays for the copy of Swank.

Sizes, as guesses: the client about 500 lines of Rust with as much again
in tests; `30-swank.scm` about 400 for W3 and 150 a stage after; `27-lisp`
loses about 100. W1 and W3 are a day each, W2 and W4–W8 half a day each,
W6 the larger of those.

## Risks

- **Swank's calls change between versions.** Two argument lists differed
  from memory in W0, and nothing I remembered of the protocol had
  `:write-done` in it. The pinned copy (D1) is
  the answer for an SBCL `edit` starts; an attached image has whatever it
  has, and the version check can only warn.
- **A copy of 14,712 lines that this project did not write.** The house
  rule is that a library is written against its specification so every
  procedure is one the project can test and change. That rule is scm's
  libraries'; this is another program's server, used whole, as SBCL is.
  It is still the first such thing in the tree and D1 is Kevin's.
- **The transcript's words change.** Swank's restart list, its `=> 1, 2`,
  a given-up send as a printed condition. Tests that assert words are edited in W3, and
  each edit is a place to check the new words are no worse.
- **Frames of Swank's own in every backtrace** (`SWANK::EVAL-REGION`,
  `SWANK-REPL::TRACK-PACKAGE`, …). `serve.lisp` takes its own out
  (`server-frame-p`); the shell does the same for Swank's, by package.
- **One connection's reader thread must never wait on the shell**, or a
  `:ping` goes unanswered and Swank thinks the editor dead. Pong is sent
  from the reader; only `:write-done` waits for the drain.
- **The agent's `eval` tool must not be left in a break** (sbcl-plan's
  risk, unchanged): on `:debug` for its own request it aborts that level
  and reports the condition and the restarts.
- **A sync question that breaks.** Completion that signals now opens a
  break on a worker thread nobody is looking at. `%swank-ask` aborts any
  `:debug` raised by its own request (the event's last field lists the
  pending ids) and answers nothing.
- **`interactive-eval` reads one form.** A selection of several forms goes
  to `compile-string-for-emacs` or to `listener-eval`, which read them all.
- **Two servers during W3–W8.** The switch doubles what a change to
  27-lisp must be tried against. Keep the window short; do not add to
  `serve.lisp`'s protocol half after W1.

## Decisions for Kevin

- **D1 — where Swank comes from.** (a) A pinned copy of v2.32's SBCL set
  in `edit/sbcl/swank/`, public domain, compiled in as `serve.lisp` is so
  ray's modeler has it from a git checkout. (b) The user's Quicklisp:
  nothing in the tree, a version that moves with the dist, and no Lisp
  without Quicklisp. (c) Fetched once into the cache. *Recommend (a)*: it
  is the only one where the client and the server cannot disagree, and
  the only one that works on a machine with SBCL and nothing else.
- **D2 — what a send is.** Today every send evaluates and answers a value.
  SLIME has two: evaluate (`C-M-x`, `C-x C-e`: a value, no place) and
  compile (`C-c C-c`: notes at the subform, a place for `M-.` and the
  debugger, no value). *Recommend:* `C-M-x` on a defining form (its head
  begins `def`) compiles it and echoes `compiled SQ` and its notes; on
  anything else — a scene's `(add-sphere …)` — evaluates and answers the
  value; `C-x C-e` always evaluates; `C-c C-b` of a saved file is
  `compile-file` and load, of anything else a compile of its text.
- **D3 — one stack of breaks or one per thread.** *Recommend one* (sends
  on `:repl-thread`), which is today's behaviour and the harness's, with
  the editor's own questions on workers. SLIME's way lets a second send
  run while the first is in a break, and needs a list of open breaks.
- **D4 — fuzzy or compound completion.** `m-v-b` (compound) is exact and
  quick; `mvbind` (fuzzy) is looser and ranks. *Recommend compound for
  TAB*, fuzzy behind a setting.
- **D5 — is `serve.lisp` kept as a fallback after W9?** It needs nothing
  but SBCL. *Recommend no*: with D1(a) Swank needs nothing else either,
  and two servers is the cost this plan exists to stop paying.
- **D6 — order after W3.** *Recommend W4, W5, W6* — the debugger first, as
  D6 of sbcl-plan chose — then W8 before W7 if attaching to cl-ray is
  wanted sooner than the small ones.

## Out

Stepping (measured, above). Presentations. Stickers and several REPLs
(SLY's). A profiler view. Other Lisps: the client is not SBCL's, but
`extras.lisp` and the pinned set are, and CCL or ECL is a second set and
a second `extras`, not planned. Scheme.
