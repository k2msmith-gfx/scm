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

; The languages the mode applies in (`%buffer-language`'s names). Scheme
; first, and only Scheme until G6.
(define *suggest-languages* '("scheme"))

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
  it is, with one that (#t or #f). While it is on, a pause in a Scheme
  buffer asks for what comes next, which shows dimmed at the cursor: TAB
  takes it, C-g or Escape drops it, typing what it says keeps the rest, and
  anything else replaces it. Off is off at once — what shows goes, what was
  asked is dropped, and nothing more is sent. The choice is kept per
  project and starts off. M-i, M-x suggest-mode, and the mark at the right
  of the strip. Returns the new state."
  (let ((new (if (null? on) (not (suggest-on?)) (and (car on) #t)))
        (language (suggest-language)))
    (*suggest-state-set!* (suggest-project) new)
    (unless new
      (suggest-dismiss)
      (suggest-source :stop))
    (suggest-on?)                                   ; the mark
    (echo (cond ((not new) "suggestions off")
                ((not *suggest-source*) "suggestions on — but nothing is there to ask yet (no *suggest-source*)")
                ((member language *suggest-languages*) "suggestions on — TAB takes one, C-g drops it")
                (else (string-append "suggestions on — but not in a " language
                                     " buffer: only " (string-join *suggest-languages* ", ") " so far"))))
    new))
(bind-key "M-i" 'suggest-mode)

; ── When it asks ───────────────────────────────────────────────────────────
(define (suggest-buffer?)
  ; A buffer the mode applies to: text of one of its languages, with a file.
  (let ((eid (editor-pane-id)))
    (and (member (suggest-language) *suggest-languages*)
         (buffer-path (%editor-active-buffer eid))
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
                               (cons :file (buffer-path (%editor-active-buffer eid)))
                               (cons :language (suggest-language))
                               (cons :before (substring text 0 point))
                               (cons :after (substring text point (string-length text))))))))))

; ── What a model wraps round its answer ────────────────────────────────────
; A chat model asked for bare code does not always give it bare (Kevin,
; 2026-12-02, of the first suggestion he took: "the code inserted was in
; single quotes … so it didn't run until I … removed the quotes" — the
; answer had come as `…`, which the reader takes for a quasiquote; three
; answers in four to that request did). So before an answer is shown:
;
;   - a fence's lines go (``` and ```scheme);
;   - a backtick at each end goes — no code both starts and ends with one;
;   - closing brackets the buffer already has go: the answer may close what
;     the form at the cursor leaves open, LESS the closers that follow the
;     cursor on its line, and any more than that at its end are cut.
;
; The rest of G4's trimming — an answer left open, a blank owed before it,
; the editor's own indentation — is not here yet.
(define (suggest-depth text)
  ; How many brackets TEXT opens and does not close (negative: closes more
  ; than it opens), outside strings, `;` comments and #\x characters.
  (let ((n (string-length text)))
    (let loop ((i 0) (depth 0))
      (if (>= i n)
        depth
        (case (string-ref text i)
          ((#\( #\[ #\{) (loop (+ i 1) (+ depth 1)))
          ((#\) #\] #\}) (loop (+ i 1) (- depth 1)))
          ((#\;) (let skip ((j i)) (if (or (>= j n) (char=? (string-ref text j) #\newline)) (loop j depth) (skip (+ j 1)))))
          ((#\") (let skip ((j (+ i 1)))
                   (cond ((>= j n) (loop j depth))
                         ((char=? (string-ref text j) #\\) (skip (+ j 2)))
                         ((char=? (string-ref text j) #\") (loop (+ j 1) depth))
                         (else (skip (+ j 1))))))
          ((#\#) (if (and (< (+ i 1) n) (char=? (string-ref text (+ i 1)) #\\)) (loop (+ i 3) depth) (loop (+ i 1) depth)))
          (else (loop (+ i 1) depth)))))))

(define (suggest-top-form-start before)
  ; Where the top-level form the cursor is in starts: the last bracket in
  ; column 0 of BEFORE.
  (let loop ((i (- (string-length before) 1)))
    (cond ((< i 0) 0)
          ((and (memv (string-ref before i) '(#\( #\[))
                (or (zero? i) (char=? (string-ref before (- i 1)) #\newline)))
           i)
          (else (loop (- i 1))))))

(define (suggest-trim text before after)
  "TEXT, a model's answer to be inserted between BEFORE and AFTER, without
  what it was wrapped in and without closing brackets the buffer already
  has. \"\" when nothing is left."
  (let* ((fenced (string-join (filter (lambda (line) (not (string-prefix? "```" (string-trim-both line))))
                                      (string-split text "\n"))
                              "\n"))
         (n (string-length fenced))
         (bare (if (and (> n 1) (char=? (string-ref fenced 0) #\`) (char=? (string-ref fenced (- n 1)) #\`))
                 (substring fenced 1 (- n 1))
                 fenced))
         ; What the answer may close: the form's open brackets, less the
         ; closers already after the cursor on its line.
         (open (max 0 (suggest-depth (substring before (suggest-top-form-start before) (string-length before)))))
         (following (let loop ((i 0) (k 0))
                      (if (>= i (string-length after))
                        k
                        (case (string-ref after i)
                          ((#\) #\] #\}) (loop (+ i 1) (+ k 1)))
                          ((#\space #\tab) (loop (+ i 1) k))
                          (else k)))))
         (may-close (max 0 (- open following))))
    (let cut ((s bare) (depth (suggest-depth bare)))
      (let ((end (- (string-length s) 1)))
        (cond ((< end 0) "")
              ((>= depth (- may-close)) (if (string=? (string-trim-both s) "") "" s))
              ((memv (string-ref s end) '(#\) #\] #\})) (cut (substring s 0 end) (+ depth 1)))
              ((memv (string-ref s end) '(#\space #\tab #\newline)) (cut (substring s 0 end) depth))
              ; Too many closers, and not at its end: not this trim's to mend.
              (else s))))))

(define (suggest-answer key text)
  "A source's answer to the request it was handed KEY with: TEXT, what to
  insert at the cursor, or #f or \"\" for nothing. It is shown as a ghost
  — trimmed (suggest-trim) — if it is the request last asked and the
  cursor is still where and as it was; otherwise it is dropped. Returns
  whether it shows."
  (and (equal? key *suggest-asked*)
       (begin
         (set! *suggest-asked* #f)
         (match (editor-text+point)
           ((now point)
            (and (string? text)
                 (equal? key (suggest-key point))
                 (suggest-here? now point)
                 (let ((shown (suggest-trim text (substring now 0 point) (substring now point (string-length now)))))
                   (and (positive? (string-length shown))
                        (begin (%editor-set-ghost (editor-pane-id) shown) #t)))))))))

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

; ── The keys ───────────────────────────────────────────────────────────────
(set! *suggest-take*
  (lambda ()
    ; TAB: the whole ghost into the buffer, as one undo step. #f with none
    ; showing, and TAB is then what it was.
    (let* ((eid (editor-pane-id))
           (ghost (and eid (%editor-ghost eid))))
      (and ghost
           (begin
             (suggest-cancel)
             (%editor-act eid "paste" ghost)
             #t)))))

(set! *suggest-dismiss* suggest-dismiss)

; ── A source: `claude`, on the subscription (G3) ───────────────────────────
; The suggester's own process (src/suggest.rs), beside the agent's and
; sharing nothing with it but the login. A host makes it the source:
; (set! *suggest-source* suggest-claude). What is sent and what is asked
; for are as G0 measured them (docs/suggest-plan.md); the answer is shown
; as it comes — trimming and the editor's own indentation are G4.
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
(define *suggest-send-before* 6000)        ; characters before the cursor that are sent
(define *suggest-send-after* 1200)         ; …and after it
(define *suggest-system*
  (string-append
    "You complete code in an editor as the user types. The user sends part of a file with the cursor marked <CURSOR/>.\n"
    "Reply with ONLY the text to insert at the cursor: no explanation, no markdown fence, and nothing that is already before the cursor.\n"
    "Your reply is put into the file exactly as it is: do not wrap it in backticks or quotes.\n"
    "Complete to the end of the top-level form the cursor is in, closing the brackets it leaves open and none that already follow the cursor, and stop there.\n"
    "Use only procedures and keyword arguments that the file shows to exist."))

(define (suggest-prompt request)
  ; What the model is sent for REQUEST: the file's name and language, the
  ; cap on the answer, and the text round the cursor, bounded.
  (let* ((before (%alist-ref request :before ""))
         (after (%alist-ref request :after ""))
         (from (max 0 (- (string-length before) *suggest-send-before*))))
    (string-append
      "file: " (or (%alist-ref request :file #f) "") " (" (%alist-ref request :language "") ")\n\n"
      "Answer with at most " (number->string *suggest-lines*) " lines.\n\n"
      (substring before from (string-length before))
      "<CURSOR/>"
      (substring after 0 (min (string-length after) *suggest-send-after*)))))

(define *suggest-sent* #f)       ; (id . key): the request the process has
(define *suggest-times* '())     ; (ms . thinking-tokens) of each answer, newest first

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
                                 "system" *suggest-system*)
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
        (("text" id text ms thinking)
         (set! *suggest-times* (cons (cons ms thinking) *suggest-times*))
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
  model thought before giving, which is what a slow one is made of."
  (let* ((times (list-sort < (map car *suggest-times*)))
         (n (length times))
         (seconds (lambda (ms) (string-append (number->string (/ (round (/ ms 100.0)) 10.0)) " s")))
         (thought (length (filter (lambda (t) (positive? (cdr t))) *suggest-times*))))
    (echo "suggestions " (if (suggest-on?) "on" "off") " · " *suggest-model*
          (if (zero? n)
            " · no answers yet"
            (string-append " · " (number->string n) " answers, " (seconds (list-ref times (quotient n 2)))
                           " in the middle, " (seconds (list-ref times (- n 1))) " at worst"
                           (if (zero? thought) "" (string-append " · " (number->string thought) " thought first")))))))
