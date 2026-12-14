# scm — guidance for coding agents

scm is an **embeddable R7RS-small Scheme in Rust with no dependencies**, and
the scripting language for the sibling `ray` project (a Rust raytracer and
3D modeller that currently embeds Janet). Three engines run every program
and must agree on all of it; a fourth compiler takes a restricted pure
subset to native code that renderer worker threads can call.

Read `README.md` first for what it is and the host API. This file is the
part a coding agent needs: the gates, the house rules, and the decisions
not to reopen.

## Start here

- **`docs/subset.md`** — **the normative statement of what the language
  is.** Read it before answering "does scm support X", and if you change
  what the language does, change it there. `scm/tests/subset.rs` checks
  every claim in it, so the document cannot quietly rot.
- **`docs/plan.md`** — the argument and the staging. §9 is the stage table:
  every stage, its size, its exit criterion, and whether it was met. If you
  are about to do a stage's worth of work, it gets a row.
- **`docs/<stage>.md`** — one record per stage. `conformance.md`,
  `fuzz.md`, `srfi.md`, `libraries.md`, `repl.md`, `s11-leaf.md`,
  `s12-bytecode.md`, `s13-general-tier.md`, `numeric-tower.md`,
  `linalg.md`, `s41-native-map.md`, `s42-record-printers.md`, `s43-kept-breaks.md`, `noise.md`, `vs-steel.md`, `vs-others.md`, `leaf-survey.md`,
  `scene-language-survey.md`.
- **`docs/scene-language-survey.md`** — what ray's 219 scene files actually
  require of the language, measured rather than guessed. **Scope work from
  this, not from the SRFI catalogue.**
- **`docs/port-plan.md`** — Track B: ray replacing Janet with scm, the plan
  for the work on ray's side. It lives here, not there, because every stage
  in it is gated on this repository. A bare path in it is this repo; a `ray/`
  prefix is the other. ray keeps a pointer at `docs/scm-port-plan.md`.
- **`docs/editor-crate-plan.md`** — **`edit/`, the editor**: the text
  widget, its panes, a Scheme shell (`edit/scm/*.scm`), a standalone
  program (`cargo run -p edit -- FILE`) and a terminal pane, shared with
  ray's modeler, which takes the crate from this repo by git. Built in
  ray, moved here 2026-11-14 with its history. Its plan's "as built"
  sections and "Still open" list are where to start.
- **`docs/swank-plan.md`** — **SBCL in `edit`, over Swank** (SLIME's
  server, a pinned v2.32 copy in `edit/sbcl/swank/`): the client
  (`edit/src/scm_binding/swank.rs`), the sends, the debugger, M-. and
  who-calls, the inspector, SLIME's small tools and attaching to a running
  image (`M-x sbcl-connect`), W0–W9, all built. `edit/sbcl/serve.lisp` is
  edit's library inside the image; its own protocol is gone (W9), so
  `docs/sbcl-plan.md` is history where it says so.
- **`docs/agent.md`** — **the agent pane in `edit`: its manual.** Claude
  Code in a column (`M-a`), on the subscription login: what it sees, its
  tools, permission, the code blocks, every slash command and hook.
  `docs/agent-panel-plan.md` is the plan and the record — the measurements
  each decision rests on, stage by stage, and A5 (the modeler taking this
  pane in place of its own), which is NOT done. If you change what the
  agent does, change `docs/agent.md`.
- **`docs/suggest-plan.md`** — **G0 measured 2026-12-02, a go; G1 (the
  ghost in the pane), G2 (the mode, M-i, the keys:
  `edit/scm/28-suggest.scm`) and G3 (the `claude` that answers:
  `edit/src/suggest.rs`) built. It works in the standalone, and an answer is
  shaped before it shows (`suggest::shape`). Scheme, Common Lisp and Rust
  buffers (G6, both halves). G5 (a word or a line of one; a name nothing defines) is
  built. Left of G4: what to send besides the text, and Kevin's use. Its manual is a section of
  `docs/agent.md`.** Suggestions as you type in `edit`: dimmed text at the cursor that
  TAB takes, asked of a second `claude` process beside the agent pane's.
  G0's findings: the model is `claude-sonnet-4-6 --thinking disabled` (the
  5.5 models think and cannot be stopped), a spare process per request,
  about 2 s to a whole answer. D1–D5 are taken.
- **`docs/cl-plan.md`** — **PROPOSED, nothing built, and not this
  language.** A subset of Common Lisp in Rust, scoped to "runs most portable
  CL". It lives here because its C0 decisions are decisions about *this*
  repository — what of the heap, the bignums, the spine and the LLVM glue is
  inherited, and where the fork is. Do not read it as scm's roadmap, and
  move it once the implementation has a repository of its own.

## Build / run

    cargo run --release -p edit -- FILE    # the editor (edit/), standalone

`edit` reads its shell (`edit/scm/*.scm`) from this tree while the tree is
there -- an edit takes effect at the next start, no rebuild -- and falls
back on the copies compiled in (`scm_binding::shell_source`), which is what
ray's modeler gets from a git checkout in Cargo's cache. A NEW shell file
goes in `SHELL` and in `EMBEDDED`; `every_shell_file_is_compiled_in` fails
until it is in both. Changes the modeler needs reach ray as scm's do: push
here, then `cargo update -p edit` there.

    cargo build --release                  # no LLVM needed, ever, by default
    ./target/release/scm                   # REPL
    SCM_TIER=t0|t1|t2 ./target/release/scm # pick an engine; t1 is default

The LLVM crate is **not a default workspace member** and needs a prefix:

    export LLVM_SYS_211_PREFIX=$(nix build --no-link --print-out-paths 'nixpkgs#llvmPackages_21.llvm.dev')
    cargo test -p scm-llvm

Any **LLVM 21.1.x with development files** will do -- `llvm-sys` is pinned
at `211`, so only that major version. `brew --prefix llvm@21` (21.1.8) and
`/usr/lib/llvm-21` from apt.llvm.org are the other two prefixes; the README
lists all three.

**The prefix alone is not enough**, because `llvm-config --libs` emits
`-lffi -lz -lxml2` and those are not on the default search path. Linking
fails at the *test* step with `rust-lld: error: unable to find library
-lffi`. Add them:

    export LIBRARY_PATH=$(nix build --no-link --print-out-paths 'nixpkgs#libffi^out')/lib:\
    $(nix build --no-link --print-out-paths 'nixpkgs#zlib^out')/lib:\
    $(nix build --no-link --print-out-paths 'nixpkgs#libxml2^out')/lib

The **`^out` on each is required**: all three are multi-output. Without
it `libxml2` resolves to its `bin` output, which has no `.so` at all, and
`libffi` prints *two* paths (`-man` as well), so the shell folds a newline
into `LIBRARY_PATH` and the entry silently stops resolving.

**This is not NixOS-only, and the heading used to say it was.** On an
aarch64 Mac with no brew `libffi`, `cargo test -p scm-llvm` fails at the
LINK step with `ld: library not found for -lffi`, then `-lz`, then
`-lxml2`, one at a time as each is supplied (2026-10-19). Where the system
already has them the variable is harmless, so set all three everywhere
rather than remembering which platform needs them.

**`cargo build -p scm-llvm` is not evidence that LLVM works.** The crate is
an rlib, so a build never links and succeeds in seconds with libffi, zlib
and libxml2 all missing. Only `cargo test -p scm-llvm` links. This is the
"gate that passes suspiciously fast" rule in its LLVM form.

If `llvm-sys` says "No suitable version of LLVM was found" while the prefix
is set and `llvm-config` works: its not-found verdict is **cached** and
`rerun-if-env-changed` sees no change, because the variable's value is the
same and only the nix store path came back. Fix with
`cargo clean -p llvm-sys` — and note `clean -p` only cleans the profile you
name, so `--release` separately, and each feature set caches separately.

**Editing a `.sld` needs a rebuild**, because libraries are embedded with
`include_str!`. Set `SCM_LIBRARY_PATH=scm/lib` to let the on-disk copy win
instead, which is the loop for developing one.

## The gates

Nothing is done until these pass, and **commit only on green**:

    cargo test                             # ~343 tests, + edit's 69
    cargo clippy --all-targets             # kept at ZERO warnings
    cargo run --release -p scm-conform -- scm-conform/suites/r7rs-tests.scm out.md
    cargo run --release -p scm-conform --bin scm-fuzz -- --seed 42 --count 2000
    cargo test -p scm-conform --test benchmarks
    cargo test -p scm-cli --test boot
    LLVM_SYS_211_PREFIX=… cargo test -p scm-llvm
    cd emacs && SCM=$PWD/../target/release/scm emacs --batch -l test-scm-mode.el
    cargo run --release -p scm-conform --bin soak -- --minutes 60

The **soak** is for duration rather than intensity, which is what the GC
tests cannot give: it watches whether the live set and the slot high-water
hold still over hundreds of thousands of rounds. `cargo test` runs a
bounded version; the binary is the long one.

The Emacs check drives the **real server** from batch Emacs rather than a
mock, so it is a protocol test as much as an editor one. `SCM` must be an
**absolute** path; a relative one fails the executable check.

The **differential fuzzer** is the main instrument: random programs under
every engine must agree on value, output and error message. It generates
libraries, imports under every modifier, bignums, records and escape
continuations. Conformance currently stands at **1112 passed / 71 failed**;
if you move it, say which direction and why in `docs/conformance.md`.

A gate that passes suspiciously fast is not passing. The benchmark gate
once ran in 0.00 s and "passed" because `target/r7rs-benchmarks` was a
broken symlink into a dead scratch directory. Check a gate's inputs exist
before trusting it.

## House rules

- **Every library is written against its specification**, not copied from a
  reference implementation, so every procedure is one this project can test
  and change. Where a spec is genuinely silent, read the reference to settle
  it and **say in `docs/srfi.md` that you did**.
- **Fetch the specification; do not recall it.** Two focused fetches —
  surface first, then exact wording for the hard procedures — is the
  pattern. Reference implementations come from
  `gh api repos/scheme-requests-for-implementation/srfi-NNN/contents/…`
  (srfi.schemers.org 404s on the impl paths).
- **One test program per library** in `scm/tests/srfi/`, run on **both
  tiers** from `scm/tests/srfi.rs`. Its value is its list of failures, so
  `()` is a pass whether a person reads it or `cargo test` asserts it.
- **The `scm` crate has no dependencies.** Standing constraint, not an
  accident: a host takes this crate and nothing else. It is why the bignums
  are hand-written and why `embed::Val` carries a wide exact integer as
  text. Do not add one without raising it first.
- **The package publishes as `schemers`; the library is `scm`.** `scm` was
  taken on crates.io. A dependent names `schemers` in its manifest and
  writes `use scm::…`.
- `embed::Val` and `embed::Error` are `#[non_exhaustive]`. Keep them so.
  The reason is not hypothetical: `Val::BigInt` (S18) and `Val::Pair`
  (2026-10-18, for ray's association lists) were both added after the API
  was published, and each produced exactly one non-exhaustive match inside
  the crate and nothing outside it.
- **A proper list is `Val::List`, an improper one is a `Val::Pair` chain**,
  and the difference is load-bearing for a host: an association list is a
  proper list whose elements are improper pairs, which is how ray carries a
  dictionary. Note the trap — **`(cons :k v)` where `v` is a list IS a
  proper list**, so an alist entry reaches a host as a `List` as often as
  a `Pair`, and an entry's value is its cdr either way.
- **Every write to a heap object goes through `Engine::obj_mut`.** It is
  the generational collector's write barrier (S32): an old object written
  any other way can point at a young object the next minor collection
  frees. `alloc` and the sweep are the only other writers of a slot and
  neither stores a reference into an existing object. Do not add a third.
- Check a `.sld` for paren balance before building: an imbalance reports
  only as `read error: incomplete datum`, **with no line number**. A short
  scanner that tracks depth (skipping strings, `;` comments and `#\`
  literals) and flags every `(define ` not at depth 3 finds it at once.
- `grep -c pattern` **exits 1 when the count is zero**, so
  `… | grep -c warning && git commit …` silently skips the commit. Use
  `grep pattern | wc -l`, or do not chain.

## Decisions — do not reopen without new evidence

Each is argued in the doc named; they are decisions, not gaps.

- **No exact rationals.** `(/ 8 3)` is the flonum `2.666…`, matching the
  language scm replaces, so a converted scene computes what the original
  computed. A sibling implementation's `8/3` silently turned a numerical
  benchmark into exact-rational arithmetic with no diagnostic.
  `docs/numeric-tower.md` §5.
- **Exact integers are unbounded** (`exact-closed` is claimed), with a
  2^20-bit ceiling: unbounded must not mean "may exhaust the host".
- **Continuations are escape-only.** A real deviation, and it costs things —
  `(srfi 158)`'s coroutine generator runs eagerly and raises past a cap
  rather than hanging. Do not write anything needing re-entry.
- **`:at` is a keyword**, not a symbol. 87 of ray's 218 verbs depend on the
  convention. `ReaderOptions::colon_keywords` turns it off for conformance.
- **Importing copies bindings**, so a library that `set!`s its own exported
  variable afterwards does not reach the importer. `docs/libraries.md`.
- **Char-sets are Latin-1** and the **bitwise operations are 64 bits wide**;
  both refuse rather than truncate. For Unicode-correct matching pass a
  *predicate* — every `(srfi 13)`/`(srfi 130)` procedure takes one, and
  `char-alphabetic?` and friends are correct over the whole range.
- **T2 is done-as-is**: 1.3× T1, opt-in, agrees everywhere. The next
  multiple is a separate decision.
- **`(srfi 115)` regex is skipped** and `(srfi 152)` is not planned: measured
  demand in ray is ~5 pattern-shaped call sites, and `string/find` there is
  *literal* substring search, which `(srfi 13)` already serves.

## Traps that have cost real time

- **`f64` round-trips hide exact-integer bugs.** Three shipped briefly:
  `odd?` went through a double, so `2^64+1` read as `2^64` and lost the low
  bit; `equal-hash` hashed a bignum by heap *address*, so two `equal?`
  values hashed differently; `eqv?` compared addresses. When a number can
  live in the heap, audit every predicate and hash for "does it convert, or
  read the value?", and assert `eqv?`/`equal?`/`=`/`equal-hash` agree.
- **One integer, one representation.** Every exact-integer result
  normalises back to a fixnum when it fits. Skip it and `eqv?`,
  `equal-hash` and every `match` on `Value` disagree with themselves.
- **Three fold orders ship here and they differ**: `(srfi 1)` `fold` is
  `(f elem acc)`; `(srfi 133)` `vector-fold` is `(kons state elt)`;
  `(srfi 14)`/`(srfi 13)`/`(srfi 130)` are `(kons char state)`. Pin each
  with a non-commutative `kons`, never a sum.
- **Colon-initial names read as keywords**, so they cannot be macro names,
  procedure names or `syntax-rules` literals. Cost `(srfi 42)` its
  `:generator-proc`.
- **A library body's definitions are mutually recursive**, so a library
  cannot wrap a native procedure of the same name it exports.
- **When an old SRFI's name collides with R7RS, make it a superset, not a
  replacement.** `(srfi 13)`'s `string-map` takes one string plus a range
  where R7RS takes N strings; both shapes work, dispatched on argument type,
  so importing cannot break plain R7RS code.
- **A spec's "special case" may be an identity.** SRFI 13 says
  `string-compare` hands `proc=` the index `end1` "in the case of equality";
  implemented as a separate branch that is wrong, because the real rule is
  `start1 + match` always. A test caught it; reading did not.
- **When you add generation to the fuzzer, assert the coverage.** A version
  that emitted libraries and imported them but almost never *called* them
  looked finished and tested nearly nothing.

## The two tracks

**Track A** is scm itself and is where nearly all work has happened.
**Track B** is ray adopting scm — the verb bridge, the corpus rendering
identically, compiled texels, and moving ~19,000 lines of prelude and
modeller. Track B is **gated on ray's own API/tool refactor** landing on its
side. Publishing to crates.io is gated on Track B too: the port is the
testing that should come before anyone outside depends on this.

Do not determine the language's needs from ray's current simple examples.
The goals, in order, are: replace Janet in ray/modeler, and distribute scm
as a general-purpose embeddable Scheme.

### How ray will consume this (verified 2026-10-16)

An out-of-workspace crate depending on both by path was built and run, and
it did everything the port needs: keyword-argument verbs, a verb calling
back into Scheme through `define_fn_with`, a `Proc` held across 20,000
evaluations and a collection, the embedded libraries reachable from the
host, fuel bounding a runaway, and a leaf compiled with the `Vm` then
dropped and called from `rayon` workers.

    schemers = { path = "../scm/scm" }        # then `use scm::…`
    scm-llvm = { path = "../scm/scm-llvm" }   # only for compiled texels

Three things the port has to decide rather than inherit:

- **`scm-llvm` needs LLVM 21 at build time, always.** Depending on it
  unconditionally makes every ray build need a toolchain. Put it behind a
  ray-side feature, exactly as `scm-cli` does.
- **A git dependency needs the repo reachable.** While `k2msmith-gfx/scm`
  is private, a path dependency across the two working copies is the
  frictionless route.
- Ray is on stable / edition 2024, which satisfies scm's
  `rust-version = "1.85"`. No toolchain pin is needed on either side.
