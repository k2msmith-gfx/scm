# `edit` in SBCL — moved

The review that began here on 2026-12-15 (porting `edit` to SBCL, which
became: one Lisp UI toolkit under the modeler and the editor, no Rust
kept) lives in the `deck` repository now, with its pictures:
`deck/docs/review/README.md` (github.com/k2msmith-gfx/deck, private).

What it means for THIS repository: `edit/` here is the specification the
Lisp editor is ported against, and is frozen once that one can replace it;
it stays until ray's Rust modeler, which loads its Scheme shell, is
retired. scm itself is unaffected.
