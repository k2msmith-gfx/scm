;## 27-lisp.scm — Common Lisp, through SBCL (docs/sbcl-plan.md, L3). A Lisp
;## buffer highlights, indents and edits by expression as Common Lisp
;## (edit's language/lisp.rs), and its sends go to an SBCL the editor starts
;## — not to this image, which is scm's. That SBCL runs edit/sbcl/serve.lisp,
;## which speaks scm's REPL protocol, so the socket backend (14-remote) is
;## its backend: C-M-x answers `=> F`, an error its message and calls, and
;## completion and describe read the live SBCL.
;##
;## PACKAGES are the buffer's, as SLIME's are: a send is read and evaluated
;## in the package of the nearest (in-package …) above it — found in the
;## text here (%lisp-package), and handed to the server's edit-serve:in. The
;## REPL panel's lines are evaluated in the REPL's own package, which an
;## (in-package …) typed there changes, and its prompt says which.
;##
;## AN ERROR IS A BREAK (L7), as at SBCL's own prompt: the send answers its
;## message, and the restarts are listed under it; the connection is then
;## inside the error, a level deeper (the prompt says `CL-USER[1]> `), and
;## what the REPL — or a buffer — sends evaluates there. A restart's number
;## takes it (one that wants a value asks for the value's form next, or
;## takes it on the line: `1 42`), `:abort` gives the innermost send up and
;## `:top` all of them. C-h e shows the calls with their locals.
;##
;## SINGLE KEYS IN A BREAK (Kevin, 2026-12-12: "quick single stroke commands
;## for the debugger"), as SLIME's debugger has: at the REPL's prompt, while
;## its line is empty, a digit takes that restart, a aborts, q goes to the
;## top, c continues, r retries, and e shows the calls (C-h e) — no RET. Any
;## other key types as before; a line that has to start with one of these
;## (a local named `a`) starts with a space.

(define *sbcl-program* "sbcl")   ; what sbcl-start runs
; Which server SBCL runs (docs/swank-plan.md): swank, the Lisp half of
; SLIME (30-swank), or serve -- serve.lisp's own protocol over 14-remote's
; client, until W9 takes it out. Read when SBCL starts.
(define *sbcl-server* 'swank)
(define (swank-server?) (eq? *sbcl-server* 'swank))
(define *sbcl-init* #t)          ; load ~/.sbclrc (Quicklisp and the rest)? (D1)
(define *sbcl-repl-package* "CL-USER")
(define *sbcl-level* 0)          ; how many breaks deep the connection is
(define *sbcl-asking* #f)        ; the restart waiting for its value's form
(define *sbcl-restarts* '())     ; the innermost break's restarts, as listed ("[NAME] text")

(define (sbcl-args)
  ; serve.lisp, loaded as source, on the address. --disable-debugger: an
  ; init file that breaks exits rather than waiting at a debugger prompt
  ; nobody can see.
  (append (list "--noinform" "--disable-debugger")
          (if *sbcl-init* '() (list "--no-userinit"))
          (list "--load" (%edit-path "sbcl/serve.lisp") "--end-toplevel-options" "{addr}")))

; SBCL is a backend as scm, lux and Guile are (14-remote): remote-start
; offers it, it is the one backend while it runs -- the REPL is its REPL --
; and remote-stop stops it. Its backend is lisp-backend's, and a fresh one
; starts at CL-USER, no break deep.
(define-scheme! "sbcl" (lambda () *sbcl-program*) sbcl-args "lisp")
(hash-table-set! *backend-kinds* "sbcl" (lambda (conn) (lisp-backend conn)))
(hash-table-set! *backend-started* "sbcl"
  (lambda ()
    (set! *sbcl-repl-package* "CL-USER")
    (set! *sbcl-level* 0)
    (set! *sbcl-asking* #f)
    (set! *sbcl-restarts* '())))

(define (sbcl-conn)
  "The connection to SBCL while it runs as the backend, else #f."
  (and (equal? *remote-kind* "sbcl") (remote-running)))

(define (sbcl-running?) (and (sbcl-conn) #t))

(define (sbcl-sends-running)
  ; How many sends and REPL lines SBCL has not answered yet: over Swank,
  ; one answered with its break is the break's, not running.
  (if (swank-server?) (swank-unanswered) (%remote-running (sbcl-conn))))

(define (sbcl-idle?)
  ; Can SBCL be asked something now? Over Swank always -- a question runs
  ; on a worker of its own; over serve.lisp, only with nothing running.
  (or (swank-server?) (zero? (%remote-running (sbcl-conn)))))

(define (sbcl-start)
  "Start SBCL as the backend, or answer the one running — M-x sbcl-start,
(remote-start \"sbcl\"). The first send from a Lisp buffer starts it too.
The one running stops first; M-x remote-stop stops it."
  (or (sbcl-conn)
      (begin
        (start-backend "sbcl")
        (or (sbcl-conn) (error "sbcl did not start")))))

(define (sbcl-stop)
  "Stop SBCL, when it is the backend — M-x remote-stop."
  (when (sbcl-conn) (remote-stop)))

(define (sbcl-restart)
  "Stop the SBCL and start a fresh one — everything sent to it is gone."
  (sbcl-stop)
  (sbcl-start))

; ── The buffer's package ───────────────────────────────────────────────────
; A file read before any (in-package …) of its own is read in the package
; its loader gives it, which the file may not say: cl-ray's scene files have
; none, and its `cl-ray` command loads them in CL-RAY-USER, so in CL-USER
; their verbs name nothing and neither complete nor show their arguments
; (Kevin, 2026-12-12). Where a file starts is, in order: the package its
; first line names as Emacs's does, `;;; -*- Package: CL-RAY-USER -*-`;
; the package of the first rule here whose directory holds the file,
; (DIRECTORY . PACKAGE), the directory as written (`~` is home); else
; CL-USER. A rule for user config: (set! *lisp-file-packages* (cons
; '("~/devel/cl-ray/scenes/" . "CL-RAY-USER") *lisp-file-packages*)).
(define *lisp-file-packages* '())

(define (lisp-mode-line-package text)
  ; The Package: of TEXT's first line's -*- … -*-, upper case, else #f:
  ; `Package: CL-RAY-USER`, `package: #:cl-ray-user;` and `Package: :foo`.
  (let* ((nl (string-contains text "\n"))
         (line (string-downcase (substring text 0 (or nl (string-length text)))))
         (n (string-length line))
         (open (string-contains line "-*-"))
         (key (and open (string-contains line "package:" open))))
    (and key
         (let* ((from (let skip ((i (+ key 8)))
                        (if (and (< i n) (memv (string-ref line i) '(#\space #\tab))) (skip (+ i 1)) i)))
                (end (let scan ((i from))
                       (if (or (= i n)
                               (memv (string-ref line i) '(#\; #\space #\tab))
                               (string-prefix? "-*-" (substring line i n)))
                           i
                           (scan (+ i 1)))))
                (name (substring line from end))
                (name (cond ((string-prefix? "#:" name) (substring name 2 (string-length name)))
                            ((string-prefix? ":" name) (substring name 1 (string-length name)))
                            (else name))))
           (and (not (string=? name "")) (string-upcase name))))))

(define (lisp-file-package)
  ; The package the active buffer's file starts in: see above.
  (or (lisp-mode-line-package (%text (%editor-text (editor-pane-id))))
      (let ((path (buffer-path (%editor-active-buffer (editor-pane-id)))))
        (and path
             (let loop ((rules *lisp-file-packages*))
               (match rules
                 (() #f)
                 (((dir . pkg) . rest)
                   (let ((dir (expand-home dir)))
                     (if (string-prefix? (if (string-suffix? "/" dir) dir (string-append dir "/")) path)
                         pkg
                         (loop rest))))))))
      "COMMON-LISP-USER"))

(define (lisp-buffer-package)
  ; The package a send from the point is read in: the nearest
  ; (in-package …) above it, else the one the file starts in.
  (let ((at (%editor-cursor (editor-pane-id))))
    (or (%lisp-package (%editor-text (editor-pane-id)) (car at) (cadr at)) (lisp-file-package))))

(define (lisp-ask-package)
  ; Where a name is asked about: at the REPL's line, the REPL's package (an
  ; in-package typed there moves it); else the buffer's at the point.
  (if (*at-repl?*) *sbcl-repl-package* (lisp-buffer-package)))

(define (lisp-string s)
  ; S as a Common Lisp string literal: only \ and " are escaped there.
  (string-append "\""
                 (apply string-append
                        (map (lambda (c) (case c ((#\\) "\\\\") ((#\") "\\\"") (else (string c))))
                             (string->list s)))
                 "\""))

(define (lisp-call fn . args)
  ; "(edit-serve:FN \"arg\" …)" — a call into the server's own package.
  (string-append "(edit-serve:" fn
                 (apply string-append (map (lambda (a) (string-append " " (lisp-string a))) args))
                 ")"))

; A send from a buffer runs in that buffer's package; a whole buffer or a
; file starts where its text starts, in the package the file starts in
; (CL-USER unless it says otherwise), until its own in-package.
(hash-table-set! *language-send-wrap* "lisp"
  (lambda (run label)
    ; Which file's forms these are, for the warnings said of them (L6).
    (let ((path (buffer-path (%editor-active-buffer (editor-pane-id)))))
      (when path (set! *lisp-sends* (append *lisp-sends* (list (cons path run))))))
    ; How SBCL takes it (swank-plan D2): edit-serve:send's MODE, and the
    ; file, which what is compiled is said to come from.
    (lisp-call "in"
               (if (member label '("buffer" "file" "compile-buffer" "compile-file")) (lisp-file-package) (lisp-buffer-package))
               run
               (lisp-send-mode label)
               (or (buffer-path (%editor-active-buffer (editor-pane-id))) "")
               ; Where RUN begins in the buffer (its first place: a send is
               ; the text at the point, so the same text above it is rare).
               (number->string (or (string-contains (%editor-text (editor-pane-id)) run) 0)))))

(define (lisp-send-mode label)
  ; C-M-x compiles a def-form and evaluates anything else (D2); C-c C-c,
  ; C-c M-c and C-c C-k compile; C-c C-p pretty-prints; the rest evaluate.
  (cond ((equal? label "defun") "defs")
        ((member label '("compile" "compile-region" "compile-buffer")) "compile")
        ((equal? label "pprint") "pprint")
        (else "eval")))

; ── The compiler's warnings, marked at their forms (L6) ────────────────────
; What SBCL's compiler says of a form as it is sent — an undefined
; function, a wrong count of arguments, an unused variable — comes back
; with the answer (the transcript shows it under the send), each warning
; with where its form began in the text sent. %lisp-warned marks the
; buffer at those forms' heads, in the warning ink, and every form sent
; loses its old marks: a mark stays until its form is sent again clean,
; following its defun as the text around it moves. M-g n goes to them.
(define *lisp-sends* '())        ; ((path . run) …): sends not yet answered, oldest first

(define (lisp-warned! sent r)
  (%lisp-warned (car sent) (cdr sent) (%alist-ref r :warning-at '()) (%alist-ref r :warnings '())))

(define (lisp-ask conn call)
  ; CALL's value, READ — the server's helpers answer lists of strings —
  ; or #f when SBCL is busy, will not say, or says something unreadable.
  ; Nor while a restart waits for its value: what is sent next IS the
  ; value, and a question asked then (the REPL's hint, as the value is
  ; typed) would be taken for it.
  ; Busy with the reader's check of the buffer (below) is not busy: that
  ; is milliseconds, and the question waits behind it. Refused, the
  ; argument hint went missing at random as a form was typed -- the check
  ; follows every edit (found by tests/sbcl_harness.rs, 2026-12-12).
  ; Over Swank a question runs on a worker of its own: never behind a
  ; send, and never taken for a value Swank waits for.
  (if (swank-server?)
      ; A request's form is read by Swank in a package that uses no other
      ; (W1): a call into a package names it; plain Common Lisp is read in
      ; CL-USER by edit-serve::evaluated.
      (swank-ask conn (if (any (lambda (p) (string-prefix? p call)) '("(edit-serve:" "(swank" "(cl:"))
                          call
                          (string-append "(edit-serve::evaluated " (lisp-string call) ")")))
      (and (not *sbcl-asking*)
           (let ((n (%remote-running conn)))
             (or (zero? n) (and %sbcl-reading (= n 1))))
           (guard (e (#t #f))
             (let ((r (%remote-eval conn call #f 5)))
               (and (eq? (%alist-ref r :status #f) 'ok)
                    (read (open-input-string (%alist-ref r :value "NIL")))))))))

(define (lisp-true? x)
  ; A Lisp T as it comes back: T read from serve.lisp's text, #t over Swank.
  (or (eq? x 'T) (eq? x #t)))

(define (lisp-said x)
  ; A Lisp answer as the shell takes it: NIL and "" are nothing (NIL read
  ; from serve.lisp's text, () over Swank).
  (and x (not (eq? x 'NIL)) (not (null? x)) (not (equal? x "")) x))

(define (sbcl-prompt)
  ; CL-USER> at the top, CL-USER[2]> two breaks down, and the restart's
  ; name while it waits for a value: `USE-VALUE value> `.
  (cond (*sbcl-asking*
          (let ((close (string-contains *sbcl-asking* "]")))
            (string-append (if close (substring *sbcl-asking* 1 close) "restart") " value> ")))
        ((zero? *sbcl-level*) (string-append *sbcl-repl-package* "> "))
        (else (string-append *sbcl-repl-package* "[" (number->string *sbcl-level*) "]> "))))

(define (sbcl-heard! r)
  ; An eval's answer says where the connection is now: its break level,
  ; the restart waiting for a value, the package the REPL reads in. A break
  ; it entered lists its restarts, numbered, under the error.
  (let ((level (%alist-ref r :level 0)))
    ; A level not entered now is an outer break, whose restarts were not
    ; said again: a number still takes one, c and r cannot name one.
    (unless (= level *sbcl-level*) (set! *sbcl-restarts* '()))
    (set! *sbcl-level* level))
  (set! *sbcl-asking* (%alist-ref r :asking #f))
  (set! *sbcl-repl-package* (%alist-ref r :package *sbcl-repl-package*))
  (let ((restarts (%alist-ref r :restarts '())))
    (unless (null? restarts)
      (set! *sbcl-restarts* restarts)
      (let loop ((rs restarts) (i 0))
        (unless (null? rs)
          (*transcript-append* (string-append "  " (number->string i) ": " (car rs)) :dim)
          (loop (cdr rs) (+ i 1))))
      (*transcript-append*
        (string-append "  break " (number->string *sbcl-level*)
                       ": at an empty prompt a digit takes its restart, a aborts, q to top, c continue, r retry, e the calls;"
                       " anything else evaluates in the error")
        :dim)
      (echo "error: " (%alist-ref r :message "") "   — break " (number->string *sbcl-level*)
            ": a restart's number at the REPL (C-c C-z), or a to abort")))
  ; (The standalone's REPL panel; a host without one has no prompt to
  ; redraw.)
  (guard (e (#t #f))
    (when (%editing-pane? 2) (%edit! :prompt (repl-prompt)))))

(define (sbcl-restart-named name)
  ; The number of the innermost break's restart NAME ("CONTINUE"), or #f.
  (let loop ((rs *sbcl-restarts*) (i 0))
    (cond ((null? rs) #f)
          ((string-prefix? (string-append "[" name "]") (car rs)) i)
          (else (loop (cdr rs) (+ i 1))))))

(define (sbcl-break-key key)
  "(sbcl-break-key KEY)  ->  a line to submit, a procedure to run, or #f

What a single key does at the REPL's empty prompt while SBCL is in a
break: a digit takes that restart, a aborts the innermost send (:abort), q
gives every send up (:top), c and r take CONTINUE and RETRY when the break
has them, e shows the calls and their locals. #f for any other key, and
outside a break or while a restart waits for its value."
  (and (positive? *sbcl-level*)
       (not *sbcl-asking*)
       (cond ((and (= (string-length key) 1) (char-numeric? (string-ref key 0))) key)
             ((equal? key "a") ":abort")
             ((equal? key "q") ":top")
             ((equal? key "e") view-last-error)
             ((assoc key '(("c" . "CONTINUE") ("r" . "RETRY")))
               => (lambda (named)
                    (let ((n (sbcl-restart-named (cdr named))))
                      (if n
                        (number->string n)
                        (lambda () (echo "this break has no " (cdr named) " restart"))))))
             (else #f))))

(define (lisp-backend conn)
  "A Lisp buffer's backend at the SBCL on CONN: the socket backend, with
completion and describe asked in the buffer's package, the REPL's prompt
its package's and its break level, a break's restarts listed under its
error, and a REPL line whole when its brackets close."
  (let ((base (if (swank-server?) (swank-base conn) (remote-backend conn "sbcl"))))
    (append
      (list (cons :eval-async
                  (lambda (src k)
                    ; A buffer's send (wrapped above): its entry, and any older
                    ; one that never reached here (a send that failed first).
                    (let ((sent (and (string-prefix? "(edit-serve:in " src)
                                     (let loop ()
                                       (match *lisp-sends*
                                         (() #f)
                                         ((s . rest)
                                           (set! *lisp-sends* rest)
                                           (if (string-contains src (lisp-string (cdr s))) s (loop))))))))
                      ((backend-op base :eval-async)
                       src
                       (lambda (r) (k r) (sbcl-heard! r) (set! *lisp-hints-last* (cons #f '())) (when sent (lisp-warned! sent r) (lisp-after-send! (cdr sent) r)))))))
            (cons :complete
                  (lambda (prefix)
                    (let ((names (lisp-ask conn (lisp-call "complete-in" (lisp-ask-package) prefix))))
                      (if (list? names) (filter string? names) '()))))
            (cons :doc
                  (lambda (name)
                    (let ((d (lisp-ask conn (lisp-call "describe-in" (lisp-ask-package) name))))
                      (and (pair? d) (lisp-said (caddr d))))))
            (cons :signature
                  (lambda (name)
                    (let ((d (lisp-ask conn (lisp-call "describe-in" (lisp-ask-package) name))))
                      (and (pair? d) (lisp-said (cadr d))))))
            (cons :prompt sbcl-prompt)
            (cons :whole? %lisp-complete?))
      (filter (lambda (op) (not (memq (car op) '(:eval-async :complete :doc :signature)))) base))))

; A Lisp buffer's backend: the SBCL, started on its first send. When SBCL
; cannot start, the send FAILS, saying why — it must not fall through to
; this image, where Common Lisp would be read as Scheme.
(hash-table-set! *language-backends* "lisp"
  (lambda ()
    (define (started)
      (guard (e (#t (unavailable-backend "sbcl" e)))
        (lisp-backend (sbcl-start))))
    (define (also) (list (cons :prompt sbcl-prompt) (cons :whole? %lisp-complete?)))
    (let ((buf (%editor-active-buffer (editor-pane-id))))
      (cond ((sbcl-running?) (started))
            ((not *ask-backend-on-send*) (on-first-send "sbcl" started (also)))
            ; Answered no: its sends say how to start one.
            ((hash-table-ref/default *backend-answered* buf #f)
              (let ((no (lambda () (send-failed "no Lisp running — M-x sbcl-start starts SBCL"))))
                (append (list (cons :name "sbcl (not running)")
                              (cons :eval (lambda (src) (no)))
                              (cons :eval-async (lambda (src k) (k (no)))))
                        (also))))
            ; The first send asks (14-remote, Kevin 2026-11-23).
            (else
              (let ((ask (lambda (src k)
                           (read-minibuffer
                             "Start sbcl? (y/n) "
                             (lambda (ans)
                               (if (member (string-downcase (string-trim-both ans)) '("y" "yes"))
                                 (start-for-send "sbcl" src k)
                                 (begin
                                   (hash-table-set! *backend-answered* buf #t)
                                   (k (send-failed "not sent — no Lisp running; M-x sbcl-start starts SBCL")))))
                             :plain))))
                (append (list (cons :name "sbcl (not running)")
                              (cons :eval-async ask)
                              (cons :eval (lambda (src) (send-failed "no Lisp running — M-x sbcl-start starts SBCL"))))
                        (also))))))))

; Completion, the argument hint and the REPL's TAB ask the SBCL that is
; running, and start none to ask. With none running a Lisp buffer offers
; its own words and no signatures: this image's names are scm's, and mean
; nothing in Common Lisp.
(hash-table-set! *language-running* "lisp"
  (lambda ()
    (if (sbcl-running?)
        (lisp-backend (sbcl-conn))
        (list (cons :name "sbcl (not running)")
              (cons :complete (lambda (prefix) (buffer-words (%editor-text (editor-pane-id)) "-*+!?<>=/%&:")))
              (cons :doc (lambda (name) #f))
              (cons :signature (lambda (name) #f))))))

; ── What the suggester is told (28-suggest) ───────────────────────────────
; A model knows Common Lisp and nothing of what is loaded into the SBCL:
; asked to go on with `(add-sphere `, it guessed at cl-ray's arguments
; (Kevin, 2026-12-12). The SBCL that is running knows them, so a request
; from a Lisp buffer carries, as the running Lisp has them, the signatures
; of the names in play there: the form the cursor is in (with all of its
; documentation, a verb's parameter block), the names the word being typed
; begins, and the operators called above the cursor, the nearest first.
; None of the standard language's (the model has those), none when no SBCL
; runs or it is busy, and nothing is started to ask.
(define *lisp-suggest-hints* 30)   ; at most this many names; 0 sends none

(define (lisp-called-names text)
  ; The names TEXT calls, `(name`, the last called first, each once.
  (define (name-char? c)
    (not (or (char-whitespace? c) (memv c '(#\( #\) #\' #\" #\` #\, #\; #\|)))))
  (define n (string-length text))
  (let loop ((i 0) (out '()))
    (let ((open (let find ((j i)) (cond ((>= j n) #f) ((char=? (string-ref text j) #\() j) (else (find (+ j 1)))))))
      (if (not open)
          (lisp-distinct out)
          (let ((end (let scan ((j (+ open 1)))
                       (if (and (< j n) (name-char? (string-ref text j))) (scan (+ j 1)) j))))
            (let ((name (substring text (+ open 1) end)))
              (loop end
                    (if (and (> (string-length name) 1)
                             (not (char-numeric? (string-ref name 0)))
                             (not (memv (string-ref name 0) '(#\: #\# #\& #\.))))
                        (cons (string-downcase name) out)
                        out))))))))

(define (lisp-suggest-hints before)
  ; What a request from a Lisp buffer says of the running Lisp: a list of
  ; "signature\ndocumentation" strings, or '().
  (or (and (> *lisp-suggest-hints* 0)
           (sbcl-running?)
           (sbcl-idle?)
           (let* ((pkg (lisp-ask-package))
                  (head (let ((h (if (*at-repl?*) (form-head-before before) (%editor-head (editor-pane-id)))))
                          (and h (string-downcase (%text h)))))
                  (word (substring before (editor-token-start before (string-length before)) (string-length before)))
                  (begun (if (>= (string-length word) 2)
                             (let ((names (lisp-ask (sbcl-conn) (lisp-call "complete-in" pkg word))))
                               (if (list? names) (take-at-most (filter string? names) 12) '()))
                             '()))
                  (tail (substring before (max 0 (- (string-length before) *suggest-send-before*)) (string-length before)))
                  (names (take-at-most (lisp-distinct
                                         (append (if head (list head) '()) begun (lisp-called-names tail)))
                                       *lisp-suggest-hints*))
                  (key (string-append pkg " " (string-join names " ")))
                  (said (cond ((null? names) '())
                              ((equal? key (car *lisp-hints-last*)) (cdr *lisp-hints-last*))
                              (else (let ((said (lisp-ask (sbcl-conn) (lisp-call "hints-in" pkg (string-join names " ") "1"))))
                                      (and (list? said)
                                           (let ((said (filter string? said)))
                                             (set! *lisp-hints-last* (cons key said))
                                             said)))))))
             said))
      '()))

; The last names asked of and what was said: typing within one form asks
; the same, and a send (which may define something) forgets it.
(define *lisp-hints-last* (cons #f '()))

; A keyword answered straight after a word: the model is asked to begin
; with a blank there and does not always (2026-12-12, the real one, after
; `(add-ball`: `:at '(0 0 0) :radius 1`, which taken read as a symbol AT of
; a package ADD-BALL). Glued is right only after a package's name --
; `alexandria` and `:when-let` -- and the running SBCL knows its packages,
; so the blank goes in unless the word names one there. With no SBCL to
; ask, it goes in: a verb and its keywords are what is usually typed.
(define (lisp-keyword-spacing before text)
  "TEXT, an answer to be inserted after BEFORE, with a blank put before a
  leading `:` that would otherwise join the word before it, unless that
  word names a package the running SBCL has."
  (let* ((n (string-length before))
         (last (and (positive? n) (string-ref before (- n 1)))))
    (if (and (positive? (string-length text))
             (char=? (string-ref text 0) #\:)
             last
             (not (char-whitespace? last))
             (not (memv last '(#\( #\[ #\' #\` #\, #\# #\: #\|))))
        (let ((word (substring before (editor-token-start before n) n)))
          (if (and (sbcl-running?)
                   (lisp-true? (lisp-ask (sbcl-conn) (string-append "(cl:and (cl:find-package " (lisp-string (string-upcase word)) ") cl:t)"))))
              text
              (string-append " " text)))
        text)))

(define (take-at-most xs n)
  (if (> (length xs) n) (take xs n) xs))

(define (lisp-distinct xs)
  ; XS without its repeats, each where it first comes.
  (let ((seen (make-hash-table equal?)))
    (filter (lambda (x) (if (hash-table-ref/default seen x #f) #f (begin (hash-table-set! seen x #t) #t))) xs)))

; ── SBCL's reader reads Lisp buffers (L4) ──────────────────────────────────
; The kernel marks a Lisp buffer's brackets itself (language/lisp.rs); what
; else SBCL's reader cannot read — `#\notachar`, a package that does not
; exist, a string never closed — is asked of the SBCL that is running, as
; 15-guile asks Guile: the kernel keeps each Lisp file's newest text
; (%read-pending), this puts it to edit-serve:read-check when SBCL is idle,
; and the answer comes back a mark (%read-result). It reads each form in the
; package of the in-package before it, evaluates nothing, and leaves no
; symbol behind. None is started to ask; one question at a time; none while
; a restart waits for its value, which would take the question for it.
(define *sbcl-read-check* #t)    ; #f: brackets only
(define %sbcl-reading #f)        ; a question is out

(define (sbcl-read-poll)
  ; Put the next changed Lisp buffer to SBCL, when SBCL can take it.
  ; Only with nothing of the user's running, nor held in a break: the
  ; check waits for SBCL's evaluation lock (serve.lisp's *eval-lock*).
  ; Not in an image edit attached to (W8): the check locks every package
  ; for a moment, which the program's own threads would trip on.
  (when (and *sbcl-read-check* (not %sbcl-reading) (not *sbcl-asking*)
             (sbcl-running?) (not (swank-attached?)) (zero? (sbcl-sends-running)) (zero? *sbcl-level*))
    (and-let* ((next (%read-pending "lisp")))
      (let ((path (car next)) (version (cadr next)) (text (caddr next)))
        (define (heard said)
          (set! %sbcl-reading #f)
          (if (and (pair? said) (= (length said) 3))
              (%read-result path version (car said) (cadr said) (caddr said))
              (%read-result path version #f #f ""))
          ; The next one waiting, or this one again if it has changed.
          (sbcl-read-poll))
        (guard (e (#t (set! %sbcl-reading #f)))
          (set! %sbcl-reading #t)
          (if (swank-server?)
              (swank-ask-async (sbcl-conn) (lisp-call "read-check" text) heard)
              (hash-table-set! *remote-callbacks*
                (cons (sbcl-conn) (%remote-eval-async (sbcl-conn) (lisp-call "read-check" text) #f))
                (lambda (r)
                  (heard (and (eq? (%alist-ref r :status #f) 'ok)
                              (guard (e (#t #f)) (read (open-input-string (%alist-ref r :value "T"))))))))))))))

(%read-watch "lisp")
(set! *wake-hooks* (cons sbcl-read-poll *wake-hooks*))

;; ── M-. (L5) ──────────────────────────────────────────────────────────────
;; Where a name is defined, from two places: the project's Lisp files as
;; they stand (%lisp-definitions — every `def…` form naming it, under the
;; nearest directory above with a .asd or .git; the buffer on screen as it
;; is, saved or not), which knows code SBCL was SENT, since SBCL keeps no
;; file for a form evaluated from a string; and, when SBCL is running and
;; idle, SBCL itself (sb-introspect), which knows what was LOADED from a
;; file — a Quicklisp library, SBCL's own source. The project's come first;
;; one SBCL names on the same line is not said twice. M-, comes back.
(define (lisp-definition-sites name)
  (let* ((eid (editor-pane-id))
         (path (real-file (buffer-path (%editor-active-buffer eid))))
         ; Every open Lisp buffer that visits a file, as it stands: one
         ; outside this file's project still counts -- a definition sent from
         ; it is known nowhere else (SBCL keeps no file for it). Only the
         ; buffer on screen was passed, and from a scene in scenes/ of a
         ; folder with no .asd or .git, M-. could not reach verbs.lisp, open
         ; beside it (found by tests/sbcl_harness.rs, 2026-12-12).
         (open (filter-map (lambda (b)
                             (let ((p (real-file (%buffer-path eid b))))
                               (and p
                                    (let ((l (%buffer-language eid b))) (and l (equal? (%text l) "lisp")))
                                    (list p (%text (%buffer-text eid b))))))
                           (%buffer-mru eid)))
         (here (if path (%lisp-definitions path name open) '()))
         ; Over Swank, where SBCL says it is defined comes first (W5): what
         ; was compiled from a buffer, or loaded from a file, even never
         ; saved or outside the project.
         (swank (swank-definition-sites name))
         (loaded (if (and (sbcl-running?) (not (swank-server?)))
                     (let ((s (lisp-ask (sbcl-conn) (lisp-call "definitions-in" (lisp-buffer-package) name))))
                       (if (list? s) (filter (lambda (site) (and (list? site) (= (length site) 4))) s) '()))
                     '())))
    (let loop ((sites (append swank here loaded)) (out '()))
      ; Each place once: the same file and line found two ways is one.
      (match sites
        (() (reverse out))
        ((site . rest)
          (loop rest (if (any (lambda (h) (and (equal? (real-file (car h)) (real-file (car site))) (= (cadr h) (cadr site)))) out)
                         out
                         (cons site out))))))))

(hash-table-set! *language-definitions* "lisp" lisp-definition-sites)

; What a send reads from a Lisp buffer: the top-level form at the point and
; the expression before it, off Common Lisp's own tokens — `|a (b|` is one
; symbol, and `#+sbcl (f)` one form.
(define-language-forms! "lisp"
  (lambda (text)
    (let ((at (%editor-cursor (editor-pane-id))))
      (%lisp-form-at text (car at) (cadr at))))
  (lambda (text)
    (let ((at (%editor-cursor (editor-pane-id))))
      (%lisp-form-before text (car at) (cadr at)))))

(define (lisp-mode)
  "Treat this buffer as Common Lisp — M-x lisp-mode: Common Lisp's
highlighting and indentation, and sends evaluate in an SBCL the editor
starts. A .lisp, .lsp, .cl or .asd file is set so when opened."
  (%editor-set-language (editor-pane-id) "lisp")
  (echo "lisp mode — sends go to SBCL"))

(define (lisp-text? path text)
  "Is the file at PATH Common Lisp, by its name?"
  (and path (any (lambda (ext) (string-suffix? ext path)) '(".lisp" ".lsp" ".cl" ".asd"))))

(add-language-detector! "lisp" lisp-text?)

; ── The rest of SLIME's sends (docs/swank-plan.md, "The sends") ─────────────
; C-M-x, C-x C-e, C-c C-r, C-c C-b and C-c C-l are 08-sends' for every
; language; what a Lisp buffer adds is here. Compiling is Swank's own
; (`swank-compile-string`, as SLIME's C-c C-c), so over `serve.lisp` these
; evaluate instead.

(define (lisp-buffer-active?)
  (let* ((eid (editor-pane-id)) (l (%buffer-language eid (%editor-active-buffer eid))))
    (and l (equal? (%text l) "lisp"))))

(define (lisp-span which)
  ; The top-level form at the point (top) or the expression before it
  ; (before), as (start end) in the text, or #f.
  (let ((text (%editor-text (editor-pane-id))))
    (if (eq? which 'top)
        (editor-topform-at text (editor-point text))
        (editor-form-before text (editor-point text)))))

(define (lisp-send-span which label)
  (let ((text (%editor-text (editor-pane-id))) (span (lisp-span which)))
    (if span
        (eval-owning (substring text (car span) (cadr span)) (car span) label)
        (echo (if (eq? which 'top) "no top-level form at point" "no expression before point")))))

(define (lisp-compile-defun)
  "Compile the top-level form at the point and load it -- SLIME's C-c C-c.
  The compiler's notes mark the form (M-g n goes to them); its value is
  the name it defines."
  (lisp-send-span 'top "compile"))

(define (lisp-compile-region)
  "Compile the selected text and load it -- C-c M-c."
  (let ((sel (%editor-act (editor-pane-id) "copy")))
    (if sel
        (let ((at (selection-start (%editor-text (editor-pane-id)) sel)))
          (if at (eval-owning sel at "compile-region") (editor-send sel "compile-region")))
        (echo "no selection"))))

(define (lisp-compile-and-load-buffer)
  "Compile this buffer's text as its file would be compiled, and load it --
  C-c C-k. Unsaved edits included: what is compiled is what you see."
  (*before-run-file*)
  (eval-owning (%editor-text (editor-pane-id)) 0 "compile-buffer"))

(define (lisp-compile-file-only)
  "Compile this buffer's file to a fasl beside it, and load nothing --
  C-c M-k. The file as saved: say so if the buffer has changes."
  (let* ((eid (editor-pane-id)) (path (buffer-path (%editor-active-buffer eid))))
    (cond ((not path) (echo "this buffer has no file to compile"))
          ((positive? (%editor-dirty? eid)) (echo "the buffer has unsaved changes: C-x C-s, then C-c M-k"))
          (else (editor-send (string-append "(cl:compile-file " (lisp-string path) ")") "compile-file")))))

(define (lisp-pprint-eval)
  "Evaluate the expression before the point and pretty-print its value
  into the REPL -- C-c C-p."
  (lisp-send-span 'before "pprint"))

(define (lisp-eval-expression)
  "Evaluate an expression typed in the minibuffer, in the buffer's package
  at the point -- C-c :."
  (read-minibuffer "Eval (Lisp): " (lambda (text) (editor-send text "sexp"))))

(define (lisp-eval-and-insert)
  "Evaluate the expression before the point and insert its value there --
  C-u C-x C-e."
  (let* ((buf (%editor-active-buffer (editor-pane-id)))
         (text (%editor-text (editor-pane-id)))
         (span (lisp-span 'before))
         (wrap (hash-table-ref/default *language-send-wrap* "lisp" #f))
         (backend (backend-of buf))
         (eval-async (backend-op backend :eval-async)))
    (cond ((not span) (echo "no expression before point"))
          ((not eval-async) (echo "no Lisp to evaluate it in"))
          (else
            (eval-async (wrap (substring text (car span) (cadr span)) "sexp")
                        (lambda (r)
                          (if (eq? (%alist-ref r :status #f) 'ok)
                              (%editor-act (editor-pane-id) "paste" (string-append " " (%alist-ref r :value "")))
                              (echo "error: " (%alist-ref r :message "")))))))))

(define (lisp-swank-question what form k)
  ; FORM asked of Swank in the buffer's package, (K value) with its answer.
  (cond ((not (swank-server?)) (echo what " needs SBCL over Swank (*sbcl-server*)"))
        ((not (sbcl-running?)) (echo "SBCL is not running: a send starts it"))
        (else (k (swank-ask (sbcl-conn) form (lisp-buffer-package))))))

(define (lisp-edit-value)
  "Edit a variable's (or any place's) value in the minibuffer and set it --
  C-c E. The value is shown as Lisp text; what you leave is evaluated."
  (read-minibuffer "Edit value of: "
    (lambda (place)
      (lisp-swank-question "editing a value"
        (string-append "(swank:value-for-editing " (lisp-string place) ")")
        (lambda (v)
          (if (string? v)
              (read-minibuffer (string-append place " = ")
                (lambda (new)
                  (lisp-swank-question "editing a value"
                    (string-append "(swank:commit-edited-value " (lisp-string place) " " (lisp-string new) ")")
                    (lambda (ok) (echo place (if ok " set" " was not set")))))
                #f v)
              (echo "no value for " place)))))))

(define (lisp-undefine-function)
  "Undefine the function named at the point -- C-c C-u."
  (let* ((tp (editor-text+point))
         (name (editor-token-around (car tp) (cadr tp))))
    (if (string=? name "")
        (echo "no name at point")
        (lisp-swank-question "undefining" (string-append "(swank:undefine-function " (lisp-string name) ")")
          (lambda (said) (echo (if (string? said) said (string-append "could not undefine " name))))))))

; C-c C-c compiles in a Lisp buffer (SLIME's) and stays eval-defun in any
; other; the rest are Lisp's. Focus-guarded, as 08-sends' are.
(define (lisp-key command)
  (lambda () (if (and (editor-focused?) (lisp-buffer-active?)) (command) #f)))
(bind-key "C-c C-c" (lambda () (if (editor-focused?) (if (lisp-buffer-active?) (lisp-compile-defun) (eval-defun)) #f)))
(for-each (lambda (row)
            (bind-key (car row) (lisp-key (cadr row)))
            (hash-table-set! *editor-key-labels* (car row) (caddr row)))
          (list (list "C-c M-c" lisp-compile-region "lisp-compile-region")
                (list "C-c C-k" lisp-compile-and-load-buffer "lisp-compile-and-load-buffer")
                (list "C-c M-k" lisp-compile-file-only "lisp-compile-file-only")
                (list "C-c C-p" lisp-pprint-eval "lisp-pprint-eval")
                (list "C-c S-;" lisp-eval-expression "lisp-eval-expression")
                (list "C-u C-x C-e" lisp-eval-and-insert "lisp-eval-and-insert")
                (list "C-c S-e" lisp-edit-value "lisp-edit-value")
                (list "C-c C-u" lisp-undefine-function "lisp-undefine-function")))
(hash-table-set! *editor-key-labels* "C-c C-c" "eval-defun, or lisp-compile-defun in a Lisp buffer")
