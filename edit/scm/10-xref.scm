;## 10-xref.scm — where a name is defined, and M-. / M-, / C-M-. to go
;## there and back (docs/editor-crate-plan.md, E3e-4 — moved from the
;## modeler's unify.scm, which keeps which files the index holds:
;## xref-reindex, rebuilt from the scene's files and the preludes).

;; ── Where a name is defined (docs/modeler-scene-buffers-plan.md, B3) ──────
;; The index (xref.rs, over scm-text) holds the loaded scene's files and the
;; preludes' sources — not the project: in a tree of two hundred example
;; scenes a name like `slab` is defined many times, and the right one is the
;; one this scene includes. Rebuilt on every load (note-scene-files!), a file
;; re-indexed when it is saved, and the buffer on screen re-indexed from its
;; unsaved text before a lookup, since an open buffer is the truth about
;; itself. A name defined at the REPL has no site; a Rust verb has none HERE,
;; and ray is asked for it (*definition-fallbacks*, 21-ray).

; How a jump opens a file, as a FORWARD HOOK: as TEXT, in its own buffer,
; nothing run — the modeler's visit-scene-text also says what the file is to
; the loaded scene.
(define (visit-file-text p)
  "Open P as text in a buffer — its own, if it has one, else a new one
(reusing a clean, unnamed scratch). Runs nothing."
  (*show-editor*)
  (if-let ((buf (buffer-for-file p)))
    (visit-buffer buf)
    (let* ((eid (editor-pane-id))
           (cur (%editor-active-buffer eid)))
      (unless (and (not (buffer-path cur)) (not (positive? (%editor-dirty? eid))))
        (%editor-buffer-new eid))
      (register-buffer (%editor-active-buffer eid) p)
      (%editor-set-text eid (if (file-exists? p) (slurp p) ""))
      ; Its language from what the file says (15-guile): a reused scratch
      ; starts over as scm's Scheme.
      (%editor-set-language eid "scheme")
      (detect-language! eid p)
      (%editor-mark-saved eid)
      (visit-buffer (%editor-active-buffer eid)))))
(define *visit-file* visit-file-text)

; What else belongs in the index before a lookup, as thunks run by it: ray's
; preludes, for a file in a ray checkout (21-ray).
(define *xref-note-hooks* '())

; Who else can say where a name is, asked in order when the index holds no
; site: each (lambda (name) → sites). A ray verb is Rust, and ray says
; where (21-ray).
(define *definition-fallbacks* '())

(define (xref-note-buffer!)
  ; The buffer on screen, from its text as it stands.
  (define eid (editor-pane-id))
  (for-each (lambda (hook) (hook)) *xref-note-hooks*)
  (when-let ((path (buffer-path (%editor-active-buffer eid))))
    (when (string-suffix? ".scm" path)
      (%xref-update (real-file path) (%text (%editor-text eid))))))

(define (definition-sites name)
  "Every place NAME (a symbol or a string) is defined, as a list of
  (path line column form) — the line and column 0-based, the column in
  characters, FORM the defining word (\"define\", \"define-syntax\", …).
  Searched: the loaded scene's files (see (scene-files)) and ray's and the
  modeler's Scheme preludes, when the source tree is present; the buffer on
  screen counts as it stands, saved or not. Empty for a name defined at the
  REPL or built into ray in Rust — (doc NAME) answers those.

Example: (definition-sites 'add-roof)  ; → ((\"/…/levels.scm\" 41 9 \"define\"))"
  (xref-note-buffer!)
  (%xref-sites (if (symbol? name) (symbol->string name) name)))

(define (find-definitions text (limit 50))
  "Names defined in the same files (definition-sites) searches whose name
  contains TEXT, caselessly, shortest first, at most LIMIT: a list of
  (name path line column form). An empty TEXT lists them all, to LIMIT.

Example: (find-definitions \"stair\")"
  (xref-note-buffer!)
  (%xref-matching text limit))

;; ── M-. and M-, (B4) ───────────────────────────────────────────────────────
;; Emacs's xref keys over (definition-sites). A jump VISITS the file — as
;; text, never as a scene: a definition in another scene's file must not
;; replace the one you are looking at, which is what B2 was for. Each jump
;; pushes where it left from, and M-, walks back.

(define *definition-marks* '())   ; ((buf line index) …), newest first

; Where a LANGUAGE finds its own definitions (27-lisp: SBCL's and the Lisp
; project's), language → (lambda (name) ((path line column form) …)). A
; language with none here is Scheme, searched as above, or asks its
; backend (Rust's, 20-rust).
(define *language-definitions* (make-hash-table equal?))

(define (goto-site site)
  ; Visit SITE's file as text and put point on the name.
  (match site
    ((path line column . _)
      (*visit-file* path)
      (let ((eid (editor-pane-id)))
        (%editor-goto-line eid line)
        (let loop ((n column))
          (when (positive? n) (%editor-act eid "right") (loop (- n 1)))))
      (echo (buffer-basename path) ":" (number->string (+ line 1))))
    (_ (echo "no such definition"))))

(define (jump-to-definition name)
  "Visit where NAME is defined, remembering where you were for M-,. One
  site jumps; several ask which, by number. A name the index does not hold
  is asked of *definition-fallbacks* — a ray verb's Rust, from ray — and
  one with no site anywhere shows its doc when it is bound, here or in the
  process the buffer sends to: a REPL definition has no file."
  (define eid (editor-pane-id))
  (define (go site)
    (match (%editor-cursor eid)
      ((line index) (set! *definition-marks*
                      (cons (list (%editor-active-buffer eid) line index) *definition-marks*)))
      (_ #f))
    (goto-site site))
  (define own (hash-table-ref/default *language-definitions*
                                      (%buffer-language eid (%editor-active-buffer eid)) #f))
  (define foreign (and (not own) (non-scheme-backend (%editor-active-buffer eid))))
  ; The other process a Scheme buffer's names live in, while one runs.
  (define image (and (not own) (not foreign) (running-image-backend (%editor-active-buffer eid))))
  (define (elsewhere)
    (let loop ((asks *definition-fallbacks*))
      (match asks
        (() '())
        ((ask . rest) (let ((sites (ask name))) (if (pair? sites) sites (loop rest)))))))
  (match (cond (own (own name))
               (foreign ((or (backend-op foreign :definition-sites) (lambda (n) '())) name))
               (else (let ((sites (definition-sites name))) (if (pair? sites) sites (elsewhere)))))
    (()
      (cond
        (own (echo "no definition of " name " found"))
        ((and (not foreign)
              (or (%env-ref (string->symbol name) #f)
                  (if-let ((sig-of (backend-op image :signature))) (sig-of name) #f)))
          (describe-name name)
          (echo name " has no source in this scene's files or the preludes — "
                "built into ray, or defined at the REPL; its doc is in the REPL"))
        (else (echo "no definition of " name " in this scene's files or the preludes"))))
    ((site) (go site))
    (sites
      (read-minibuffer
        (string-append
          (number->string (length sites)) " definitions of " name " — "
          (string-join
            (let number ((ss sites) (i 1))
              (match ss
                (() '())
                (((path line . _) . rest)
                  (cons (string-append (number->string i) ") " (buffer-basename path) ":"
                                       (number->string (+ line 1)))
                        (number rest (+ i 1))))))
            "  ")
          "  which? ")
        (lambda (ans)
          (let ((i (string->number (string-trim-both ans))))
            (if (and i (exact-integer? i) (<= 1 i (length sites)))
              (go (list-ref sites (- i 1)))
              (echo "no definition " ans " — pick 1 to " (number->string (length sites))))))))))

(define (editor-string-around text point)
  "The contents of the string literal POINT is in or on, on its own line, or
  #f — a backslash escapes the character after it."
  (define n (string-length text))
  (define start (let loop ((i point)) (if (and (positive? i) (not (char=? (string-ref text (- i 1)) #\newline))) (loop (- i 1)) i)))
  (let loop ((i start) (open #f))
    (cond ((or (>= i n) (char=? (string-ref text i) #\newline)) #f)
          ((and open (char=? (string-ref text i) #\\)) (loop (+ i 2) open))
          ((char=? (string-ref text i) #\")
           (cond ((not open) (loop (+ i 1) i))
                 ((<= open point i) (substring text (+ open 1) i))
                 (else (loop (+ i 1) #f))))
          (else (loop (+ i 1) open)))))

(define (editor-string-after text point)
  "The string literal that is the next thing after the token at POINT, on
  the same line, or #f: the \"settings.scm\" of (include \"settings.scm\") with
  the cursor on include."
  (define n (string-length text))
  (define delim? (editor-delimiter))
  (let* ((end (let loop ((e point)) (if (and (< e n) (not (delim? (substring text e (+ e 1))))) (loop (+ e 1)) e)))
         (next (let loop ((i end)) (if (and (< i n) (memv (string-ref text i) '(#\space #\tab))) (loop (+ i 1)) i))))
    (and (< next n) (char=? (string-ref text next) #\") (editor-string-around text next))))

(define *file-naming-forms* (list "include" "load"))
; The forms whose first argument names a file, so that M-. on the form's own
; name goes to the file. A host adds its own: the modeler's scene verbs.

(define (file-named-at-point text point)
  "The file the text at POINT names, as a path that exists, or #f: a string
  literal the cursor is in, or the one after include or load with the cursor
  on that word — resolved against the buffer's own directory, as include
  resolves it, then as it is written."
  (define eid (editor-pane-id))
  (define name
    (or (editor-string-around text point)
        (and (member (editor-token-around text point) *file-naming-forms*)
             (editor-string-after text point))))
  (and name
       (not (string=? name ""))
       (let* ((own (buffer-path (%editor-active-buffer eid)))
              (dir (and own (let loop ((i (- (string-length own) 1)))
                              (cond ((< i 0) #f)
                                    ((char=? (string-ref own i) #\/) (substring own 0 i))
                                    (else (loop (- i 1)))))))
              (beside (and dir (not (char=? (string-ref name 0) #\/)) (string-append dir "/" name))))
         (cond ((and beside (file-exists? beside)) beside)
               ((file-exists? name) name)
               (else #f)))))

(define (find-definition-at-point)
  "Jump to the definition of the symbol under the cursor — M-.. Runs
  nothing: the file it is in opens as text. M-, comes back.

  Emacs's xref-find-definitions. Searches the loaded scene's files and the preludes
  (see (definition-sites)), the buffer on screen as it stands; the file opens
  as TEXT, so a definition in another scene's file never loads that scene.

  On a FILE'S NAME it opens the file: the cursor in a string that names a
  file there is — \"settings.scm\" — or on the include or load in front of
  one. The name is read against the buffer's own directory, as include reads
  it. A string that names no file is a symbol's business as before."
  (define tp (editor-text+point))
  (define name (editor-token-around (car tp) (cadr tp)))
  (define eid (editor-pane-id))
  (cond
    ((file-named-at-point (car tp) (cadr tp))
     => (lambda (path)
          (match (%editor-cursor eid)
            ((line index) (set! *definition-marks*
                            (cons (list (%editor-active-buffer eid) line index) *definition-marks*)))
            (_ #f))
          (*visit-file* path)
          (echo (buffer-basename path))))
    ((string=? name "") (echo "no symbol at point — C-M-. asks for a name"))
    (else (jump-to-definition name))))

(define (find-definition)
  "Prompt for a name and jump to its definition — C-M-.. Runs nothing: the
  file it is in opens as text. M-, comes back.

  TAB completes over every name defined in the loaded scene's files and the
  preludes; the spot Emacs gives xref-find-apropos."
  (read-minibuffer
    "Find definition: "
    (lambda (n)
      (let ((name (string-trim-both n)))
        (unless (string=? name "") (jump-to-definition name))))
    :definitions))

(define (go-back-from-definition)
  "Go back to where the last M-. or C-M-. jumped from — M-,. Runs nothing.

  Repeats walk
  further back; a buffer killed since is skipped with a message."
  (define eid (editor-pane-id))
  (match *definition-marks*
    (() (echo "no earlier position — M-. leaves one"))
    (((buf line index) . rest)
      (set! *definition-marks* rest)
      (if (assoc buf (%editor-buffer-list eid))
        (begin
          (visit-buffer buf)
          (%editor-goto-line eid line)
          (let loop ((n index))
            (when (positive? n) (%editor-act eid "right") (loop (- n 1))))
          (echo "back to " (%text (buffer-name buf)) ":" (number->string (+ line 1))))
        (echo "that buffer was killed — M-, again goes further back")))))

(bind-key "C-M-." 'find-definition)

;; ── Where a name is used (E8) ─────────────────────────────────────────────
;; Every place the name is USED — not every place the word appears: a local
;; binding of the same name is another variable, and a quoted 'slab is data
;; (scm-text's scope pass). Over the files the index holds: the modeler's
;; scene files and preludes; the standalone's whole checkout.

(define (reference-sites name)
  "Every place NAME (a symbol or a string) is used, as a list of (path line
  column \"use\") — 0-based, the column in characters — over the files
  definition-sites searches, the buffer on screen as it stands."
  (xref-note-buffer!)
  (%xref-references (if (symbol? name) (symbol->string name) name)))

(define (site-line path line)
  ; Line LINE of PATH as it reads now: the buffer's text when it is open,
  ; else the file's.
  (let* ((buf (buffer-for-file path))
         (text (cond ((and buf (equal? buf (%editor-active-buffer (editor-pane-id))))
                       (%text (%editor-text (editor-pane-id))))
                     ((file-exists? path) (slurp path))
                     (else ""))))
    (let loop ((lines (string-split text "\n")) (i 0))
      (cond ((null? lines) "")
            ((= i line) (string-trim-both (car lines)))
            (else (loop (cdr lines) (+ i 1)))))))

(define (find-references name)
  "List every place NAME is used, in the minibuffer, as file:LINE and the
  line itself; typing narrows, RET goes there, M-, comes back."
  (define eid (editor-pane-id))
  (define sites (reference-sites name))
  (define cache (make-hash-table equal?))
  (define (label site)
    (match site
      ((path line . _)
        (string-append (buffer-basename path) ":" (number->string (+ line 1)) "  "
                       (let ((key (cons path line)))
                         (or (hash-table-ref/default cache key #f)
                             (let ((l (site-line path line))) (hash-table-set! cache key l) l)))))))
  (define labels (map label sites))
  (define (go site)
    (push-definition-mark! eid)
    (goto-site site))
  (if (null? sites)
    (echo "no uses of " name " in " (if (positive? (length (%xref-sites name))) "the indexed files" "the indexed files, and no definition either"))
    (begin
      (read-minibuffer
        (string-append (number->string (length sites)) (if (= 1 (length sites)) " use" " uses") " of " name ": ")
        (lambda (ans)
          (let ((ans (string-trim-both ans)))
            (unless (string=? ans "")
              (let loop ((ls labels) (ss sites))
                (cond ((null? ls) (echo "no use " ans))
                      ((string=? (string-trim-both (car ls)) ans) (go (car ss)))
                      (else (loop (cdr ls) (cdr ss))))))))
        labels)
      (comp-open labels #f))))

(define (find-references-at-point)
  "List every place the name under the cursor is used — M-? (bound as
  M-S-/), Emacs's xref-find-references. Uses, not words: a local variable
  of the same name, or the name quoted as data, is not one. Runs nothing;
  RET on one goes there and M-, comes back."
  (define tp (editor-text+point))
  (define name (editor-token-around (car tp) (cadr tp)))
  (if (string=? name "")
    (echo "no symbol at point")
    (find-references name)))

(bind-key "M-S-/" (labelled "find-references-at-point" (lambda () (if (editor-focused?) (find-references-at-point) #f))))
