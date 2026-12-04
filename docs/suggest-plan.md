# Suggestions as you type in `edit` — plan, 2026-12-02

**Status: G0 MEASURED (2026-12-02), a go; G1 BUILT the same day ("G1 as
built"); G2 and G3 BUILT too — the mode, its switch and its keys, and the `claude`
that answers ("G3 as built"). G4's shaping of an answer is built too ("G4, the shaping, as built").
**What is left of G4 is measurement and use**: what to send in place of
the signatures, and Kevin's two days with the log running. G6 is built,
both halves ("G6, Common Lisp, as built"; "G6, Rust, as built"), and G5
("G5 as built"). All of it is pushed and ray's pin has it: "Where it
stands at the end of 2026-12-03".**
The numbers are under "G0 as measured". They change three things the plan
said before them — the model, how the process is kept, and what the
signatures are worth — and each place below that G0 overtook says so. The
sizes of G1–G3 are still guesses.

Kevin, 2026-12-02: *"so how do I add code-assist to my editor agent ? This
is where as you type it suggests next lines of code"*.

Kevin, the same day, on reading this plan: *"I would prioritize scheme (scm
standalone or in ray) as a priority. Also the coding assist mode needs to
be toggle-able."* Both are taken: see "Scheme first" and "The toggle", and
the stages are ordered by them. "In ray" is read here as ray's Scheme — a
scene or a script edited in `edit`, with or without a ray started
(`M-x ray-start`). Whether it also means the modeler's own pane is D5.

So: while you type in a buffer, the editor asks a model what comes next
and shows the answer dimmed at the cursor — text that is not in the buffer
until TAB puts it there. It is a second use of the login the agent pane
already has ([agent.md](agent.md), [agent-panel-plan.md](agent-panel-plan.md)),
not a feature of the conversation in the pane.

A bare path here is this repo; a `ray/` prefix is the other.

## What exists

Read at scm `cf24cde`, `claude` 2.1.303.

| needed | what there is | where |
|---|---|---|
| text drawn that is not in the buffer | **nothing.** The pane draws the buffer, the selection, the cursor and underlines for diagnostics. No prim takes text to show at a position. | `edit/src/widget/editorpane.rs` (`draw`, 3966) |
| a place on the typing path | the `:editor-completion` text handler: after each insert it refreshes the completion popup and `(editor-eldoc)`. Backspace does the same in `bind-editor-completion-keys`. | `edit/scm/09-complete.scm` 296–312, 374–381 |
| "the user has paused" | **nothing.** The shell has no timer; the one hold timer (the marking menu's) is the host's event loop. | `edit/scm/00-base.scm` 17 |
| an answer arriving off the UI thread | a thread queues, calls `wake()`, and the host runs `*wake-hooks*` on the thread that owns the panes. Seven things already come back this way, the agent among them. | `edit/src/wake.rs`, `edit/scm/14-remote.scm` 133–166 |
| a model to ask, with no credential in the editor | `claude -p` over stream-json, one process per conversation, started without the API-key variables. | `edit/src/agent.rs` |
| a second conversation beside the pane's | **not as it stands.** The agent's state is one thread-local with ONE process slot, and `send` with a different profile kills the process that is there (997–1030); it also refuses while a turn is being answered. A suggester sharing it would end the pane's conversation at the first keystroke. | `edit/src/agent.rs` 681–725 |
| stopping a request that is out of date | the interrupt `control_request`, which the CLI answers at once and survives. | agent-panel-plan.md, "One process per conversation" |
| TAB | taken: it cycles the popup, completes mid-symbol, and indents otherwise. | `edit/scm/09-complete.scm` 347–357 |
| an HTTP client | **none.** `edit` depends on `serde_json` and no network crate. | `edit/Cargo.toml` |

**The one number there is.** agent-panel-plan.md measured a warm process,
Haiku, trivial turns: 0.01 s before the model is asked, **1.2 s to the
first token**, 1.2–1.3 s to the end of the turn. That was the agent's
profile — Claude Code's whole system prompt and its tools. A suggester's
profile is far smaller, and whether that moves the 1.2 s is the first thing
G0 measures. At 1.2 s a suggestion is something that appears when you stop,
not something that keeps up with typing.

## The shape

    edit/src/suggest.rs               the suggester: its own process, the pause, the request in flight
    edit/src/scm_binding/suggest.rs   the %suggest-* prims
    edit/src/widget/editorpane.rs     the ghost: held by the Doc, drawn by draw, cleared by act
    edit/scm/28-suggest.scm           when to ask, what to send, the keys, the source
    edit/scm/09-complete.scm          two calls on the typing path, beside (editor-eldoc)

Four parts, each replaceable without the others.

**The ghost.** `(%editor-set-ghost id text)` and `(%editor-ghost id)`. The
pane holds the text against the cursor's offset and draws it after the
cursor in a theme ink of its own (`ghost`). It is not in the buffer: not
saved, not searched, not in undo, not sent to a backend, not what
`editor_read` hands the agent. Any `act` clears it, so no path can leave
one behind a moved cursor; the shell sets it again where it should stay
(below, "typing through").

**The pause.** Rust, because the shell has no clock. `(%suggest-request
key text)` records the request and a count; a thread sleeps the delay and
sends only if the count has not moved. A request in flight when a newer
one is recorded is interrupted. The answer queues and wakes the host;
`(%suggest-poll)` on `*wake-hooks*` returns `(key text)`, and the shell
shows it only if KEY — buffer, offset, and a count of edits — is still
where the cursor is.

**The source.** `*suggest-source*`, a procedure of the request. The first
one is `claude`; a local model (G7) is another. What a request carries:
the file's name and language, the text before the cursor (bounded), the
text after it (bounded, smaller). What comes back is the text to insert
and nothing else. The shell trims it: a code fence the model added, a tail
that repeats what already follows the cursor, anything past a cap of lines.

**The suggester's `claude`.** A process of its own in `suggest.rs`, built
from `agent.rs`'s `argv`, `claude_bin`, `subscription_only`, `user_line`
and `write_line` (made `pub(crate)`), with none of the agent's asks, tool
calls or login. Its profile: the model G0 chose (Sonnet 4.6 with `--thinking
disabled`, not "the fast model" — see "G0 as measured"), `system_prompt`
REPLACED by a few lines ("continue this code; answer with the code only"), no tools, no
MCP, `setting_sources` empty so no hook or plugin runs, one turn.

One thing the agent's design gets wrong for this use: **a conversation
remembers.** Every request sent down one process becomes history, so the
hundredth suggestion would be asked with ninety-nine earlier buffers in
front of it. A process per request costs 0.6–1.3 s before the model is
asked. The candidates are a spare process started while idle and used for
one request, or one process recycled every N requests; G0 measures both.
**G0: the spare.** A process left idle three seconds answers its first
request as fast as a warm one, and one process grows by about 1,900 tokens
a request.

## Scheme first

Scheme is the language this is built for and judged in: a plain scm
program, and ray's Scheme (a scene, a script under `ray/scripts/scm`).
Rust and Lisp buffers get nothing until G6, and the suggester is off in
every `*non-scheme-languages*` buffer until then.

That is not only an order of work. Scheme is where a model on its own is
weakest and the editor is strongest:

- **The model does not know the names.** ray's verbs, their keyword
  arguments (`:at`, `:rotate`), scm's own extensions and the editor's shell
  are in no training set. The editor has a live image that does know them:
  the backend's `:signature` and `:doc` for a name, `:complete` for what is
  bound (`edit/scm/07-backend.scm`). So a Scheme request carries the
  signature of the form the cursor is in — what eldoc already shows — and
  the signatures of the other heads called in the enclosing top-level form.
  With a ray started those are ray's verbs; without one they are the
  editor's image, and ray's Scheme half as the index holds it.
- **The reader can check the answer.** A suggestion that leaves the buffer
  unreadable is cut back to the longest prefix whose brackets balance
  against what follows the cursor (`edit/src/sexp.rs`), and one that still
  does not read is not shown. No such check exists for Rust.
- **Closing brackets are the editor's, not the model's.** The request ends
  at the cursor inside an open form; the answer is asked for up to the end
  of the form it is in, and the trimming drops closers the buffer already
  has.
- **What a wrong name looks like is known.** A head the image does not
  bind and the buffer does not define is a guess. G4 measures how often
  that happens with and without the signatures; whether such a suggestion
  is dropped or shown is decided on that number.

G0 therefore measures on Scheme: files from `edit/scm` and scenes from
`ray/examples`, cut at a cursor, with and without the signatures.

## The toggle

The mode is one switch, and it is always in reach:

- `(suggest-mode)` flips it; `(suggest-mode #t)` and `(suggest-mode #f)`
  set it. `M-x suggest-mode`, a key (proposed `M-i`, to be checked against
  the keymap at G2), an entry in the editor's menu, and a mark on the
  status strip that shows the state and flips it on a click, as the robot
  icon does for the agent's column.
- **Off is off at once**: the ghost goes, a request in flight is
  interrupted, the pause is dropped, and the suggester's process is
  stopped. Nothing is sent while it is off, and no process waits.
- **On starts nothing** until the first pause in a buffer it applies to.
- The state is the user's, kept per project where the agent's session is
  kept, and starts OFF where nothing is kept (D3).
- A second switch under it, per language (`*suggest-languages*`, at first
  Scheme only), so turning the mode on in a Rust buffer says why nothing
  happens.

## When it asks

Only when all of these hold; otherwise there is no request and no ghost.

- the mode is on, and the buffer's language is one it applies to;
- the buffer has a file, is not view-only, and typed characters insert
  (`editor-insertish?`: vi's insert or replace mode, or vi off);
- no selection, no completion popup (`*editor-comp*`), no prefix key armed;
- the cursor is at the end of its line, or only closing brackets and
  blanks follow it;
- the last thing that happened was an insert or a backspace — not a
  movement, a click or a load.

**Typing through.** If the character typed is the ghost's next character,
the ghost loses that character and stays; nothing is asked. Anything else
clears it and starts the pause again.

**Keys.** TAB takes the whole ghost when one is showing, as one undo step;
with none showing TAB is what it is today. `C-g` drops it. Escape drops it
and then does what Escape does, so vi still leaves insert mode on one
press. Taking a word or a line at a time is G5.

## Stages

Each leaves `cargo test -p edit` green. G1 and G2 need no model and are
worth having whatever G0 says.

| | what | exit criterion |
|---|---|---|
| **G0** | **Measure, on Scheme.** A scratch script against the real `claude` with the suggester's profile, over cursors cut in `edit/scm` files and `ray/examples` scenes. How many answers read, and how many call only names that exist, with and without the signatures. First token and end of turn, for a one-line and a five-line answer, with about 2k and about 8k tokens sent. The same for a process's FIRST turn when it was started beforehand (is the 0.6–1.3 s paid before the first line on stdin?). Request 50 down one process: does the time or the answer drift. How long an interrupt takes to free the process for the next request. What 100 requests do to the subscription's five-hour figure (`usage()`). | a table here under "G0 as measured"; D1 and D2 answered with evidence; a go or a stop |
| **G1** | **The ghost.** The two prims; the Doc's field; `draw` shows it in the `ghost` ink in both themes; `act` clears it. A ghost of several lines: read `draw` first and say here whether the rows below can be opened or the further lines are painted over what is there, as the popup is. | a test sets a ghost and asserts the buffer's text, its modified flag and its undo are untouched, and that a movement clears it; filmed on the journal: one line and four lines, light and dark |
| **G2** | **The shell around a fake source.** `28-suggest.scm` in `SHELL` and `EMBEDDED`; the rules of "When it asks"; typing through; TAB, `C-g`, Escape; the whole of "The toggle" — the procedure, the key, the menu entry, the mark on the strip, the state kept per project; Scheme buffers only. The source is a procedure a test supplies, answering at once. | tests through the standalone shell: TAB inserts the ghost as one undo step; TAB with no ghost still completes and still indents; typing the ghost's first three characters leaves the rest; nothing is asked in vi normal mode, with a popup up, mid-line, in a Rust buffer, or with the mode off; turning it off with a ghost showing removes the ghost and tells the source to stop; the state survives a restart |
| **G3** | **The pause and the process.** `suggest.rs` and its prims: the delay, the count, the interrupt of a stale request, the queue and the wake; the process kept as G0 says (spare or recycled); stderr drained; `stop()` at exit. The agent's `Shared` is not touched. | against a fake `claude` (`EDIT_CLAUDE_BIN`, as A2): ten keys typed 50 ms apart make ONE request; an answer for an offset the cursor has left is not shown; a request during an agent turn leaves the agent's process and its turn alive, and the reverse |
| **G4** | **Scheme, in real use.** The prompt; the bounds on what is sent; the signatures from the buffer's backend, the editor's image or a started ray; the cut to balanced brackets and the read check; the trimming; **the ghost's indentation is the editor's, not the model's** (below, "The indentation"). Turning the mode off stops the process. `docs/agent.md` gains a section. | tests: an answer with one closer too many is shown without it, one that does not read is not shown, an answer indented wrongly is shown indented as `indent-defun` would leave it and TAB then inserts exactly what was shown, and a request made in a scene with a stand-in ray carries the verb's signature. Then Kevin's use is the gate: a day in `edit/scm/*.scm` and a day in a ray scene with ray started; the median pause-to-ghost time and the share of ghosts taken, logged, set down here |
| **G5** | **Comfort.** Take a word (`M-right`) or a line; what to do with a suggestion that calls a name nothing binds, on G4's number. | by use |
| **G6** | **Other languages.** Rust and Lisp buffers, through `*suggest-languages*`: what each sends in place of signatures (a language server's hover, SBCL's arglist) and what stands in for the read check. | a day in `edit/src` |
| **G7** | **A local source,** only if G4 says the wait is the problem. A fill-in-the-middle model served on localhost; plain HTTP over a `TcpStream` or a `curl` child, so `edit` gains no crate. | the same shell tests with `*suggest-source*` changed and nothing else; the median time beside G4's |

**The indentation** (Kevin, 2026-12-02, of G1's stills: "is the phantom
text correctly indented?" — there it was, being typed by hand; "yes, add
it to G4"). The pane draws a ghost as it is given, and the model's leading
blanks are not to be trusted: G0 did not score them, and in its answers
they were often wrong where the code was right (`placed-curves.scm`: the
file goes on at column 16, Sonnet 5.5's answer at column 9). The editor
already knows the answer — `Language::indent` (`edit/src/language.rs`),
which Enter and `indent-defun` use. So before a suggestion is shown, each
line after its first has its leading blanks replaced by what that indenter
gives for the buffer's text up to the cursor with the suggestion's earlier
lines after it. A line inside a string the suggestion opened is left as
the model wrote it, as `indent-defun` leaves strings alone. The ghost is
then what TAB inserts, character for character, and what the buffer would
hold after an `indent-defun`. Scheme and Lisp have such an indenter; what
G6's other languages do instead is G6's to say.

Guessed sizes: G1 about 150 lines of Rust; G2 about 250 of Scheme; G3
about 350 of Rust; tests as much again.

## G0 as measured (2026-12-02)

`claude` 2.1.303, macOS, the subscription login (`apiKeySource: none`; the
API-key variables removed). The profile: `-p`, stream-json both ways,
`--tools ""`, `--setting-sources ""`, `--strict-mcp-config`,
`--disable-slash-commands`, `--no-session-persistence`, and a four-line
`--system-prompt-file`. `init` reported no tools, no MCP servers and no
slash commands.

**The cursors.** Forty, cut by a seeded script at the end of a line inside
a top-level form of four lines or more: twenty in `edit/scm/*.scm` (one a
file) and twenty in `ray/examples/**/*.scm`. Sent: up to 6,000 characters
before the cursor, 1,200 after, and — "with signatures" — the signatures
of the heads already written in the form (from `define`s in `edit/scm`,
and from `ray/api/ray/api.jsonl` and ray's prelude). About 2,300–2,900
tokens a request. Each answer is one run; a count out of 40 is good to a
few either way.

### The model: none of the three choices is the plan's "haiku"

| model | thinking | what it does to the wait |
|---|---|---|
| `haiku` (Haiku 5.5) | on for every real request, 500–2,300 tokens; **nothing turns it off** | first token 3–16 s |
| `sonnet` (Sonnet 5.5) | on for 23–31 requests of 40; nothing turns it off | 1.0–1.4 s when it does not think, 4–15 s when it does |
| `claude-haiku-4-5`, as it comes | on, and unbounded: one answer thought for 41,933 tokens and 282 s | unusable |
| `claude-haiku-4-5 --thinking disabled` | off | first token 0.5 s |
| `claude-sonnet-4-6 --thinking disabled` | off | first token 0.65 s |

Tried against Haiku 5.5 and ignored by it: `MAX_THINKING_TOKENS=0`,
`--effort low`, `--settings '{"alwaysThinkingEnabled":false}'`,
`CLAUDE_CODE_DISABLE_THINKING=1`, `CLAUDE_CODE_DISABLE_ADAPTIVE_THINKING=1`,
`--thinking disabled`, `--max-thinking-tokens 0`. `--thinking` is a hidden
flag (`enabled`, `adaptive`, `disabled`); the two 4.x models obey it and
the two 5.5 models do not. `claude-sonnet-4-5` is not offered on this
login. The thinking arrives as no `thinking_delta`: it shows only as
`output_tokens_details.thinking_tokens` in the result and as the wait.

### What the answers were worth

A fresh process for each request, three at a time. "Reads" is the form
before the cursor plus the answer, brackets balanced, after the trimming
G4 would do (fence lines dropped, the answer cut at the closer that ends
the form). "Names real" is no head that appears nowhere in scm's or ray's
Scheme or Rust, and no keyword given to a ray verb that neither its record
nor any file in ray gives it; the file's own continuations score 40 of 40
on both, so the checks do not flag what is right. "First line" is the
answer's first line being the file's, blanks apart. Times are from the
start of the PROCESS, median (worst).

| model | signatures | line cap | reads as sent | reads, trimmed | left open | fenced | names real | first line | first token, s | answer done, s |
|---|---|---|---|---|---|---|---|---|---|---|
| Haiku 4.5, no thinking | yes | – | 21 | 30 | 10 | 18 | 27 | 1 | 0.82 (1.08) | 1.90 (4.20) |
| Haiku 4.5, no thinking | no | – | 22 | 29 | 11 | 18 | 25 | 1 | 0.84 (1.12) | 2.14 (5.40) |
| Haiku 4.5, no thinking | yes | 5 | 21 | 30 | 10 | 14 | 27 | 3 | 0.82 (1.09) | 1.59 (3.34) |
| Sonnet 4.6, no thinking | yes | – | 32 | 35 | 5 | 1 | 30 | 7 | 0.96 (1.80) | 2.33 (8.49) |
| **Sonnet 4.6, no thinking** | **yes** | **5** | **34** | **36** | **4** | **0** | **35** | **5** | **0.96 (1.77)** | **1.79 (8.66)** |
| Sonnet 5.5 | yes | – | 34 | 38 | 2 | 0 | 38 | 8 | 2.72 (10.31) | 2.92 (14.86) |
| Sonnet 5.5 | no | – | 36 | 39 | 1 | 1 | 38 | 8 | 3.70 (9.21) | 4.00 (12.29) |
| Sonnet 5.5 | yes | 5 | 34 | 37 | 3 | 2 | 39 | 10 | 2.17 (10.08) | 2.27 (10.43) |
| Haiku 5.5 | yes | – | 34 | 36 | 4 | 4 | 40 | 4 | 4.98 (15.71) | 5.10 (16.11) |

All of 40. edit's shell and ray's scenes differ little: for the bold row,
17 and 19 read, 18 and 17 with real names.

- **Haiku 4.5 is not good enough.** A third of its answers call something
  that does not exist (`%editor-move-to`, `%hide-menu`, `add-tube :smooth`,
  `render :hfov`), nearly half are fenced whatever the prompt says, and it
  writes eight lines where the file has three.
- **Sonnet 4.6 without thinking is the one to build on**: 36 read, 35 call
  only what exists, none fenced, and it is the only arm that is both under
  a second to the first token and right most of the time. Held to five
  lines it invents less (35 against 30) and ends sooner.
- **Sonnet 5.5 and Haiku 5.5 are better still, and too slow**: two to five
  seconds at the median and ten to sixteen at worst, because they think.
- **The signatures as this plan sends them change nothing that was
  measured**: 27 against 25 names real for Haiku 4.5, 38 against 38 for
  Sonnet 5.5. They are the signatures of what is ALREADY written in the
  form, and the names a model invents are the ones not written yet. What
  would help is the names in reach — `:complete` on the prefix being
  typed, or the verbs of the category the form's heads are in — and G4
  should measure that before it sends anything.
- **Nobody matches the file's next line often** (10 of 40 at best). The
  cursors are in finished code, where the next line is one of many right
  ones; this number is a floor, and Kevin's use in G4 is the real one.

### The wait, and how the process is kept

Haiku 4.5 and Sonnet 5.5, five runs each, a throwaway turn first; Sonnet
5.5 answered these without thinking (answers of one to five lines):

| | sent | first token, s | answer done, s |
|---|---|---|---|
| Haiku 4.5, warm | 3k tokens | 0.49–0.52 | 0.86–1.70 |
| Haiku 4.5, warm | 10k tokens | 0.49–0.66 | 0.70–1.85 |
| Sonnet 5.5, warm, not thinking | 3.6k tokens | 0.80–1.16 | 1.17–1.52 |
| Sonnet 5.5, warm, not thinking | 13k tokens | 0.84–1.20 | 1.21–1.69 |
| Sonnet 4.6, spare process (below) | 3k tokens | 0.63–1.68 | 1.52–2.69 |

- **What is sent hardly matters**: 3k or 10k tokens, the first token moves
  by under 0.1 s. What is ASKED FOR does: the answer's length is the
  second half of the wait.
- **A spare process costs nothing at the first request.** Its first turn,
  sent at once: 0.87 s to the first token (0.23 s of it before the model
  is asked). Left idle 3 s or 10 s first: 0.52 s and 0.55 s, the warm
  figure. So the start-up IS paid before the first line on stdin.
- **One process does not drift in time and does not last.** Sixty requests
  down one Haiku 4.5: the first token stayed at 0.52–0.57 s throughout,
  but each request carried every earlier one — 10k tokens by the tenth,
  113k by the sixtieth, a full context at about a hundred — and the
  answers were worse than a fresh process's (23 of 60 read, against 30 of
  40). **So: a spare process, one request each, the next one started as
  the last is used.**
- **An interrupt frees the process in 8 ms** (six runs: `control_response`
  3 ms after the request, the `result` 6–9 ms). The next request's first
  token came at 0.50–0.71 s in five of six, 1.24 s in one. With a spare
  per request the interrupted process is simply dropped.

### The allowance

About 600 requests in two hours, some of them thinking for thousands of
tokens: the CLI's weekly figure read **6% before and 6% after**, and it
reported no five-hour window at all on this login. At API list prices the
lot comes to about $5 (not billed), of which the sixty requests down one
process were $0.69 — the price of its history. A day of use is a few
hundred requests of about 3k tokens; that is below what this could
measure. NOT measured: a day when the agent pane and another Claude
session are busy too.

### What G0 decides

- **A go**, as a "pause and see" feature: the ghost begins about 0.65 s
  after the pause ends and is whole in about 2 s. It is not one that keeps
  up with typing, and nothing on the subscription is.
- **D2: `claude-sonnet-4-6` with `--thinking disabled`, answers held to
  five lines.** The risk is new: it is a model the `sonnet` alias has
  already left, obeying a hidden flag. `*suggest-model*` and its flags
  must be the user's to change, G3's start must say plainly when the
  model is refused ("It may not exist or you may not have access to it"),
  and G3 should time each answer so a model that starts thinking shows as
  a number and not as a feeling.
- **G3 keeps a spare process and uses each once.**
- **G4 measures a different thing to send** (the names in reach) before
  building the signatures of the enclosing form.
- **The trimming is small for this model**: no fences in 40, four answers
  left open, two with a closer too many.

The scripts and every answer are outside the repo, in the session's
scratch directory; they are a harness (`claude` over stream-json with
times at each event), the cursor cutter, and the judge.

## G1 as built (2026-12-02)

`edit/src/widget/editorpane.rs` (the `Ghost` a `Doc` holds, `set_ghost`,
`ghost`, and their part of `act` and `draw`) and two prims in
`edit/src/scm_binding/editor.rs`: `(%editor-set-ghost id text)` and
`(%editor-ghost id)`. Three tests. About 150 lines of Rust and 110 of
tests, as guessed.

**The rows below CAN be opened, and are** — the question this stage was to
answer by reading `draw`. The buffer is cosmic-text's and its layout cannot
hold a row that is not text, but `draw` places every row itself: the rows
below the cursor's are drawn lower by the ghost's further rows, and the
line numbers and the diagnostics' underlines with them. Nothing of the
buffer is painted over, as it would be under a popup. The cost is that the
layout does not know: a mouse press below the opened rows is moved back up
by their height before it is hit-tested, and one ON them goes to the
cursor's row (`Ghost::rows`; the test fails without it, the press landing
two lines low).

What else is not as the stage said:

- **No `ghost` slot in the theme.** The ink is the body ink at 45% over the
  editor's background (`text::blend`), which is right in a light theme and
  a dark one with nothing to set. A slot would have been a field ray's
  modeler must fill (`modeler/src/theme.rs` builds the struct by name), so
  the next `cargo update -p edit` there would not have compiled. If the
  ink wants to be a theme's to choose, that is one field in two repos.
- **A line too long for the pane is broken at its edge** onto further
  opened rows, as the buffer's own lines are wrapped (at the character,
  not the word). It was clipped at first, and the end of a suggestion out
  of sight is a suggestion taken unread.
- **Three things end a ghost, not one.** Any `act`; any discrete change
  (a rename, a refactor) and any load; and a cursor found somewhere other
  than where the ghost was set, at the next draw or read — so a jump that
  is no `act` (`goto_line`, a search) cannot leave one behind, and coming
  back to the place does not bring it back.

Left for G2, which is where they are decided:

- The first row is drawn OVER whatever follows the cursor on its row. With
  the rule "only closing brackets and blanks follow" that hides the
  closers while the ghost shows.
- A ghost that runs past the bottom of the pane is cut off there; nothing
  scrolls to show it. With answers held to five lines it needs the cursor
  in the pane's last five rows.
- The ghost is drawn in the mono face a cell at a time, so a character
  wider than a cell (CJK, an emoji) overlaps its neighbour.

**Run:** `cargo test` 766 passed, 0 failed (edit 196, three of them new);
`cargo clippy --all-targets` clean. **Looked at:** stills from the film
mode (`EDIT_FILM_PORT`, `%screenshot-raw`) of a one-line and a four-line
ghost in `:one-dark` and `:nano-light`, in a pane narrow enough to break
the longest line. They are not in the repo. **Not run:** the other gates
(conformance, the fuzzer, the benchmarks, scm-llvm, Emacs, the soak) —
nothing outside `edit/` changed; ray's modeler, which gets this at its
next `cargo update -p edit`.

## G2 as built (2026-12-02)

`edit/scm/28-suggest.scm` (in `SHELL` and `EMBEDDED`): the mode and
`(suggest-mode)`, when a suggestion is asked for, `(suggest-answer key
text)`, typing through, the keys. Four forward hooks in
`edit/scm/09-complete.scm` on the typing path, TAB and C-g. The
standalone's part in `edit/scm/host/standalone.scm` (the file the state is
kept in, the menu entry) and `edit/src/app.rs` (the mark on the strip).
About 200 lines of Scheme and 90 of Rust; two tests, 190 lines.

**With no source there is nothing to ask, and it says so.** G3 supplies
`*suggest-source*`. Until then M-i answers "suggestions on — but nothing
is there to ask yet", which is the truth of this stage in use.

**The source's shape.** A procedure of an operation: `(source :ask
REQUEST)`, `(source :cancel)`, `(source :stop)`. REQUEST is an alist —
`:key :file :language :before :after`, the text either side of the cursor
WHOLE: what is sent of it is the source's to bound. It answers when it
likes with `(suggest-answer KEY TEXT)`; an answer to anything but the
request last asked is dropped, so a source need not be exact about
`:cancel`.

What is not as the stage said:

- **The shell asks at once; the pause is the source's.** "The pause" was
  always G3's, in Rust, since the shell has no clock. So in G2 every
  qualifying insert or backspace is an `:ask`, each cancelling the last,
  and G3's source is what waits before it sends.
- **"Where the cursor still is" is the pane's count of acts, not a count
  the shell keeps.** `(%editor-acts id)` — every `%editor-act` and every
  Escape adds one. A request's key is the buffer, the cursor's offset and
  that count, and its answer shows only where all three hold. So a
  movement, a click, a drag or any key since makes the answer one for
  somewhere else, including there-and-back, which an offset alone would
  let through. Two of the plan's rules need no test of their own for it:
  "no selection" (an insert leaves none, and making one is an act) and
  "the last thing was an insert or a backspace" (anything else is an act).
- **Typing through needs the buffer to have taken exactly what was
  typed.** With bracket pairing on, typing `(` puts `()`; the ghost's `(`
  matched and its rest would have shown before a `)` it did not expect.
  Where the buffer grew by more or less than the typed text, the ghost
  goes and a new request is made.
- **A vi command is not an insert.** The rule is asked BEFORE the act: `A`
  or `i` typed in normal mode leaves the pane in insert mode at a line's
  end, and asked after, that looked like typing.
- **Escape is told in Rust.** With the editor typing, the standalone's
  Escape never reaches the shell's handler list (`Session::escape` returns
  first), so it calls `(suggest-dismiss)` on its way, and
  `editorpane::vi_escape` drops the ghost and counts as an act. One press
  still leaves vi's insert mode.
- **What follows the cursor is drawn after the ghost** — the first of
  G1's three left-overs, closed here because bracket pairing makes it the
  ordinary case: `(add-cuboid :size […]|)`. The closer is shown where
  taking the ghost would put it, at the end of the ghost's last row, and
  the caret is drawn over the ghost's first pixel.
- **The mark is a fifth icon on the standalone's strip** (a cursor and
  three dots; lit when on, a click flips it, its tip names M-i), and the
  state is filed in `~/.config/edit/suggest.scm` as the list of projects
  it is on in. A project is what the agent takes it to be: the buffer's
  git checkout, else its directory. **The modeler gets the shell, the key
  and the menu-less mode, and neither the mark nor the file** — its strip
  and its config are its own (D5).

Still left from G1: a ghost past the bottom of the pane is cut off, and a
character wider than a cell overlaps its neighbour.

**Run:** `cargo test` 768 passed, 0 failed (edit 198: the shell test and
one for the closer drawn after the ghost are new); `cargo clippy
--all-targets` clean. **Looked at:** stills from the film mode, of the
mode going on, a one-line and a three-line suggestion before a closing
bracket, three characters typed through, and one taken. **Not run:** the
other gates (nothing outside `edit/` changed). **Not tried:** a real
window — the tests and the stills drive `on-key` and `on-text`, so a real
key event, and a real click on the strip's mark (`bin/edit.rs`), have not
been pressed by anyone.

## G3 as built (2026-12-02)

`edit/src/suggest.rs` (the suggester: its processes, the pause, the queue
and the wake) and four prims in `edit/src/scm_binding/suggest.rs`:
`%suggest-request`, `%suggest-poll`, `%suggest-cancel`, `%suggest-stop`.
The `claude` source, `suggest-claude`, at the end of
`edit/scm/28-suggest.scm`, with its settings; the standalone makes it the
source (`host/standalone.scm`). About 250 lines of Rust and 110 of Scheme;
six tests against a stand-in `claude`, 200 lines. The agent's `Shared` is
not touched: `subscription_only` became `pub(crate)` and nothing else of
`agent.rs` changed.

**How a request goes.** `(%suggest-request prompt profile)` returns an id
at once. It ends whatever was being answered, makes sure a spare process
is started — so its start-up overlaps the pause — and a thread sleeps
`delay` (300 ms). If no newer request was made meanwhile it takes the
spare, starts the next one, writes the one line and reads to the `result`.
The answer is queued with how long it took and how many tokens the model
thought with, the host is woken, and `(suggest-poll)` on `*wake-hooks*`
hands it to `suggest-answer`. Then the process is ended: one request each.

**Tried against the real `claude`** (the standalone in film mode, Sonnet
4.6, `--thinking disabled`, ray's `examples/lighting/sun.scm`, text typed
at 60 ms a key, three runs): a one-line answer showed **1.4 s** after the
last key and a three-line one **2.8–3.0 s** after, the pause included
(the answers themselves took 1.1–1.2 s and 2.7–2.8 s). No answer thought.
After `(suggest-mode #f)` no `claude` of the suggester's was left running.

What is not as the stage said:

- **A stale request is ended by killing its process, not by an
  interrupt.** With a process for each request there is nothing in it to
  keep, so the interrupt G0 timed (8 ms) is not used.
- **What cannot be asked puts the mode off, with the reason**: no `claude`
  on the PATH, a process that dies, and the CLI's "It may not exist or you
  may not have access to it" — which arrives as an ordinary successful
  result, so it is matched by its words. Said once ("suggestions off —
  …") and not at every key.
- **`(suggest-status)`** echoes the model, how many answers there have
  been, the middle and the worst time, and how many thought first — the
  number G0 asked for, so a model that starts thinking shows.
- **The settings are variables in `28-suggest.scm`**: `*suggest-model*`,
  `*suggest-model-args*`, `*suggest-delay*`, `*suggest-lines*`,
  `*suggest-send-before*` / `-after*` (6,000 and 1,200 characters, as G0),
  `*suggest-system*`, `*suggest-bin*`. An `init.scm` sets them.
- **Only the standalone has a source.** `suggest-claude` is in the shared
  shell, and the prims are installed in both hosts, but the modeler does
  not set `*suggest-source*` (D5).
- **A spare is one more `claude` in memory** while the mode is on and
  something has been typed: one waiting, and one more while an answer is
  being written. Off, or the window closed, and there are none.

**Two faults of G1's, found by using it and fixed here:**

- **A ghost at the bottom of the pane is now all in it.** Typing at the
  end of a file is typing on the pane's last row, and the first real
  answer was drawn below the mode line. The buffer cannot be scrolled past
  its own end, so `draw` raises the whole text by the rows the ghost needs
  (never past the cursor's row), and a press is mapped back through it.
- **The cursor's own row was drawn as one of the rows below it** when the
  window's scale put its top a fraction of a pixel under where the cursor
  is said to be (0.6 px at a scale of 1.5): its text was lowered with the
  rest and painted over. G1's stills at 1.5 missed it by luck. No test
  runs at a fractional scale; the fix was seen in a film-mode still.

**What the real answers showed, for G4:**

- **A missing blank.** After `…-1.4]` the model answered `:material
  timber …`, and TAB made `-1.4]:material`. Where the character before
  the cursor and the answer's first would run two tokens together, a blank
  is owed.
- **An answer cut off short**: three long lines ending inside
  `(number->string x`, the same in three runs — the five-line cap, or the
  model's own stop. The bracket check is what catches it.
- The indentation of the second and third lines was the model's (four
  blanks where the form wants two).

**Run:** `cargo test` 775 passed, 0 failed (edit 205; seven new: five in
`suggest.rs`, the shell against the stand-in, and the ghost at the pane's
bottom); `cargo clippy --all-targets` clean. **Not run:** the other gates
(nothing outside `edit/` changed). **Not tried:** a real window and real
keys — the trial above drove `on-text` in film mode — and a day's use.

### The first suggestion taken did not run (2026-12-02, the same evening)

Kevin, having typed `(define (fib n)` and `(let`: "it filled in the rest
of the code … and then I pressed tab but the code inserted was in single
quotes '….' so it didn't run until I edited the code and removed the
quotes. bug". Repeated in film mode with the same text: **three answers in
four came between single backticks** — `` ` loop ((i 0) …))))` `` — which
the reader takes for a quasiquote, and all four closed the two brackets
the buffer already had after the cursor.

So the part of G4's trimming that decides whether a suggestion RUNS is
done now, in `suggest-answer`, for any source (`suggest-trim`,
`28-suggest.scm`): a fence's lines go; a backtick at each end goes; and
closing brackets at the answer's end beyond what it may close — the open
brackets of the form at the cursor, less the closers that follow the
cursor on its line — are cut. The prompt also says the reply is put in the
file as it is. The same request, four more times: four clean answers, each
closing exactly its own three brackets.

Still G4's: an answer left OPEN (not shown, or completed), the blank owed
before an answer, the editor's indentation, and the read check on the
result.

**Run:** `cargo test` 776 passed (one new: the trim, on the answer as it
came); `cargo clippy --all-targets` clean.

## G4, the shaping, as built (2026-12-02)

`suggest::shape` in `edit/src/suggest.rs`, reached through
`(%suggest-shape language text before after)`, which `suggest-trim` in
`28-suggest.scm` now is — the Scheme scanner written that evening for the
backticks is gone, its three rules among these. `(%suggest-log path
line)`. A section in [agent.md](agent.md). About 170 lines of Rust; four
tests of the rules in `suggest.rs` and one through the shell, on answers
as the real `claude` gave them.

What is done to an answer before it shows, in order:

1. **Its wrapping goes**: a fence's lines, and a backtick at each end.
2. **It ends at the first closing bracket that is not its to write** —
   past the form's open brackets less the closers that follow the cursor —
   and at the closer that ends the top-level form, if it wrote that: a
   second form after it is cut.
3. **What it opened and did not close, it does not start.** An answer cut
   short (a bracket left open, a string never ended) is cut back to before
   its outermost unclosed bracket, so what shows is whole forms. **Nothing
   is closed for it**: completing one with closers the model did not write
   would show code nobody wrote. All of it inside one unclosed bracket
   shows nothing.
4. **A blank goes before it** after a closing bracket or a string, and
   before an opening bracket or a keyword that follows a symbol
   (`add-cuboid:size` reads as one symbol). A symbol after a symbol is
   left: it may be the rest of the word, and only the model knows — the
   prompt now asks it to begin with a blank after a finished word.
5. **Its lines are indented by `Language::indent`**, each after the first,
   on the text as it would be with the answer in it; a line that starts
   inside a string keeps its own blanks.
6. **In scm's Scheme, the reader reads the form with the answer in it**
   (`read_check`, the reader a send meets), and one it refuses is not
   shown. Left open is not refused: a form being typed is open.

Other languages get the first only.

**Against the real `claude`** (film mode, as G3): the `fib` request three
times — each answer shown unwrapped, without the two closers the buffer
had, and indented from the `(let` it follows; TAB left a form that reads.
The `sun.scm` requests: the blank before `:material` is there; the
three-line answer that stopped inside `(number->string x` showed its one
whole line.

**What the log holds**, for the two days' use that are this stage's gate:
`~/.config/edit/suggest-log.txt`, a line for each answer (`answer 1158 ms
0 thinking`), each one shown (`shown 3 lines`, or `nothing-fit`) and each
one taken, with the time. `(suggest-status)` says the same for the
session. The pause-to-ghost time is the answer's time plus
`*suggest-delay*`.

**Not done of G4:**

- **What to send besides the text.** G0 found the signatures of the
  enclosing form change nothing; the names in reach are the thing to try,
  and it is a measurement before it is code. Nothing is sent but the text
  round the cursor.
- **Kevin's use**: a day in `edit/scm/*.scm` and a day in a ray scene.
- A symbol after a symbol still has no blank unless the model writes one.

**Run:** `cargo test` 780 passed, 0 failed (edit 210); `cargo clippy
--all-targets` clean. **Not run:** the other gates (nothing outside
`edit/` changed).

## G6, Common Lisp, as built (2026-12-02)

Kevin, the evening G4's shaping was pushed: "what would be required to
make it work with sbcl and rust?", then "ok, do lisp first" — ahead of G5,
which wants his days of use first, and of Rust, which wants G5's.

`"lisp"` is in `*suggest-languages*`. What it took beyond that line:

- **`shape` reads Common Lisp's brackets**: `|a (b|` is one symbol,
  brackets and all, and a block comment nests (that for the Schemes too).
- **A colon after a symbol is a package's**, so the blank the Schemes get
  before a keyword there is not put: `alexandria` + `:when-let` stays one
  symbol. After a closing bracket a keyword still gets its blank.
- **The indentation is Common Lisp's** with nothing done for it:
  `Language::indent` is `lisp.rs`'s, which knows a `defun`'s body from a
  call's arguments.
- **What a request says of its language** is a note in the REQUEST
  (`*suggest-language-notes*`), not the system prompt: a process is
  started with its system prompt, and a spare started for a Scheme buffer
  answers for the Lisp one beside it. "Use only what the file shows to
  exist" was right for ray's Scheme and wrong for a language with a
  standard, and is now Scheme's note.
- **No reader is asked.** scm's reader is not Common Lisp's; a running
  SBCL could be, as Guile is for its buffers (`15-guile.scm`), and that is
  not built. Brackets, strings and symbols are what is checked.

**Measured through the editor, against the real `claude`**: twenty
cursors cut as G0's were, one each in twenty of Kevin's files
(`raylisp/src`, `cl-gpu`, `lisp/globe`), the standalone in film mode,
`(suggest-ask)` at each, the ghost taken with TAB.

| | of 20 |
|---|---|
| a suggestion showed | 20 |
| it closed the form at the cursor | 18 (the other two ended on whole forms with the outer one still open) |
| its first line was the file's | 5 |
| shaping changed the answer | 12 — nine in indentation alone, three cut (closers and forms past the end; one answer cut short) |
| `indent-defun` over the form, once taken, changed nothing | 20 |
| wrapped in backticks or a fence | 0 |
| the answer's time | 2.2 s in the middle, 8.4 s at worst |

- **The worst was not thinking: it was length.** That answer was 25 lines,
  asked for "at most 5". The cap is a request, and a long answer is slow
  in proportion. What would bound it is reading the answer as it is
  written (`--include-partial-messages`, which the agent's process
  already uses) and ending the process at the cap; that is not built.
- Shaping matters more here than in Scheme: 12 of 20 answers were not
  shown as they came, and the nine re-indented are the ones Kevin asked
  about before any of this was built.

**Run:** `cargo test` 781 passed, 0 failed (one new: Common Lisp's
shaping; the shell test asks in a `.lisp` buffer); `cargo clippy
--all-targets` clean. **Not run:** the other gates. **Not tried:** a
buffer with a running SBCL behind it — the suggestion does not use one.

### An answer that runs on is stopped (2026-12-02)

Kevin, of the 25-line answer above: "what is line-cap stop", then "build
the line-cap stop". The suggester's process now runs with
`--include-partial-messages` and `ask` reads the answer as it is written;
at `stop` lines (a profile key; `*suggest-stop-lines*`, 10) it ends the
process and queues those lines, marked stopped. Blank lines the answer
starts with, and a fence's first line, are not counted.

**Ten, not the five that is asked for.** What shows is whole forms: a
form of six lines stopped at five would show nothing, where read to its
end it shows whole. Twice the cap keeps those and still bounds the wait.
It is one variable; 0 reads every answer to its end, as before.

The twenty Lisp cursors again: the 25-line answer came in **2.6 s, not
8.4**, stopped at ten lines, of which one whole form showed. Everything
else in the table above was the same to the count. The worst of that run
was 5.9 s for an answer of five lines that had taken 2.3 s the run
before — the service's own variance, which a stop does nothing for.

The log line of a stopped answer ends `stopped`, and `(suggest-status)`
counts them. Its thinking is not known: the count comes with the result,
which a stopped answer never reaches.

**Run:** `cargo test` 782 passed (one new: a stand-in that writes forty
lines at 50 ms each is stopped at five in under 1.5 s); `cargo clippy
--all-targets` clean. Once, with every test running at once,
`pipe::tests::requests_are_answered_in_order_each_with_its_own_output`
timed out; alone, and in the two full runs after, it passed. It does not
touch the suggester.

## G5 as built (2026-12-02)

Kevin: "lets do G5 first" — ahead of Rust, and ahead of his days of use,
which this plan had meant to wait for. So both halves are built to be
JUDGED by that use, each with its setting and its line in the log, and
neither is a decision taken.

**Part of a suggestion.** `M-right` takes its next word and `M-down` its
next line; the rest stays showing, and TAB still takes all of it
(`suggest-take-word`, `suggest-take-line`, `28-suggest.scm`). Each is one
undo step. A word is the blanks before it, any opening brackets and quote
marks, and the token; a run of closing brackets is a word of its own. A
line starts with the newline the ghost starts with. With no suggestion
showing the keys do nothing, as they did before — neither was bound.

**A name nothing defines.** The editor already judges a Scheme buffer for
that as you type (E8, `22-warnings.scm`): against the image its sends go
to, the file, the files beside it and the index. A suggestion is now
judged the same way, as the buffer would be with it taken
(`(%warn-undefined path before text after)`, `warn.rs`), and
`*suggest-undefined*` says what is done with one that calls such a name:

| | |
|---|---|
| `:note` (the default) | shown, and the echo area says "suggestion: nothing here defines NAME, …" |
| `:drop` | not shown |
| `:show` | shown, nothing said |

`:note` and not `:drop` because the number that would justify dropping
does not exist yet: G0's "a third of answers" was another model's, by
another measure. The log now carries it — `shown 3 lines 1 undefined`,
`undefined-dropped 1` — so the days of use produce it.

A buffer judged against no image — sends with nowhere to go yet — has
nothing said of its suggestions: nothing is known, which is not the same
as nothing being wrong. Common Lisp buffers are not judged at all; E8 is
Scheme's.

Not done: the names are said, not MARKED in the ghost — the ghost is one
ink, and a second for part of a row is the pane's to grow.

**Run:** `cargo test` 783 passed, 0 failed (one new, through the shell:
words, lines, undo, and the three settings); `cargo clippy --all-targets`
clean. **Not run:** the other gates. **Not tried:** real `M-right` and
`M-down` key presses in a window — the tests send the keys by name, and
macOS may give Option-arrow to something else first.

### A help page (2026-12-02)

Kevin: "please include some instructions on how to use all the features
of the suggester", then "yes, add it to the help pages". `C-h s` and `M-x
suggest-help` open a page (`suggest-help-markdown`, the end of
`28-suggest.scm`), and vi's `:help` has it between vi's own keys and the
key bindings, through a list any later file can add to (`*help-pages*`,
`06-help.scm`). The page is written from what IS: each command's key is
looked up, each setting is shown with its present value, and it says
whether the mode is on here. Turning the mode on now ends "C-h s is the
help". `C-h b` listed the three keys already, since they are bound by
name.

**Run:** `cargo test` 784 passed (one new: the page says the keys and
settings, and follows a rebinding and a changed setting); `cargo clippy
--all-targets` clean. **Looked at:** a film-mode still of the page.

### G7, and a model taught ray: talked through, and put off (2026-12-02)

Kevin asked what G7 would be ("how would we build a local model? … for
ray?") and proposed more: go on using Claude to build scenes, and train a
local model alongside on those and on ray's examples, its weights adjusted
as the work goes on. Then: "I'm going to put this idea off because it
takes me further away from my graphics interests". Nothing is built. What
was concluded, for whoever picks it up:

- **G7 does not build a model.** It runs an open fill-in-the-middle code
  model on the machine (Ollama, llama.cpp's server, MLX) and adds a second
  source, `suggest-local`, beside `suggest-claude`. About two days with a
  G0-style measurement. The gain is the wait — a few hundred ms is
  plausible on Apple silicon, and unmeasured — and privacy; the loss is
  quality on ray's Scheme, which no model has seen.
- **Scheme is in the training data, thinly**: standard Scheme and Racket,
  far less than the mainstream languages; ray's verbs, scm's extensions
  and the editor's shell not at all. Brackets are where any model is
  weakest, which is why the editor counts them.
- **Teaching a model ray is fine-tuning** — a LoRA on an open coder model,
  hours on a Mac — and the corpus (a few hundred files) is thin today and
  grows with use.
- **Retrain in batches, not continuously.** Weights nudged after every
  operation drift and forget, and no one can say which nudge did it.
  Collect as the work goes; every week or so retrain the adapter from the
  BASE model on the whole corpus; test it against the last on cursors it
  never trained on (G0's method); switch only if it is better.
- **Train on what was kept, not on what the model said**: the scenes as
  committed, the git history of how each grew, and suggestions taken after
  shaping. A raw answer is wrong in small ways (the backticks, the
  closers).
- **Fine-tuning does not replace the names in reach.** A tuned model
  knows the verbs as of its last run; signatures sent with the request are
  current. The two go together.
- **Read Anthropic's terms first.** They restrict using Claude's output to
  train other models; how that falls on a personal model that completes
  one's own scene language was not checked. Committed files are the
  cleaner footing, and scenes Claude helped write sit between.
- **Not there yet:** the log keeps no text of a suggestion (on purpose),
  so taken suggestions are not collected; no held-out test set; no
  training pipeline; and G7 itself.

The order that was sketched: Kevin's use of what there is; G7 with a
model as it comes, measured; the names in reach; the terms; one fine-tune
by hand, measured, before any loop is automated.

## G6, Rust, as built (2026-12-03)

Kevin: "do rust support for code suggestor". `"rust"` is in
`*suggest-languages*`, and what it took is `shape_rust` in
`edit/src/suggest.rs`, a prompt of Rust's own, and `pieces` in
`edit/src/language/rust.rs` (the lexer's tokens by byte offset).

**The rules are the Lisps' in what they are for, and count differently**,
because a Rust buffer is not one form at a time:

- **The buffer's closers are counted over the whole text, not the
  cursor's line.** Bracket pairing puts a block's `}` LINES below the
  cursor, which in Lisp is the rare case and in Rust the ordinary one. An
  answer may close what is open at the cursor less what the text below
  closes; at the first closer past that it ends. Where it closes
  everything that was open — the item is done — it ends with that line
  (`];` keeps its `;`).
- **One cut short is cut back to a LINE that ends a statement** — a `;`,
  a `,`, a block's `}` — with everything it opened closed. Cut at the
  bracket, as a Lisp answer is, it would end `if x`. Nothing is closed
  for it, and one that is all inside a block it never closes shows
  nothing.
- **The answer is read where it would go**: the lexer reads the text
  before the cursor and the answer together, so after `// the first (`
  the answer's first line is a comment's and its `)` is no bracket. (The
  Lisps' scanner reads the answer alone; a `;` comment there has the same
  gap, unfixed.)
- **One blank is owed**: before a `{` that would touch a name, a `)` or a
  `>`. Nothing else — `v` and `.len()` are meant to touch.
- **The indentation is `Language::indent`**, rustfmt's block style
  (`rust.rs`), as Enter's is.
- **Nothing reads it.** The compiler is not in the editor, and
  rust-analyzer is not asked: brackets, strings and comments are what is
  checked. Nor is a name judged — E8 is Scheme's.

**The prompt is Rust's own** (`*suggest-systems*`, by language; the
Lisps' `*suggest-system*` is as it was, to the byte). Its last line says
how far to go, and "to the end of the top-level form" is a whole `fn`
here: Rust's says the statement, or the block just opened if it is short.
This goes back on part of what the Lisp half decided — a system prompt is
a process's, so a spare started for a Lisp buffer is ended and another
started at the first request after moving to a Rust one. That is one
start-up, mostly inside the pause, each time the two are moved between.
The language's note in the request is there as before.

**Nothing is sent in place of signatures.** The stage said a language
server's hover; G0 found the signatures of what is already written change
nothing, and nothing has measured otherwise since.

**Measured through the editor, against the real `claude`**, as the Lisp
half was: twenty cursors, one each in twenty of Kevin's files (`ray/src`,
`scm/edit/src`, `scm/scm/src`), cut by a seeded script, the standalone in
film mode, `(suggest-ask)` at each, the ghost taken with TAB. Eight at a
line's end with the blocks' closers on the lines below (as pairing leaves
them), six at a line's end with nothing of the item below, six after
`let … = `. "Parses" is `rustfmt` taking the file with the suggestion in
it. One run; a count is good to a few.

| | of 20 |
|---|---|
| a suggestion showed | 20 |
| the file parses with it taken | 15 outright; 4 more once the blocks the cursor was in are closed (all four among the six cut with nothing below, where they are open before the answer too); 1 does not |
| its first line was the file's | 7 |
| shown as it came | 11 |
| shaping cut it | 7 — closers the buffer had (5), an answer stopped for length and cut back to a statement's end (2) |
| shaping changed its indentation alone | 2 |
| it ran to the ten-line stop | 5 |
| wrapped in backticks or a fence | 0 |
| the answer's time | 1.6 s in the middle, 2.5 s at worst |

- **The one that does not parse is the model's, and shaping made it
  short, not right**: at `link_construction(…, |ks| {` it answered with
  the next function's arguments (`reverse, name, material, "sweep")?;`),
  the same in both runs. Its `)` was cut and the rest shown. Nothing
  short of a parser would tell that from `, c)` after an argument.
- **"At most 5 lines" is obeyed less than in Lisp**: five of twenty ran
  to the stop, and "stop there" did not stop four from writing on past
  the block. The cutting is what makes those usable; a firmer prompt was
  not tried.
- **The indenter was taught something by this.** In the first run it
  moved a method chain inside a call's brackets out of line where the
  model had it right. `Rust::indent` now steps such a chain in
  (`rust_corpus`: TAB keeps 99.5% of ray's 52,606 lines, from 99.3%, and
  99.7% of edit's, from 99.4%). Of the two re-indented in the second run
  one was put right (the model's lines were four columns out) and one
  wrong: the line after a macro's `$( … )*` is stepped in as if the `*`
  carried an expression on. Fixed the same day (Kevin: "fix both"):
  `Rust::indent` knows a repetition's `)` by the `$(` it closes, and its
  `*`, `+` or `?` — a separator before it or not — carries nothing on.
  edit's own misses went from 37 lines to 35; ray's count did not move.
- **A `.rs` file that mentions a Guile form opened as Guile**
  (`scm_binding.rs`, cursor 15 of the first run, where nothing was asked):
  `guile-text?` now leaves a file named for another language alone.

Not done: anything from rust-analyzer; a name nothing defines; `;` or `,`
after the cursor still counts as "text follows" and nothing is asked.

**Run:** `cargo test` 786 passed, 0 failed (two new — Rust's shaping, the
lexer's pieces — and the shell test asks in a `.rs` buffer); `cargo
clippy --all-targets` clean. **Not run:** the other gates (nothing
outside `edit/` changed). **Not tried:** a real window, and a day's use —
the stage's own exit criterion, "a day in `edit/src`", is Kevin's.

### `*scratch*` is asked in too (2026-12-03)

Kevin, the same day: "not getting suggestions in the *scratch* buffer
(scm)". "The buffer has a file" was the rule ("When it asks"), there to
keep the mode out of the editor's own fileless buffers, and it kept it
out of the one fileless buffer that is written in. A buffer named
`*scratch*` (or `*scratch*<2>`) is now one the mode applies to; its
request gives that name where the file's would be. **Its project is where
the editor was started** — `agent-project-dir`'s answer for a buffer
with no file — so the mode is on in `*scratch*` when it is on THERE, and
M-i in `*scratch*` turns it on there. A name nothing defines is not said
of it: that judging goes by the file's path.

**Run:** `cargo test` 786 passed (the shell test asks in `*scratch*`);
`cargo clippy --all-targets` clean. **Not tried:** a real window.

### Enter asks (2026-12-03)

Kevin: "it's not taking whole thing". TAB on a one-line and on a
four-line suggestion, through the film mode's keys with vi off and in
vi's insert mode, took all of each: what he saw was NOT repeated. What
was found on the way is another fault. **Enter was no part of the typing
path**: it neither asked on the new line nor told the source that the
line above was out of date, so `(define (f x)` and Enter at once showed
nothing — the answer came for the line above and was dropped unsaid.
His log has it: answers with no `shown` or `nothing-fit` after them.
Enter now goes round the same two hooks an insert does (09-complete).
A suggestion that begins with the newline is not typed through by Enter:
it goes, and the new line is asked for.

**Run:** `cargo test` 786 passed (the shell test presses Enter); `cargo
clippy --all-targets` clean. Against the real `claude`: `(define
(sum-squares xs)`, Enter — the body showed on the new line and TAB took
it whole.

### The mark is a button that says so (2026-12-03)

Kevin asked for "a toggle button (at bottom of editor) … near agent
panel" — which G2's mark was, a fifth 15-pixel icon beside the agent's,
dim when off, and he had not seen it — then: "make the suggest toggle
button more obvious". It is now a button after the icons, a little apart
and a little taller, with its state in words: "suggest on" filled in the
accent, "suggest off" outlined. As wide either way, so nothing beside it
moves when it is pressed. A click, its tip and `%film-icon "suggest"` are
as they were (`app.rs`, `draw_icons`).

**Run:** `cargo test` 786 passed; `cargo clippy --all-targets` clean.
Once, in a run before, `suggest::tests::an_answer_that_runs_on_is_stopped_at_its_lines`
took 1.57 s against its 1.5 with every test running at once; it passed in
the two runs after. **Looked at:** film-mode stills, on and off, at scales 1 and 2. **Not
tried:** a real click in a window; a light theme.

### All of one taken, the cursor goes past the closers (2026-12-03)

Kevin's "it's not taking whole thing", once he gave the steps: `(define
(add-one n)`, Return, the suggestion `(+ n 1)`, TAB — and "cursor is
between the '))', so if I hit return, the expression breaks into two
lines". The suggestion was all taken; the cursor was left where it ended,
before the `)` pairing had put there, which is the closer the shaping had
cut from the answer. So with ALL of a suggestion taken (TAB, or the last
word or line of one) the cursor now goes past the closing brackets, and
the blanks among them, that follow it on its line
(`*suggest-pass-closers*`; #f for where the suggestion ends). It is by
what follows, not by what the model wrote: the prompt asks it not to
write those closers, and an answer that obeyed would have left the cursor
inside all the same. The cost is the case of going on inside the form
after a suggestion: one `left`.

**Run:** `cargo test` 786 passed (the shell test: TAB, Return, and the
form is whole; the setting off; a blank among the closers); `cargo clippy
--all-targets` clean. Against the real `claude`, Kevin's steps in
`*scratch*`: TAB, Return, `x` left `(define (add-one n)\n  (+ n 1))\nx`.

### A panic met on the way: typing over a selection in an empty buffer (2026-12-03)

Not the suggester's, and found while Kevin tried it in a fresh
`*scratch*`: "when editor exits I get these panic messages" — the panic
WAS the exit. A buffer never given text has no lines; a double-click or a
drag in it leaves a selection; the next character typed in vi's insert
mode has cosmic-text delete that selection by indexing the lines
(`editor.rs:258`, through `vi_feed`). His backtrace named the path, and
then it was repeated in film mode (`i`, a drag, a character; `V` `c`).
It is the third of its kind (Copy, 2026-11-13; an insert, 2026-11-17),
each guarded where it was met. Now `editorpane::act` gives a buffer with
no lines its one empty line before anything is done to it, so no act
meets one.

**Run:** `cargo test` 787 passed (one new, which fails with the guard
taken out); `cargo clippy --all-targets` clean; the film-mode steps that
panicked no longer do.

### The keyboard at start, and a wait that was not found (2026-12-03)

Kevin, of the standalone and not of the suggester: "when I bring up edit.
I have to click in editing pain to get focus and when I type 'i' to
insert in vi mode, there is a long delay before the line number is
printed and the first character accepted; very bad". He left before it
could be asked about: "pls fix and push unattended".

- **The keyboard.** The pane that types at start IS the editor (film
  mode, with no file, a file, a directory). What was missing is the
  window's: nothing asked for it. `resumed` now calls `focus_window()`.
  **Not shown to be his fault's cure**: started from this session the
  window came up frontmost with and without the call, so the case he has
  — a terminal that keeps the keyboard — was not repeated here.
- **The wait was not repeated**, so nothing is known to be fixed. Real
  keys (System Events) to the real window, started in `/tmp` and in the
  home directory, with the mode on: `i` handled in 0.1 ms and drawn in 7,
  the first character in 1 ms, each about 0.2 s after it was sent, which
  is the sender's own time. Film mode: the same. One guess fits both his
  symptoms — the click that gives the window the keyboard also makes
  macOS bring the program forward, and keys typed meanwhile are held —
  and then asking for the keyboard at start moves that to the start.
  It is a guess.
- **`EDIT_TRACE=1`** is how to settle it: a line on stderr for each event
  and each wake, with when it came and how long it took (`bin/edit.rs`).
  A wait of ours is a long line; one before the key reached us is a gap
  before a short one.

**Run:** `cargo test` 787 passed; `cargo clippy --all-targets` clean.

Kevin, later that day, with the build that has the call: "ok seems to be
fixed now". That is his report of both — the click and the wait — and it
is all that is known: neither was repeated here before or after, so which
of the two the call cured, or whether something else changed, is not
shown. `EDIT_TRACE=1` is still the way to tell if it comes back.

**Which pane has the keyboard stays a click** (Kevin, asked whether it
goes by the pointer: "ok, keep click-to-focus"). A pane under the pointer
that takes the keys was weighed and not built: the pointer rests where it
was left, and a suggestion or a key would go to a pane nobody chose.

### Where it stands at the end of 2026-12-03

Everything above is pushed: this repository at `86038a9`, the last of the
day's commits (the indenter's rule for a macro's repetition).

**ray's pin is moved to it** (ray `4d671fc0`: `edit`, `schemers`,
`scm-llvm` and `scm-text` at scm `86038a9`), so a modeler built from a
clone has all of the day's work — Rust, `*scratch*`, Enter, the cursor
past the closers, the button, the guard on an empty buffer. It was at
`554c756`, without G5. ray's test that the modeler hosts the suggester
asked for the exact list of languages and was changed to ask that
"scheme" is among them, so a language added here does not fail it there.

ray's gate for that commit, as it went, which is not as it should:

- `cargo test` passed on the third run (ray 1,244, modeler 241). The two
  before each failed one test that is not the editor's: another session's
  uncommitted `src/api/masonry_cache.rs`, then
  `the_census_catches_what_it_claims_to` (a session file the test binary
  shares; ray mended it the same day, `9b98cbd9`).
- `cargo test --features oidn,particles` passed (1,324, 241).
- The UI harness was 119 of 120 twice, a different test each time
  (`test_render_film` timed out; `test_load_bar` failed one check), each
  passing in the other run or alone. **It was pushed on that**, on Kevin's
  "and push", and said so to him.
- **120 of 120 in one run at 23:09 that night**, headless, against ray
  `73e6ebf1` — the pin under other sessions' later commits, and a release
  modeler built at 22:49 with no source newer than it. Which features
  that binary was built with was not looked at.

Still not done, of all the stages: what to send besides the text (G4's
measurement, and Kevin's log, which is its gate — not read today); a
suggestion tried by hand in a real modeler window; G7. Of Rust: anything
from rust-analyzer; a `;` or `,` after the cursor still counts as text
following, and nothing is asked.

## Decisions for Kevin

D1, D3, D4 and D5 are TAKEN as recommended (Kevin, 2026-12-02: "I agree
with the recommendations on D1-D5"). D2 was taken as recommended too, and
G0 then showed that `haiku` cannot be it: see D2.

- **D1 — which source first.** `claude` on the subscription (no credential,
  no install, about a second), the Claude API with a key (the editor would
  hold or read a credential, which agent.md says it never does, and needs
  an HTTP client), or a local model (fast, private, a model to install and
  keep). *Recommended: `claude` first, behind `*suggest-source*`, and G0
  decides whether it is worth going past G2 with it.*
- **D2 — which model.** The suggester's own setting, not the pane's
  `/model` (which defaults to `opus`). *Recommended: `haiku`, changed only
  by measurement.* **Changed by measurement, 2026-12-02:
  `claude-sonnet-4-6 --thinking disabled`.** Kevin asked "is haiku
  sufficient enough to generate assist on scheme code?" — Haiku 5.5 is
  good and takes 3–16 s; Haiku 4.5 without thinking is fast and invents a
  name in a third of its answers.
- **D3 — on or off at start.** That it can be turned on and off is
  DECIDED (Kevin, 2026-12-02: "toggle-able"; "The toggle" above). What is
  left is where it starts. It sends the text round the cursor to Anthropic
  on every pause, unasked, and spends the subscription's allowance doing
  it; the agent pane does neither until you press Return. *Recommended:
  off the first time in a project, and after that as you left it.*
- **D4 — TAB.** *Recommended: TAB takes the ghost when one shows.* The
  cost: at the end of a symbol, with a ghost showing, TAB no longer opens
  the completion popup; `C-g` then TAB does.
- **D5 — the modeler.** It takes `edit` by git, so the ghost and the shell
  arrive with the next `cargo update -p edit`. Scheme first makes this
  the more likely next step, since a scene in the modeler is a buffer whose
  image IS ray's and every verb's signature is at hand. *Recommended: the
  standalone through G4 first — a scene edited in `edit` with ray started
  is the same request — then the modeler as a stage of its own, with ray's
  UI suite as its gate.*

## What this is not

- Not the agent pane. The pane's conversation, its tools and its session
  are untouched, and a suggestion knows nothing the pane was told.
- Not completion. TAB's popup of names from the live image or the language
  server stays, and stays the exact answer; a suggestion is a guess.
- Not an edit to the buffer until TAB. Nothing a suggestion shows can be
  saved, sent or evaluated.

## Risks

- **The wait.** If G0 shows a second or more whatever the profile, this is
  a "pause and see" feature under D1's first choice, and G7 is the only
  way to the other kind. *G0: it is — about 2 s to a whole answer.*
- **The model is an old one behind a hidden flag** (G0). When the login
  stops offering Sonnet 4.6, or the CLI stops honouring `--thinking
  disabled`, the choice is a 5.5 model at several seconds or G7.
- **The allowance.** A request per pause, all day, comes out of the same
  subscription limits the pane uses. G0 puts a number on it before
  anything is built on it.
- **A model that talks.** Claude is a chat model, not a fill-in-the-middle
  one: it may explain, fence its answer, or repeat the line it was given.
  The trimming in G4 is where that is paid for, and its failures show as
  ghosts that are wrong in shape, not only in content.
- **Several lines in the pane.** The layout is a line a row; G1 may find
  that opening rows for a ghost is more than the 150 lines guessed.
