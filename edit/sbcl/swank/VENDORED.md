# Swank, vendored

The Lisp half of SLIME, **v2.32**, as Quicklisp's `slime-v2.32` release
(dist 2026-01-01) has it, **unmodified**: the files SBCL loads, and nothing
for any other implementation or for Emacs. `edit` starts SBCL with this
copy (docs/swank-plan.md, D1), so the client in
`edit/src/scm_binding/swank.rs` is written against exactly this server.

| here | from `slime-v2.32/` |
|---|---|
| `swank-loader.lisp`, `packages.lisp`, `swank.lisp`, `README.md` | the same |
| `swank/` | `backend`, `source-path-parser`, `source-file-cache`, `sbcl`, `gray`, `match`, `rpc` |
| `contrib/` | every module in `swank-loader:*contribs*` that SBCL loads: `swank-util`, `-repl`, `-c-p-c`, `-arglists`, `-fuzzy`, `-fancy-inspector`, `-presentations`, `-asdf`, `-package-fu`, `-hyperdoc`, `-sbcl-exts`, `-mrepl`, `-trace-dialog`, `-macrostep`, `-quicklisp`, `-indentation` |
| `slime.el` | **not SLIME's**: a stand-in holding the `;; Version: 2.32` line `swank-loader` reads |

## Licence

SLIME is in the public domain (`README.md`, "License"); most files say so
in their headers. One does not: `swank/match.lisp` (Stephen Adams, 1990)
may be copied, distributed and changed provided its copyright notice stays
near the beginning of the file, and a change is marked at the change and
in the notice. It is unchanged here.

## Changing the version

Replace every file from the new release, keep `slime.el`'s version line in
step, and run `cargo test -p edit swank`: the client's tests pin the calls
whose argument lists W0 found had changed (`interactive-eval`,
`eval-string-in-frame`) and the `:write-done` handshake.
