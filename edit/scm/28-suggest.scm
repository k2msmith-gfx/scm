;## 28-suggest.scm — suggestions as you type: the mode and its switch, when
;## a suggestion is asked for, what is done with the answer, and the keys
;## (docs/suggest-plan.md, G2). The text shown is a GHOST — dimmed after the
;## cursor and not in the buffer (`%editor-set-ghost`, the pane's) — until
;## TAB puts it there.
;##
;## Who answers is `*suggest-source*`, a procedure a HOST sets (and a test
;## sets its own); with none set, the mode can be on and nothing is ever
;## asked. The one source there is, `suggest-claude`, is at the end of this
;## file.

; ── What a host supplies ───────────────────────────────────────────────────
; The mode is the USER's, kept per project where the agent's conversation is
; kept: a host files it (the standalone, in ~/.config/edit/suggest.scm).
; Unfiled, it is this table and lasts the run. It starts OFF (D3): the mode
; sends the text round the cursor away on every pause, unasked.
(define *suggest-states* (make-hash-table equal?))   ; project directory -> #t
(define *suggest-state-ref* (lambda (project) (hash-table-ref/default *suggest-states* project #f)))
(define *suggest-state-set!* (lambda (project on) (hash-table-set! *suggest-states* project on)))
; The mark that shows the state, where a host has one (the standalone's
; strip): called with #t or #f whenever what it should show changes.
(define *suggest-mark* (lambda (on) #f))

; ── The source ─────────────────────────────────────────────────────────────
; A procedure of an operation and its arguments, or #f for none:
;
;   (source :ask REQUEST)   a suggestion is wanted. REQUEST is an alist:
;                           :key (what to hand back with the answer), :file,
;                           :language, :before and :after (the buffer's text
;                           either side of the cursor, whole — the bounds on
;                           what is SENT are the source's). It answers, now
;                           or later, with (suggest-answer KEY TEXT).
;   (source :cancel)        the request last asked is out of date.
;   (source :stop)          the mode went off: stop, and keep nothing waiting.
;
; An answer for anything but the request last asked is dropped here, so a
; source need not be exact about :cancel.
(define *suggest-source* #f)
(define (suggest-source op . args)
  (when *suggest-source* (apply *suggest-source* op args)))

; The languages the mode applies in (`%buffer-language`'s names): scm's
; Scheme, Common Lisp (G6, 2026-12-02) and Rust (G6, 2026-12-03). An answer
; is shaped to its language's brackets, symbols and indentation
; (src/suggest.rs, `shape`); a language with no rules there is not one to
; add here yet.
(define *suggest-languages* '("scheme" "lisp" "rust"))

(define (suggest-languages-said)
  ; "scheme, lisp and rust".
  (match (reverse *suggest-languages*)
    (() "no")
    ((one) one)
    ((last . others) (string-append (string-join (reverse others) ", ") " and " last))))

; ── The mode ───────────────────────────────────────────────────────────────
(define *suggest-project* #f)    ; (buffer-path . project), the last one worked out
(define (suggest-project)
  ; The project the active buffer is in: the agent's notion of it, kept
  ; against the buffer's path — it is asked on every key, and working it
  ; out asks git.
  (let* ((eid (editor-pane-id))
         (path (and eid (buffer-path (%editor-active-buffer eid)))))
    (match *suggest-project*
      ((p . dir) (if (equal? p path) dir (begin (set! *suggest-project* #f) (suggest-project))))
      (_ (let ((dir (agent-project-dir)))
           (set! *suggest-project* (cons path dir))
           dir)))))

(define *suggest-marked* 'unset)   ; what the mark was last told
(define (suggest-on?)
  "Is the suggestions mode on in the active buffer's project?"
  (let ((on (and (*suggest-state-ref* (suggest-project)) #t)))
    (unless (eq? on *suggest-marked*)
      (set! *suggest-marked* on)
      (*suggest-mark* on))
    on))

(define (suggest-language)
  (let ((eid (editor-pane-id)))
    (%text (%buffer-language eid (%editor-active-buffer eid)))))

(define (suggest-mode . on)
  "Suggestions as you type, on or off: with no argument the other of what
  it is, with one that (#t or #f). While it is on, a pause in a Scheme,
  Common Lisp or Rust buffer asks for what comes next, which shows dimmed at the
  cursor: TAB takes it (M-right a word of it, M-down a line), C-g or Escape
  drops it, typing what it says keeps the rest, and
  anything else replaces it. Off is off at once — what shows goes, what was
  asked is dropped, and nothing more is sent. The choice is kept per
  project and starts off. M-i, M-x suggest-mode, and the button at the right
  of the strip, which says which it is. Returns the new state."
  (let ((new (if (null? on) (not (suggest-on?)) (and (car on) #t)))
        (language (suggest-language)))
    (*suggest-state-set!* (suggest-project) new)
    (unless new
      (suggest-dismiss)
      (suggest-source :stop))
    (suggest-on?)                                   ; the mark
    (echo (cond ((not new) "suggestions off")
                ((not *suggest-source*) "suggestions on — but nothing is there to ask yet (no *suggest-source*)")
                ((member language *suggest-languages*) "suggestions on — TAB takes one, C-g drops it · C-h s is the help")
                (else (string-append "suggestions on — but not in a " language
                                     " buffer: only " (suggest-languages-said) " so far"))))
    new))
(bind-key "M-i" 'suggest-mode)

; ── When it asks ───────────────────────────────────────────────────────────
(define (suggest-scratch? buf)
  ; *scratch*, or the *scratch*<2> beside it: no file, and written in as
  ; one is (Kevin, 2026-12-03: "not getting suggestions in the *scratch*
  ; buffer"). The other fileless buffers are the editor's own output.
  (string-prefix? "*scratch*" (buffer-name buf)))

(define (suggest-buffer?)
  ; A buffer the mode applies to: text of one of its languages, with a
  ; file — or a scratch buffer, whose project is where the editor runs.
  (let* ((eid (editor-pane-id))
         (buf (%editor-active-buffer eid)))
    (and (member (suggest-language) *suggest-languages*)
         (or (buffer-path buf) (suggest-scratch? buf))
         (not (editor-view-only?))
         #t)))

(define (suggest-line-ends? text point)
  ; Nothing follows the cursor on its line but closing brackets and blanks.
  (let loop ((i point))
    (or (>= i (string-length text))
        (case (string-ref text i)
          ((#\newline) #t)
          ((#\) #\] #\} #\space #\tab) (loop (+ i 1)))
          (else #f)))))

(define (suggest-here? text point)
  "May a suggestion be asked for, or shown, at POINT of TEXT now? The mode
  is on; the buffer is one it applies to; typed characters insert (vi's
  insert or replace mode, or vi off); no completion popup is up and no
  prefix key is armed; and the cursor ends its line. That no selection is
  held, and that the last thing done was an insert or a backspace, is in
  WHEN this is asked: after one of those, and again for the answer only if
  the buffer has had no act since (`suggest-key`)."
  (and (suggest-on?)
       (editor-typing?)
       (suggest-buffer?)
       (editor-insertish?)
       (not *editor-comp*)
       (not *pending-keymap*)
       (suggest-line-ends? text point)))

(define (suggest-key point)
  ; Where and when a request is asked: the buffer, the cursor, and how many
  ; acts the buffer has had. An answer is shown only where all three still
  ; hold, so a movement, a press or a key since — an act, each of them —
  ; makes it one for somewhere else.
  (let ((eid (editor-pane-id)))
    (list (%editor-active-buffer eid) point (%editor-acts eid))))

(define *suggest-asked* #f)        ; the key of the request not yet answered

(define (suggest-cancel)
  (when *suggest-asked*
    (set! *suggest-asked* #f)
    (suggest-source :cancel)))

(define (suggest-dismiss)
  "Drop the suggestion showing, and the one asked for: C-g and Escape."
  (when-let ((eid (editor-pane-id)))
    (when (%editor-ghost eid) (%editor-set-ghost eid "")))
  (when *edit* (%pane-set-ghost (%edit :pane) ""))
  (suggest-cancel)
  #f)

(define (suggest-ask)
  ; Ask the source for what comes next, if this is a place to.
  (match (editor-text+point)
    ((text point)
     (when (and *suggest-source* (suggest-here? text point))
       (let* ((eid (editor-pane-id))
              (key (suggest-key point)))
         (set! *suggest-asked* key)
         (suggest-source :ask
                         (list (cons :key key)
                               (cons :file (let ((buf (%editor-active-buffer eid)))
                                             (or (buffer-path buf) (buffer-name buf))))
                               (cons :language (suggest-language))
                               (cons :before (substring text 0 point))
                               (cons :after (substring text point (string-length text)))
                               (cons :hints (let ((hints (assoc (suggest-language) *suggest-hints*)))
                                              (if hints ((cdr hints) (substring text 0 point)) '()))))))))))

; What a request says of the program it is for, by language: a procedure
; of the text before the cursor answering a list of entries, each a
; signature and what is documented of it, sent under the language's note.
; A Lisp buffer's are its running SBCL's (27-lisp): the model knows the
; standard language and not what is loaded, and guessed at a verb's
; arguments without them.
(define *suggest-hints*
  (list (cons "lisp" lisp-suggest-hints)))

; ── What is shown of an answer ─────────────────────────────────────────────
; A chat model asked for bare code does not always give it bare (Kevin,
; 2026-12-02, of the first suggestion he took: "the code inserted was in
; single quotes … so it didn't run until I … removed the quotes" — the
; answer had come as `…`, which the reader takes for a quasiquote; three
; answers in four to that request did). And bare, it is still a guess at
; what fits. So an answer is SHAPED before it shows (src/suggest.rs,
; `shape`, which has the rules and their tests): its wrapping goes; it
; closes no bracket the buffer already closes and leaves none of its own
; open — one cut short is cut back to whole forms (in Rust, to a line that
; ends a statement); a blank goes before it where it would run on from a
; closing bracket; its lines are indented as the editor indents, so the
; ghost is what `indent-defun` would leave; and in scm's Scheme it is read
; where it would go, and not shown if the form then cannot be read.
(define (suggest-trim text before after)
  "TEXT, a model's answer to be inserted between BEFORE and AFTER in the
  active buffer, as it is shown: see the note above. \"\" for nothing."
  (let ((language (suggest-language)))
    (%text (%suggest-shape language
                           (if (equal? language "lisp") (lisp-keyword-spacing before text) text)
                           before after))))

; What was shown and what was taken — for (suggest-status), and, where a
; host names a file, a line each for a day's tally.
(define *suggest-log-file* #f)
(define *suggest-shown* 0)
(define *suggest-taken* 0)
(define *suggest-taken-in-part* 0)   ; a word or a line of one (M-right, M-down)

; ── A name nothing defines (G5) ────────────────────────────────────────────
; A model does not know ray's verbs or the editor's shell, and a third of
; one model's answers called something that does not exist (G0). The
; editor does know: a Scheme buffer whose sends go to an image is already
; judged against what that image binds, the file, the files beside it and
; the index (22-warnings) — so a suggestion is judged the same way, as it
; would be once taken. What is done with one that calls such a name:
;
;   :note   show it, and say which names in the echo area   (the default)
;   :drop   do not show it
;   :show   show it and say nothing
;
; A buffer judged against no image — one whose sends have nowhere to go
; yet — says nothing either way: nothing is known of it.
(define *suggest-undefined* :note)

(define (suggest-undefined shown before after)
  ; The names SHOWN would bring in that nothing defines: a list, or #f
  ; where the buffer is not judged.
  (let ((path (buffer-path (%editor-active-buffer (editor-pane-id)))))
    (and path
         (equal? (suggest-language) "scheme")
         (let ((names (%warn-undefined path before shown after)))
           (and names (%as-list names))))))
(define (suggest-log . parts)
  (when *suggest-log-file*
    (%suggest-log (expand-home *suggest-log-file*)
                  (string-join (map (lambda (p) (if (string? p) p (number->string p))) parts) " "))))

(define (suggest-answer key text)
  "A source's answer to the request it was handed KEY with: TEXT, what to
  insert at the cursor, or #f or \"\" for nothing. It is shown as a ghost
  — trimmed (suggest-trim) — if it is the request last asked and the
  cursor is still where and as it was; otherwise it is dropped. Returns
  whether it shows."
  (and (equal? key *suggest-asked*)
       (begin
         (set! *suggest-asked* #f)
         (if (and (pair? key) (eq? (car key) 'repl))
           (suggest-repl-show key text)
         (match (editor-text+point)
           ((now point)
            (and (string? text)
                 (equal? key (suggest-key point))
                 (suggest-here? now point)
                 (let* ((before (substring now 0 point))
                        (after (substring now point (string-length now)))
                        (shown (suggest-trim text before after))
                        (undefined (if (positive? (string-length shown)) (suggest-undefined shown before after) #f))
                        (lines (length (string-split shown "\n"))))
                   (cond ((zero? (string-length shown)) (suggest-log "nothing-fit") #f)
                         ((and (pair? undefined) (eq? *suggest-undefined* :drop))
                          (suggest-log "undefined-dropped" (length undefined))
                          #f)
                         (else
                          (set! *suggest-shown* (+ *suggest-shown* 1))
                          (if undefined
                            (suggest-log "shown" lines "lines" (length undefined) "undefined")
                            (suggest-log "shown" lines "lines"))
                          (%editor-set-ghost (editor-pane-id) shown)
                          (when (and (pair? undefined) (eq? *suggest-undefined* :note))
                            (echo "suggestion: nothing here defines " (string-join undefined ", ")))
                          #t))))))))))

; ── The typing path (09-complete calls these round an insert or a
;    backspace) ─────────────────────────────────────────────────────────────
(set! *suggest-before*
  (lambda ()
    ; What the act about to happen will need to know, read before it — the
    ; act ends a ghost. #f where the mode has no part: it is off, or the
    ; key is a vi command and not an insert.
    (and (suggest-on?)
         (editor-insertish?)
         (let ((ghost (%editor-ghost (editor-pane-id))))
           (cons ghost (and ghost (string-length (%text (%editor-text (editor-pane-id))))))))))

(set! *suggest-after*
  (lambda (before typed)
    (match before
      ((ghost . length-before)
       (let ((eid (editor-pane-id)))
         (if (and ghost typed
                  (string-prefix? typed ghost)
                  (< (string-length typed) (string-length ghost))
                  ; …and the buffer took exactly what was typed: a bracket
                  ; that brought its partner, or one typed over, did not.
                  (= (- (string-length (%text (%editor-text eid))) length-before) (string-length typed)))
           ; Typing through: the ghost loses what was typed and stays.
           (%editor-set-ghost eid (substring ghost (string-length typed) (string-length ghost)))
           (begin (suggest-cancel) (suggest-ask)))))
      (_ #f))))

; ── At the REPL's line ─────────────────────────────────────────────────────
; The REPL's line is asked for as a buffer is (Kevin, 2026-12-12: completion,
; the argument hint and the suggester at the REPL too), and the answer is
; shown dimmed after the line (%pane-set-ghost). It is asked for ONE line,
; the rest of the expression being typed; what it is sent before the line
; is the host's (*suggest-repl*): the REPL's recent history and a form
; still pending. TAB takes it, C-g drops it, typing what it says keeps the
; rest, and anything else asks again. The mode, its languages and its
; source are the buffer's.
;
; `*suggest-repl*` is a FORWARD HOOK the host answers: while the keyboard is
; at its REPL's line, (PANE . CONTEXT), else #f.
(define *suggest-repl* (lambda () #f))
; How far an answer goes at the REPL, the last line of its prompt (the
; rest is *suggest-system-head*, below).
(define *suggest-repl-asks*
  "The cursor is at a REPL's prompt, after the lines typed there before: complete the expression being typed, on ONE line, closing the brackets it leaves open, and stop.")
(define *suggest-repl-last* "")     ; the line's text when last heard

(define (suggest-repl-here)
  ; (PANE BEFORE) where a suggestion may be asked for or shown at the
  ; REPL's line now -- the mode on, a language it applies in, no menu up,
  ; the cursor at the end of a line with something on it -- else #f.
  (and (suggest-on?)
       *suggest-source*
       *edit*
       (member (suggest-language) *suggest-languages*)
       (not (%edit :comp))
       (= (%edit :cursor) (string-length (%edit :text)))
       (not (string=? (string-trim-both (%edit :text)) ""))
       (match (*suggest-repl*)
         ((pane . context) (list pane (string-append context (%edit :text))))
         (_ #f))))

(define (suggest-repl-ask)
  (match (suggest-repl-here)
    ((pane before)
     (let ((key (list 'repl pane (%edit :text))))
       (set! *suggest-asked* key)
       (suggest-source :ask
                       (list (cons :key key)
                             (cons :file "the REPL")
                             (cons :language (suggest-language))
                             (cons :repl #t)
                             (cons :before before)
                             (cons :after "")
                             (cons :hints (let ((hints (assoc (suggest-language) *suggest-hints*)))
                                            (if hints ((cdr hints) before) '())))))))
    (_ #f)))

(define (suggest-one-line text)
  ; TEXT on one line: each line break and the indent after it, a space.
  (let loop ((cs (string->list text)) (out '()) (broke #f))
    (cond ((null? cs) (list->string (reverse out)))
          ((char=? (car cs) #\newline) (loop (cdr cs) out #t))
          ((and broke (memv (car cs) '(#\space #\tab))) (loop (cdr cs) out #t))
          (broke (loop (cdr cs) (cons (car cs) (cons #\space out)) #f))
          (else (loop (cdr cs) (cons (car cs) out) #f)))))

(define (suggest-repl-show key text)
  ; Show TEXT, a source's answer to the REPL's request KEY, if the line is
  ; still as it was asked from. Returns whether it shows.
  (match key
    ((_ pane line)
     (and (string? text)
          *edit*
          (equal? (%edit :pane) pane)
          (equal? (%edit :text) line)
          (match (suggest-repl-here)
            ((_ before)
             (let ((shown (suggest-one-line (suggest-trim text before ""))))
               (if (zero? (string-length shown))
                 (begin (suggest-log "nothing-fit" "repl") #f)
                 (begin
                   (set! *suggest-shown* (+ *suggest-shown* 1))
                   (suggest-log "shown" 1 "lines" "repl")
                   (%pane-set-ghost pane shown)
                   #t))))
            (_ #f))))
    (_ #f)))

(define (suggest-repl-changed text)
  "The REPL's line is now TEXT (its on-change): what was typed through a
  suggestion keeps the rest of it; anything else drops it and asks again."
  (let ((was *suggest-repl-last*))
    (set! *suggest-repl-last* text)
    (unless (equal? was text)
      (match (*suggest-repl*)
        ((pane . _)
         (let* ((ghost (%pane-ghost pane))
                (typed (and ghost (string-prefix? was text)
                            (substring text (string-length was) (string-length text)))))
           (if (and typed
                    (string-prefix? typed ghost)
                    (< (string-length typed) (string-length ghost)))
             (%pane-set-ghost pane (substring ghost (string-length typed) (string-length ghost)))
             (begin
               (when ghost (%pane-set-ghost pane ""))
               (suggest-cancel)
               (suggest-repl-ask)))))
        (_ #f)))))

(set! *input-take*
  (lambda ()
    ; TAB at an input line: the whole ghost into the line. #f with none.
    (and *edit*
         (= (%edit :cursor) (string-length (%edit :text)))
         (let* ((pane (%edit :pane))
                (ghost (%pane-ghost pane)))
           (and ghost
                (begin
                  (suggest-cancel)
                  (%pane-set-ghost pane "")
                  (set! *suggest-taken* (+ *suggest-taken* 1))
                  (suggest-log "taken" "repl")
                  ; Heard as the line's own text: taking it asks nothing.
                  (set! *suggest-repl-last* (string-append (%edit :text) ghost))
                  (edit-insert ghost)
                  #t))))))

(set! *input-dismiss*
  (lambda ()
    ; C-g at an input line: the ghost goes, and the request with it.
    (and *edit*
         (let ((ghost (%pane-ghost (%edit :pane))))
           (suggest-cancel)
           (and ghost (begin (%pane-set-ghost (%edit :pane) "") #t))))))

; ── The keys ───────────────────────────────────────────────────────────────
; Once ALL of a suggestion is taken, the cursor goes past the closing
; brackets that follow it on its line (Kevin, 2026-12-03: `(+ n 1)` taken
; before the `)` pairing had put there left the cursor "between the ))",
; so Return broke the form in two). A suggestion is cut so as not to write
; those closers, and is asked to complete the form: with it taken, what
; comes next is after them. #f keeps the cursor where the suggestion ends.
(define *suggest-pass-closers* #t)

(define (suggest-pass-closers)
  ; Move past the closers, and the blanks among them, up to the last
  ; closer before the line's end.
  (when *suggest-pass-closers*
    (match (editor-text+point)
      ((text point)
       (let loop ((i point) (past 0))
         (let ((c (if (< i (string-length text)) (string-ref text i) #\newline)))
           (cond ((memv c '(#\) #\] #\})) (loop (+ i 1) (- (+ i 1) point)))
                 ((memv c '(#\space #\tab)) (loop (+ i 1) past))
                 (else (do ((k 0 (+ k 1))) ((= k past))
                         (%editor-act (editor-pane-id) "right"))))))))))

(set! *suggest-take*
  (lambda ()
    ; TAB: the whole ghost into the buffer, as one undo step. #f with none
    ; showing, and TAB is then what it was.
    (let* ((eid (editor-pane-id))
           (ghost (and eid (%editor-ghost eid))))
      (and ghost
           (begin
             (suggest-cancel)
             (set! *suggest-taken* (+ *suggest-taken* 1))
             (suggest-log "taken")
             (%editor-act eid "paste" ghost)
             (suggest-pass-closers)
             #t)))))

(set! *suggest-dismiss* suggest-dismiss)

; ── Part of one (G5) ───────────────────────────────────────────────────────
; TAB is all of it. M-right takes its next word and M-down its next line,
; each as one undo step, and the rest stays showing — so a suggestion that
; starts right and goes wrong is not all or nothing.
(define (suggest-word-end ghost)
  ; Where GHOST's next word ends: its leading blanks and newlines, then
  ; either a run of closing brackets, or any opening brackets and quote
  ; marks and the word after them.
  (let* ((n (string-length ghost))
         (run (lambda (i in?) (let loop ((i i)) (if (and (< i n) (in? (string-ref ghost i))) (loop (+ i 1)) i))))
         (blank? (lambda (c) (memv c '(#\space #\tab #\newline))))
         (closer? (lambda (c) (memv c '(#\) #\] #\}))))
         (opener? (lambda (c) (memv c '(#\( #\[ #\{ #\' #\` #\, #\@ #\#))))
         (start (run 0 blank?)))
    (if (and (< start n) (closer? (string-ref ghost start)))
      (run start closer?)
      (run (run start opener?)
           (lambda (c) (not (or (blank? c) (closer? c) (memv c '(#\( #\[ #\{)))))))))

(define (suggest-line-end ghost)
  ; Where GHOST's next line ends: past the newlines it starts with, up to
  ; the next one.
  (let* ((n (string-length ghost))
         (start (let loop ((i 0)) (if (and (< i n) (char=? (string-ref ghost i) #\newline)) (loop (+ i 1)) i))))
    (let loop ((i start)) (if (and (< i n) (not (char=? (string-ref ghost i) #\newline))) (loop (+ i 1)) i))))

(define (suggest-take-part end-of what)
  ; Put the ghost's text up to (END-OF ghost) into the buffer and leave the
  ; rest showing. #f with no ghost.
  (let* ((eid (editor-pane-id))
         (ghost (and eid (editor-typing?) (%editor-ghost eid))))
    (and ghost
         (let ((end (max 1 (end-of ghost))))
           (suggest-cancel)
           (if (>= end (string-length ghost))
             (begin (set! *suggest-taken* (+ *suggest-taken* 1)) (suggest-log "taken"))
             (begin (set! *suggest-taken-in-part* (+ *suggest-taken-in-part* 1)) (suggest-log "taken" what)))
           (%editor-act eid "paste" (substring ghost 0 end))
           (if (< end (string-length ghost))
             (%editor-set-ghost eid (substring ghost end (string-length ghost)))
             (suggest-pass-closers))
           #t))))

(define (suggest-take-word)
  "Take the next word of the suggestion showing — into the buffer, as one
  undo step — and leave the rest of it showing: M-right. TAB takes all of
  it, M-down a line. Nothing with none showing."
  (suggest-take-part suggest-word-end "word"))

(define (suggest-take-line)
  "Take the next line of the suggestion showing and leave the rest of it
  showing: M-down. TAB takes all of it, M-right a word. Nothing with none
  showing."
  (suggest-take-part suggest-line-end "line"))

(bind-key "M-right" 'suggest-take-word)
(bind-key "M-down" 'suggest-take-line)

; ── A source: `claude`, on the subscription (G3) ───────────────────────────
; The suggester's own process (src/suggest.rs), beside the agent's and
; sharing nothing with it but the login. A host makes it the source:
; (set! *suggest-source* suggest-claude). What is sent and what is asked
; for are as G0 measured them (docs/suggest-plan.md); what is shown of the
; answer is suggest-trim's.
;
; THE MODEL IS NOT THE NEWEST, ON PURPOSE. The 5.5 models think before they
; answer and nothing stops them: two to five seconds, sixteen at worst.
; Sonnet 4.6 with thinking off answers in about two. Both settings are
; yours to change, and (suggest-status) says what each answer took.
(define *suggest-model* "claude-sonnet-4-6")
(define *suggest-model-args* '("--thinking" "disabled"))
(define *suggest-bin* #f)                  ; a `claude` by path, or #f for the one on PATH
(define *suggest-delay* 300)               ; ms of no typing before a request is sent
(define *suggest-lines* 5)                 ; the most an answer is asked to be
; …and where one that runs on anyway is stopped. The cap above is a request:
; an answer of 25 lines came to "at most 5" and took 8.4 s, and the wait is
; as long as the answer. It is read as it is written and ended here. Twice
; the cap, not the cap: what shows is whole forms, and a form of six lines
; stopped at five would show nothing. 0 reads every answer to its end.
(define *suggest-stop-lines* 10)
(define *suggest-send-before* 6000)        ; characters before the cursor that are sent
(define *suggest-send-after* 1200)         ; …and after it
(define *suggest-system-head*
  (string-append
    "You complete code in an editor as the user types. The user sends part of a file with the cursor marked <CURSOR/>.\n"
    "Reply with ONLY the text to insert at the cursor: no explanation, no markdown fence, and nothing that is already before the cursor.\n"
    "Your reply is put into the file exactly as it is: do not wrap it in backticks or quotes, and begin it with a space if the cursor is right after a finished word.\n"))
(define *suggest-system*
  (string-append
    *suggest-system-head*
    "Complete to the end of the top-level form the cursor is in, closing the brackets it leaves open and none that already follow the cursor, and stop there."))
; …and the prompt of a language that wants its own, by name. HOW FAR to go
; is the prompt's last line, and a Lisp's answer is wrong for Rust: a
; top-level form there is a whole `fn` or an `impl`, where what is wanted
; is the statement being typed. The price is that a spare process started
; for a Lisp buffer is no use to a Rust one — it was started with the other
; prompt — so the first request after moving between the two starts its
; own, inside the pause or a little past it.
(define *suggest-systems*
  (list (cons "rust"
              (string-append
                *suggest-system-head*
                "Complete the statement the cursor is in — or the block it has just opened, if that is a few lines — and stop there: do not go on to the next function. Close the brackets your reply opens, and none that already follow the cursor, on its line or on the lines below it."))))
(define (suggest-system language)
  (match (assoc language *suggest-systems*)
    ((_ . system) system)
    (_ *suggest-system*)))

; What a request says of its language, after the file's name: what the
; language is, and what the model should hold to in it. Here and not in
; the system prompt, which a process is started with — a spare started for
; one buffer answers for the next.
(define *suggest-language-notes*
  '(("scheme" . "This is Scheme in the scm dialect, where :name is a keyword. Use only procedures and keyword arguments that the file shows to exist.")
    ("lisp" . "This is Common Lisp, for SBCL. Use the standard language, and of anything else only what the file shows to exist or what is listed below as defined in the running Lisp, with exactly the arguments and keywords listed there.")
    ("rust" . "This is Rust. Use the language and its standard library, and of anything else only what the file shows to exist.")))

(define (suggest-prompt request)
  ; What the model is sent for REQUEST: the file's name and language, the
  ; cap on the answer, and the text round the cursor, bounded.
  (let* ((before (%alist-ref request :before ""))
         (after (%alist-ref request :after ""))
         (from (max 0 (- (string-length before) *suggest-send-before*))))
    (string-append
      "file: " (or (%alist-ref request :file #f) "") " (" (%alist-ref request :language "") ")\n"
      (let ((note (assoc (%alist-ref request :language "") *suggest-language-notes*)))
        (if note (string-append (cdr note) "\n") ""))
      (match (%alist-ref request :hints '())
        (() "")
        (hints (string-append "\nDefined in the running Lisp:\n\n" (string-join hints "\n\n") "\n")))
      "\n"
      "Answer with at most " (number->string *suggest-lines*) " lines.\n\n"
      (substring before from (string-length before))
      "<CURSOR/>"
      (substring after 0 (min (string-length after) *suggest-send-after*)))))

(define *suggest-sent* #f)       ; (id . key): the request the process has
(define *suggest-times* '())     ; (ms . thinking-tokens) of each answer, newest first
(define *suggest-stopped* 0)     ; how many of them ran on and were stopped

(define (suggest-claude op . args)
  "The `claude` source for suggestions: see *suggest-source*."
  (case op
    ((:ask)
     (let ((request (car args)))
       (guard (e (#t (set! *suggest-sent* #f)
                     (suggest-refused (if (string? e) e (format "~a" e)))))
         (set! *suggest-sent*
           (cons (%suggest-request
                   (suggest-prompt request)
                   (append (list "model" *suggest-model*
                                 "delay" (number->string *suggest-delay*)
                                 "stop" (number->string *suggest-stop-lines*)
                                 "system" (if (%alist-ref request :repl #f)
                                              (string-append *suggest-system-head* *suggest-repl-asks*)
                                              (suggest-system (%alist-ref request :language ""))))
                           (if *suggest-bin* (list "bin" *suggest-bin*) '())
                           (append-map (lambda (a) (list "arg" a)) *suggest-model-args*)))
                 (%alist-ref request :key #f))))))
    ((:cancel) (set! *suggest-sent* #f) (%suggest-cancel))
    ((:stop) (set! *suggest-sent* #f) (%suggest-stop))
    (else #f)))

(define (suggest-refused why)
  ; It cannot be asked — no `claude`, a model the login does not offer.
  ; Said once and the mode put off, not said again at every key.
  (suggest-mode #f)
  (echo "suggestions off — " why))

(define (suggest-poll)
  "Show what the suggester has answered since it was last asked: a wake
  hook, as the agent's and a remote send's are."
  (for-each
    (lambda (row)
      (match row
        (("text" id text ms thinking stopped)
         (set! *suggest-times* (cons (cons ms thinking) *suggest-times*))
         (when stopped (set! *suggest-stopped* (+ *suggest-stopped* 1)))
         (apply suggest-log "answer" ms "ms" thinking "thinking" (if stopped '("stopped") '()))
         (match *suggest-sent*
           ((sent . key) (when (= sent id) (set! *suggest-sent* #f) (suggest-answer key text)))
           (_ #f)))
        (("error" id why) (suggest-refused why))
        (_ #f)))
    (%suggest-poll)))
(set! *wake-hooks* (cons suggest-poll *wake-hooks*))

(define (suggest-status)
  "Say how suggestions are doing: on or off here, the model, and what the
  answers so far took — the middle one, the slowest, and how many the
  model thought before giving, which is what a slow one is made of — and
  how many were shown and how many of those you took. (An answer's time
  is from its being sent; the pause before, *suggest-delay*, is on top.)"
  (let* ((times (list-sort < (map car *suggest-times*)))
         (n (length times))
         (seconds (lambda (ms) (string-append (number->string (/ (round (/ ms 100.0)) 10.0)) " s")))
         (thought (length (filter (lambda (t) (positive? (cdr t))) *suggest-times*))))
    (echo "suggestions " (if (suggest-on?) "on" "off") " · " *suggest-model*
          (if (zero? n)
            " · no answers yet"
            (string-append " · " (number->string n) " answers, " (seconds (list-ref times (quotient n 2)))
                           " in the middle, " (seconds (list-ref times (- n 1))) " at worst"
                           (if (zero? thought) "" (string-append " · " (number->string thought) " thought first"))
                           (if (zero? *suggest-stopped*) "" (string-append " · " (number->string *suggest-stopped*) " stopped for length"))
                           " · " (number->string *suggest-shown*) " shown, "
                           (number->string *suggest-taken*) " taken"
                           (if (zero? *suggest-taken-in-part*) ""
                             (string-append ", " (number->string *suggest-taken-in-part*) " words or lines of one")))))))

; ── The help page (C-h s, M-x suggest-help, and a part of vi's :help) ──────
; Written from the settings as they ARE, so a page read after an init.scm
; has changed them says what is true here.
(define (suggest-help-markdown)
  "How to use suggestions as you type, as a page of markdown."
  (define out (open-output-string))
  (define (emit . parts) (for-each (lambda (p) (display (if (string? p) p (number->string p)) out)) parts))
  (define (key name) (or (key-for-command name) (string-append "M-x " name)))
  (define seconds (/ (round (/ *suggest-delay* 100.0)) 10.0))
  (emit "# Suggestions as you type\n\n")
  (emit "While you type, the editor can ask Claude what comes next and show the answer\n"
        "**dimmed after the cursor**. It is not in the buffer until you take it.\n\n")
  (emit "Here and now: **" (if (suggest-on?) "on" "off") "** in this project · model `" *suggest-model* "`"
        (if *suggest-source* "" " · **nothing is set to answer** (no `*suggest-source*`)") "\n\n")
  (emit "## On and off\n\n")
  (emit "- `" (key "suggest-mode") "` — turn it on or off. Also `M-x suggest-mode`, and the button at the\n"
        "  right end of the strip where there is one: it reads \"suggest on\" or \"suggest off\".\n")
  (emit "- Kept **per project** (the file's git checkout). It starts off.\n")
  (emit "- It applies in " (suggest-languages-said) " buffers that have a file,\n  and in `*scratch*`.\n")
  (emit "- While it is on, each pause sends the text round the cursor to Anthropic — "
        *suggest-send-before* " characters\n  before it and " *suggest-send-after* " after — on your subscription. Off, nothing is sent.\n\n")
  (emit "## Getting one\n\n")
  (emit "Type, and stop. One is asked for " seconds " s after the last key, and shows a second or\n"
        "two after that — when the cursor is at the end of its line (or only closing\n"
        "brackets follow it), typed characters insert (vi's insert mode, or vi off),\n"
        "and no completion popup is up.\n\n")
  (emit "## With one showing\n\n")
  (emit "- `TAB` — take **all** of it, as one undo step; the cursor ends past the closing\n"
        "  brackets that follow on its line\n")
  (emit "- `" (key "suggest-take-word") "` — take its next **word**; the rest stays\n")
  (emit "- `" (key "suggest-take-line") "` — take its next **line**; the rest stays\n")
  (emit "- type what it says — the rest stays\n")
  (emit "- type anything else — it goes, and another is asked for\n")
  (emit "- `C-g`, `Escape`, moving or clicking — it goes\n\n")
  (emit "With none showing, `TAB` completes and indents as ever.\n\n")
  (emit "## What to trust\n\n")
  (emit "- **What you see is what is inserted**: unwrapped, fitted to the brackets already\n"
        "  in the buffer, and indented as the editor indents.\n")
  (emit "- **Nothing compiles it.** In Scheme the reader reads it before it shows; in Rust\n"
        "  its brackets and strings are checked, and no more.\n")
  (emit "- **It is a guess.** `TAB`'s completion popup is the exact answer for a name.\n")
  (emit "- **A name nothing defines**: in a Scheme buffer whose sends have somewhere to go,\n"
        "  the echo area names what a suggestion calls that nothing here defines"
        (case *suggest-undefined*
          ((:drop) " — and, as set here, such a suggestion is **not shown**")
          ((:show) " — but that is **turned off** here")
          (else ""))
        ".\n\n")
  (emit "## How it is doing\n\n")
  (emit "- `M-x suggest-status` — the answers' times, how many showed, how many you took.\n")
  (when *suggest-log-file*
    (emit "- `" *suggest-log-file* "` — a line for each answer, each one shown and each one\n"
          "  taken. None of your text is in it.\n"))
  (emit "\n## Settings\n\n")
  (emit "In your `init.scm`, as `(set! *suggest-delay* 500)`:\n\n")
  (for-each
    (lambda (row) (emit "- `" (car row) "` — " (cadr row) " (now `" (caddr row) "`)\n"))
    (list (list "*suggest-delay*" "ms of no typing before one is asked for" (number->string *suggest-delay*))
          (list "*suggest-lines*" "the most lines an answer is asked to be" (number->string *suggest-lines*))
          (list "*suggest-stop-lines*" "where an answer that runs on anyway is stopped; 0 for never" (number->string *suggest-stop-lines*))
          (list "*suggest-pass-closers*" "with all of one taken, the cursor goes past the closing brackets after it on its line"
                (if *suggest-pass-closers* "#t" "#f"))
          (list "*suggest-undefined*" "a suggestion calling a name nothing defines: `:note` it, `:drop` it, or `:show` it unremarked"
                (string-append ":" (keyword->string *suggest-undefined*)))
          (list "*suggest-languages*" "the languages it applies in" (string-join *suggest-languages* " "))
          (list "*suggest-model*" "the model" *suggest-model*)
          (list "*suggest-model-args*" "its flags — thinking off is what makes it answer in time" (string-join *suggest-model-args* " "))))
  (emit "\nIf it turns itself off, the echo area says why: no `claude` to run, or a model your\nlogin does not offer.\n")
  (get-output-string out))

(define (suggest-help)
  "How to use suggestions as you type — every key and setting, as they are
  now — as a page in the editor (q closes it): C-h s. It is part of vi's
  :help too."
  (show-markdown-doc "*suggestions*" (suggest-help-markdown))
  (echo "suggestions — q closes it"))
(bind-key "C-h s" 'suggest-help)
(set! *help-pages* (append *help-pages* (list suggest-help-markdown)))
