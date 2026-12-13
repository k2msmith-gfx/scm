;## 09-complete.scm — completion at the cursor, eldoc in the echo area,
;## and describe (C-c C-d d, vi's K) in the editor pane
;## (docs/editor-crate-plan.md, E3e-3 — moved from the modeler's unify.scm).

; ── Completion + signature help (user request 2026-09-08) ───────────────────
; The REPL's candidate pool (symbol-candidates: every live binding + the
; :keyword args harvested from docstrings), shown in a popup AT THE CURSOR.
; TAB completes mid-symbol while characters insert (vi insert mode / vi
; off) and re-indents otherwise; while the popup is up TAB/S-TAB/arrows
; cycle, return accepts, C-g/Escape close. The echo area shows the
; enclosing form's signature as you type (eldoc); K in vi normal mode —
; vi's doc-lookup key — or C-c C-d d prints the full docstring (the aligned
; parameter block) to the REPL transcript.

(define *editor-comp* #f)

; Suggestions as you type (28-suggest), as FORWARD HOOKS: this file's typing
; path and keys call them, and that one, loading later, says what they do.
; Round an insert or a backspace: `*suggest-before*` is asked before the
; act and its answer handed to `*suggest-after*` once the act, the popup
; and eldoc are done (TYPED is the text inserted, #f for a backspace). TAB
; asks `*suggest-take*` first, and C-g tells `*suggest-dismiss*`.
(define *suggest-before* (lambda () #f))
(define *suggest-after* (lambda (before typed) #f))
(define *suggest-take* (lambda () #f))
(define *suggest-dismiss* (lambda () #f))
; a %make-state of :all (the pool) :cands (ranked) :sel :start (an offset)
; :served (the pool is a language server's, already in its order)

(define (editor-insertish?)
  "Typed characters INSERT here (vi insert/replace mode, or vi off)."
  (define m (%text (%editor-vi-mode (editor-pane-id))))
  (or (equal? m "") (equal? m "INSERT") (equal? m "REPLACE")))

(define (editor-text+point)
  (define text (%text (%editor-text (editor-pane-id))))
  (list text (editor-point text)))

(define editor-delims (list " " "\t" "\n" "(" ")" "[" "]" "{" "}" "\"" "`" "#"))

(define (editor-delimiter)
  ; What ends a token in the active buffer: Scheme's delimiters, or — in a
  ; language that is not Scheme — anything but a letter, a digit or `_`, so
  ; Rust's `xs.it` is the token `it`.
  (if (non-scheme-buffer? (%editor-active-buffer (editor-pane-id)))
    (lambda (s)
      (let ((c (string-ref s 0)))
        (not (or (char-alphabetic? c) (char-numeric? c) (char=? c #\_)))))
    (lambda (s) (member s editor-delims))))

(define (editor-token-start text point)
  "Scan back from POINT over symbol chars to the token's start."
  (define delim? (editor-delimiter))
  (let loop ((i point))
    (if (and (positive? i) (not (delim? (substring text (- i 1) i))))
      (loop (- i 1))
      i)))

(define (editor-comp-cancel)
  "Close the editor's completion popup (also the kernel's Escape hook)."
  (set! *editor-comp* #f)
  (%clear-completions))

(define (editor-comp-show)
  (define comp *editor-comp*)
  (define cands (%state-ref comp :cands))
  (define sel (%state-ref comp :sel))
  ; An 8-row window that keeps the selection in view (the REPL's rule).
  (define lo (max 0 (min (- sel 3) (- (length cands) 8))))
  (define rows (take (drop cands lo) (- (min (length cands) (+ lo 8)) lo)))
  (%editor-completions (editor-pane-id) (string-join rows "\n") (- sel lo)))

(define (editor-comp-refresh)
  (let ((comp *editor-comp*))
    (when comp
      (let* ((tp (editor-text+point))
             (text (car tp))
             (point (cadr tp)))
        (if (< point (%state-ref comp :start))
          (editor-comp-cancel)
          (let* ((tok (substring text (%state-ref comp :start) point))
                 (matches (%as-list ((if (%state-ref comp :served) keep-candidates rank-candidates)
                                     tok (%state-ref comp :all)))))
            (hash-table-set! comp :cands matches)
            (hash-table-set! comp :sel 0)
            (if (null? matches) (editor-comp-cancel) (editor-comp-show))))))))

(define (keep-candidates tok cands)
  "The CANDS that contain TOK, ignoring case, in the order given — for a
  language server's pool, which comes ranked by what the server knows of
  the code (locals and the receiver's methods first), where
  rank-candidates would put the shortest name first."
  (define ltok (string-downcase tok))
  (filter (lambda (c) (string-contains (string-downcase c) ltok)) (%as-list cands)))

(define (editor-pool)
  "The completion pool and whose it is: (served? . words), served? when a
  language server answered (see editor-candidates)."
  (define buf (%editor-active-buffer (editor-pane-id)))
  (if (non-scheme-buffer? buf)
    (if-let ((words (and-let* ((b (non-scheme-backend buf))
                               (complete (backend-op b :complete)))
                      (complete ""))))
      (cons #t words)
      (cons #f (buffer-words (car (editor-text+point)))))
    ; A Scheme buffer whose image runs elsewhere asks it: a name sent only
    ; there is in its pool and not this one's. Busy with a send, it answers
    ; nothing, and this image's pool stands in.
    (cons #f (or (and-let* ((b (running-image-backend buf))
                            (complete (backend-op b :complete))
                            (words (complete ""))
                            ((pair? words)))
                   words)
                 (symbol-candidates)))))

(define (editor-candidates)
  "The completion pool: this image's bindings and the API's :keywords
  (symbol-candidates) — or, for a Scheme buffer whose sends go to another
  process already running (a file's scm, a ray file's ray), that image's
  names. The caller ranks it against what has been typed.

  It asked `%scm-complete` for a Scheme buffer while that was a second VM's
  door (modeler-port-plan M0); from inside the one image the door leads
  nowhere (00-decls stubs it to answer nothing), and this pool is what it
  would have answered. A buffer in a language that is not Scheme (Rust)
  asks its language's backend — a language server, when one runs — and
  falls back to the buffer's own words."
  (cdr (editor-pool)))

(define (buffer-words text (more ""))
  "The distinct words of TEXT — letters, digits and `_`, and any character
  in MORE (a Lisp's `-`, `*`), three characters or more, not starting with a
  digit: the completion pool of a buffer whose language this image cannot
  answer for."
  (define seen (make-hash-table equal?))
  (define (word-char? c) (or (char-alphabetic? c) (char-numeric? c) (char=? c #\_) (memv c (string->list more))))
  (let loop ((cs (string->list text)) (word '()))
    (define (bank!)
      (when (and (>= (length word) 3) (not (char-numeric? (last word))))
        (hash-table-set! seen (list->string (reverse word)) #t)))
    (cond ((null? cs) (bank!))
          ((word-char? (car cs)) (loop (cdr cs) (cons (car cs) word)))
          (else (bank!) (loop (cdr cs) '()))))
  (list-sort string<? (hash-table-keys seen)))

(define (editor-complete)
  "Open symbol completion at the cursor's token — TAB mid-symbol."
  (let* ((tp (editor-text+point))
         (text (car tp))
         (point (cadr tp))
         (pool (editor-pool)))
    (set! *editor-comp*
      (%make-state
        :all (cdr pool)
        :served (car pool)
        :cands '()
        :sel 0
        :start (editor-token-start text point)))
    (editor-comp-refresh)))

(define (offset->pos text off)
  "A byte offset into TEXT as (line index-in-line)."
  (let loop ((i 0) (line 0) (start 0))
    (cond ((>= i off) (list line (- off start)))
          ((char=? (string-ref text i) #\newline) (loop (+ i 1) (+ line 1) (+ i 1)))
          (else (loop (+ i 1) line start)))))

(define (editor-comp-accept)
  (let* ((comp *editor-comp*)
         (cand (and comp (%list-ref/default (%state-ref comp :cands) (%state-ref comp :sel) #f))))
    (when comp
      (if (not cand)
        (editor-comp-cancel)
        (let* ((tp (editor-text+point))
               (text (car tp))
               (point (cadr tp))
               (p0 (offset->pos text (%state-ref comp :start)))
               (p1 (offset->pos text point)))
          (%editor-replace (editor-pane-id) (car p0) (cadr p0) (car p1) (cadr p1) cand)
          (editor-comp-cancel))))))

(define (editor-comp-move d)
  (let ((comp *editor-comp*))
    (when comp
      (let ((n (length (%state-ref comp :cands))))
        (if (positive? n)
          (begin (hash-table-set! comp :sel (modulo (+ (%state-ref comp :sel) d n) n)) (editor-comp-show))
          #f)))))

; ── eldoc: the enclosing form's signature in the echo area ──────────────────

(define *editor-eldoc* #f)

(define (signature-of name)
  "NAME's signature line, or #f: the first line of the docstring's SECOND
  paragraph when that opens with `(`, else its first line. Janet prefixed
  every docstring with an auto arity line ((name & args) + blank), so the
  authored signature sat second — the promotion help.janet made; scm's
  `doc` has no prefix, so an aligned docstring's signature is its first
  line, which the fallback answers."
  (let ((d (%doc-of name)))
    (and d
      (let* ((first-line (lambda (s) (let ((i (string-contains s "\n"))) (if i (substring s 0 i) s))))
             (para (string-contains d "\n\n"))
             (body (if para (substring d (+ para 2) (string-length d)) d))
             (line (first-line body)))
        (if (string-prefix? "(" line) line (first-line d))))))

(define (form-head-before text)
  "The head of the innermost form TEXT leaves open — `add-sphere` in
  `(add-sphere :at (list 1` — or #f: what the argument hint is of where
  there is no editor pane to ask (the REPL's line). Strings, `;` comments,
  `#\\x` characters and `|…|` names are passed over."
  (define n (string-length text))
  (define (name-end i)
    (let loop ((j i))
      (if (and (< j n) (not (memv (string-ref text j) '(#\space #\tab #\newline #\( #\) #\[ #\] #\" #\; #\'))))
          (loop (+ j 1))
          j)))
  (let loop ((i 0) (open '()))
    (if (>= i n)
        (and (pair? open)
             (let* ((from (+ (car open) 1))
                    (end (name-end from)))
               (and (> end from) (substring text from end))))
        (let ((c (string-ref text i)))
          (cond ((char=? c #\")
                  (let str ((j (+ i 1)))
                    (cond ((>= j n) (loop n open))
                          ((char=? (string-ref text j) #\\) (str (+ j 2)))
                          ((char=? (string-ref text j) #\") (loop (+ j 1) open))
                          (else (str (+ j 1))))))
                ((char=? c #\|)
                  (let bar ((j (+ i 1)))
                    (cond ((>= j n) (loop n open))
                          ((char=? (string-ref text j) #\|) (loop (+ j 1) open))
                          (else (bar (+ j 1))))))
                ((char=? c #\;)
                  (let line ((j i))
                    (if (and (< j n) (not (char=? (string-ref text j) #\newline))) (line (+ j 1)) (loop j open))))
                ((and (char=? c #\#) (< (+ i 1) n) (char=? (string-ref text (+ i 1)) #\\))
                  (loop (+ i 3) open))
                ((memv c '(#\( #\[)) (loop (+ i 1) (cons i open)))
                ((memv c '(#\) #\])) (loop (+ i 1) (if (pair? open) (cdr open) open)))
                (else (loop (+ i 1) open)))))))

(define (editor-eldoc)
  "Echo the enclosing form's signature when its head changed under typing.
  In a language that is not Scheme its backend is asked (:eldoc), which
  may answer later — a language server's hint arrives when the host is
  woken."
  (define head (%editor-head (editor-pane-id)))
  (unless (equal? head *editor-eldoc*)
    (set! *editor-eldoc* head)
    (when head
      (if-let ((b (non-scheme-backend (%editor-active-buffer (editor-pane-id)))))
        (when-let ((ask (backend-op b :eldoc))) (ask))
        (let* ((b (running-image-backend (%editor-active-buffer (editor-pane-id))))
               (sig ((or (and b (backend-op b :signature)) signature-of) head)))
          (when sig (echo sig)))))))

(define (editor-token-around text point)
  "The whole symbol token spanning POINT."
  (define n (string-length text))
  (define delim? (editor-delimiter))
  (let loop ((e point))
    (if (and (< e n) (not (delim? (substring text e (+ e 1)))))
      (loop (+ e 1))
      (substring text (editor-token-start text point) e))))

(define (editor-word-around text point)
  "The word spanning POINT — letters, digits and `_` — or \"\"."
  (define n (string-length text))
  (define (word? i)
    (let ((c (string-ref text i)))
      (or (char-alphabetic? c) (char-numeric? c) (char=? c #\_))))
  (let* ((start (let loop ((i point)) (if (and (positive? i) (word? (- i 1))) (loop (- i 1)) i)))
         (end (let loop ((i point)) (if (and (< i n) (word? i)) (loop (+ i 1)) i))))
    (substring text start end)))

(define (describe-name name)
  "(describe-name NAME)  ->  #t when it found a doc

NAME's full docstring into the transcript under a `── (doc NAME) ──` rule,
its signature echoed — as the active buffer's backend answers them (this
image's, for a .scm buffer). Says so, and answers #f, when there is none."
  (define backend (backend-of (%editor-active-buffer (editor-pane-id))))
  (define doc-of (or (backend-op backend :doc) %doc-of))
  (define sig-of (or (backend-op backend :signature) signature-of))
  (if (not (sig-of name))
    (begin (echo "no doc for " name) #f)
    (begin
      (*help-open*)
      (*transcript-append* (string-append "── (doc " name ") ──────────────────") :accent)
      (for-each (lambda (line) (*transcript-append* line :dim)) (string-split (doc-of name) "\n"))
      (echo (sig-of name))
      #t)))

(define (editor-describe)
  "Full docstring — signature + the aligned parameter block — for the
  symbol at point (else the enclosing form's head) into the REPL
  transcript, signature echoed. K in vi normal mode, C-c C-d d anywhere.
  The answer comes from the buffer's backend (this image, for a .scm
  buffer)."
  (define tp (editor-text+point))
  ; The name at the point: a Lisp's token runs to the next bracket or
  ; space; in a language that is not one (Rust) it is a WORD, or `area` in
  ; `x.area(2.0);` would be asked for as `x.area(2.0);`.
  (define at-point
    (if (non-scheme-buffer? (%editor-active-buffer (editor-pane-id)))
        (editor-word-around (car tp) (cadr tp))
        (editor-token-around (car tp) (cadr tp))))
  (define (head-name) (%text (or (%editor-head (editor-pane-id)) "")))
  (define backend (backend-of (%editor-active-buffer (editor-pane-id))))
  (define sig-of (or (backend-op backend :signature) signature-of))
  ; A token with no doc (an argument, a number) defers to the form's head:
  ; point on `2` in (add-sphere :at [1 2|) describes add-sphere. (A Scheme
  ; buffer asked a second VM's `%scm-describe` until J5c retired that VM;
  ; from then on it answered nothing, and C-c C-d d said "no doc for 2".)
  ; …and when the head has nothing either, it is the name at the point that
  ; is said to have no doc.
  (let ((name (cond ((and (not (string=? at-point "")) (sig-of at-point)) at-point)
                    ((not (string=? (head-name) "")) (head-name))
                    (else at-point))))
    (if (string=? name "")
      (echo "nothing at point to describe")
      (describe-name name))))

(define (editor-back)
  "Switch the editor back to the previously-visited buffer — the markdown
  viewer's marking-menu 'back' (returns from a *help*/*keybindings* doc to
  wherever you were). Same target as C-x b's default (2nd-MRU)."
  (let ((prev (%list-ref/default (%buffer-mru (editor-pane-id)) 1 #f)))
    (if prev (visit-buffer prev) (echo "no previous buffer"))))

; Comp-aware key rebinds (bind-key replaces the S2 bindings) + the vi K
; doc-lookup and eldoc refresh on the typing path.
; Completion-aware editor typing (claims BEFORE the plain :editor-insert
; layer): armed prefix keys route to the keymap, 'q' quits a view-only
; popup, vi-NORMAL K describes, and inserts refresh completion + eldoc.
(add-handler
  *text-handlers*
  30
  :editor-completion
  (lambda (s)
    (cond ; A prefix key (C-x …) is armed: the kernel still delivers the next
      ; bare key as TEXT while a pane is typing, so without this it would
      ; self-insert and the sequence would never reach its binding — that's
      ; why C-x b failed but chorded C-x C-f worked. Route it through the
      ; keymap to finish the sequence (on-key consumes the armed prefix).
      (*pending-keymap* (on-key s) #t)
      ((editor-typing?)
        (cond ; 'q' in a view-only popup (help, keybindings, any .md reading
          ; view) quits it — the buffer can't be edited, so q is unambiguous.
          ((and (editor-view-only?) (equal? s "q")) (editor-quit-view))
          ((and (equal? s "K") (equal? (%text (%editor-vi-mode (editor-pane-id))) "NORMAL"))
            (editor-describe))
          (else
            (let ((before (*suggest-before*)))
              (%editor-act (editor-pane-id) "insert" s)
              (when *editor-comp* (editor-comp-refresh))
              (editor-eldoc)
              (*suggest-after* before s))))
        #t)
      (else #f))))

; Any click closes an open editor completion popup (a click moves the
; cursor) — pure side effect, never claims; the click continues down.
(add-handler
  *click-handlers*
  70
  :editor-comp-cancel
  (lambda (x y shift) (if *editor-comp* (editor-comp-cancel) #f) #f))

(define (bind-editor-completion-keys)
  "(bind-editor-completion-keys)  ->  :editor

The editor pane's completion-aware keys — return and TAB accept, TAB takes a
suggestion, completes or indents, S-TAB / up / down cycle, C-g closes, backspace narrows — over the
plain ones (bind-editor-pane-keys), which they replace. Call it after that,
once the pane exists."
  (for-each
    (lambda (row)                                  ; (key command label)
      (let ((k (car row)) (f (cadr row)) (label (caddr row)))
        (bind-key k (%name-binding label f) :editor)))
    (list
      (list
        "return"
        (%when-typing
          (lambda ()
            (if *editor-comp*
              (editor-comp-accept)
              ; A vi ':' ex-command comes back as ":<text>"; a plain
              ; newline returns nil.
              ; A new line is typing too: what was asked on the line
              ; above is out of date, and this one is asked for (28-suggest).
              (let* ((before (*suggest-before*))
                     (ex (%editor-act (editor-pane-id) "enter")))
                (if ex
                  (editor-ex-command ex)
                  (*suggest-after* before #f))))))
        "editor-newline/comp-accept")
      (list
        "tab"
        (%when-typing
          (lambda ()
            ; the menu up: TAB takes its row, as Return does (the
            ; minibuffer's the same; up, down and S-TAB walk it)
            (cond (*editor-comp* (editor-comp-accept))
              ; A suggestion showing: TAB takes it (28-suggest).
              ((*suggest-take*) #t)
              ; Mid-symbol while typing inserts: complete. Elsewhere
              ; (line starts, vi normal): re-indent.
              ((and (editor-insertish?)
                    (let ((tp (editor-text+point))) (< (editor-token-start (car tp) (cadr tp)) (cadr tp))))
                (editor-complete))
              (else (%editor-act (editor-pane-id) "indent")))))
        "editor-complete/indent")
      (list "S-tab" (%when-typing (lambda () (editor-comp-move -1))) "editor-comp-previous")
      ; C-j and C-k walk the menu as down and up do — vi's j and k are
      ; letters being typed while it is up. Without it C-k kills the line,
      ; as (bind-editor-pane-keys) has it.
      (list
        "C-k"
        (%when-typing
          (lambda ()
            (if *editor-comp*
              (editor-comp-move -1)
              (let ((killed (%editor-act (editor-pane-id) "kill-eol")))
                (when killed (%set-clipboard killed))))))
        "editor-kill-line/comp")
      (list "C-j" (%when-typing (lambda () (and *editor-comp* (editor-comp-move 1) #t))) "editor-comp-next")
      (list
        "up"
        (%when-typing
          (lambda () (if *editor-comp* (editor-comp-move -1) (%editor-act (editor-pane-id) "up"))))
        "editor-up/comp")
      (list
        "down"
        (%when-typing
          (lambda () (if *editor-comp* (editor-comp-move 1) (%editor-act (editor-pane-id) "down"))))
        "editor-down/comp")
      (list
        "C-g"
        (%when-typing
          (lambda ()
            (*suggest-dismiss*)
            (echo-clear)
            (if *editor-comp* (editor-comp-cancel) (%editor-act (editor-pane-id) "escape"))))
        "editor-comp-cancel/deselect")
      (list
        "backspace"
        (%when-typing
          (lambda ()
            (let ((before (*suggest-before*)))
              (%editor-act (editor-pane-id) "backspace")
              (when *editor-comp* (editor-comp-refresh))
              (editor-eldoc)
              (*suggest-after* before #f))))
        "editor-backspace")))
  :editor)

; SLIME's documentation prefix: C-c C-d d (or C-c C-d C-d) describes.
(bind-key "C-c C-d d" (lambda () (if (editor-focused?) (editor-describe) #f)))
(bind-key "C-c C-d C-d" (lambda () (if (editor-focused?) (editor-describe) #f)))
(hash-table-set! *editor-key-labels* "C-c C-d d" "editor-describe")   ; the lambdas name nothing
(hash-table-set! *editor-key-labels* "C-c C-d C-d" "editor-describe")

