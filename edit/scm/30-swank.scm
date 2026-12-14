;## 30-swank.scm — SBCL through Swank (docs/swank-plan.md, W3). A Lisp
;## buffer's SBCL runs the Lisp half of SLIME, vendored in edit/sbcl/swank,
;## and edit is its client (scm_binding/swank.rs): what 27-lisp does over
;## serve.lisp's protocol, it does here over Swank's, on the same keys, and
;## the editor's own questions (completion, the hint, the read check) run on
;## workers of their own, so they answer while a send runs.
;##
;## serve.lisp is loaded beside Swank as a LIBRARY (W2): its read check,
;## the suggester's hints, describe and with-main-thread are called through
;## Swank, and a buffer's send is its edit-serve:send, which evaluates in
;## the buffer's package and returns the compiler's warnings (L6).
;##
;## ONE STACK OF BREAKS (D3): every send and every REPL line runs on Swank's
;## REPL thread, so an error there is a break the next line evaluates in,
;## as L7 has it. The REPL's commands in a break are the same -- a number
;## takes that restart, :abort, :top, and the single keys at an empty
;## prompt (27-lisp's sbcl-break-key) -- and each becomes Swank's call.
;##
;## A SEND ANSWERS ONCE. A send that breaks is answered with the break (its
;## message, restarts and calls); what it does when a restart lets it
;## finish -- USE-VALUE's value, CONTINUE's -- comes later and is shown in
;## the transcript as a late answer: `=> 43`.
;##
;## (set! *sbcl-server* 'serve) before SBCL starts gives serve.lisp's own
;## protocol back, until W9 takes it out.

(define *swank-contribs*
  '("swank-repl" "swank-arglists" "swank-fuzzy" "swank-c-p-c" "swank-fancy-inspector"
    "swank-sbcl-exts" "swank-indentation" "swank-trace-dialog" "swank-macrostep"
    "swank-package-fu" "swank-asdf"))
(define *swank-start-secs* 120)  ; a first start compiles Swank
(define *swank-ask-secs* 5)      ; how long the editor waits on its own questions

(define (swank-sbcl-args)
  ; SBCL with the vendored Swank, serve.lisp as a library, the REPL's
  ; streams, listening on {port}; the main thread kept for jobs.
  (let* ((home (%swank-home))
         (src (car home))
         (fasl (string-append (cdr home) "/"))
         (serve (%edit-path "sbcl/serve.lisp")))
    (append
      (list "--noinform" "--disable-debugger")
      (if *sbcl-init* '() (list "--no-userinit"))
      (list "--load" (string-append src "/swank-loader.lisp")
            "--eval" (string-append "(setf swank-loader:*fasl-directory* " (lisp-string fasl) ")")
            "--eval" "(swank-loader:init :setup nil)"
            "--eval" (string-append "(swank:swank-require '(" (string-join *swank-contribs* " ") "))")
            "--eval" "(push :edit-serve-compile-only *features*)"
            "--eval" (string-append "(load " (lisp-string serve) ")")
            "--eval" "(setf *features* (remove :edit-serve-compile-only *features*))"
            "--eval" "(setf swank-repl::*listener-eval-function* 'edit-serve::locked-repl-eval)"
            ; Swank's indentation updates are for Emacs, and the thread that
            ; makes them walks every package: it broke on the read check's
            ; scratch package, deleted as it looked (2026-12-13).
            "--eval" "(setf swank::*configure-emacs-indentation* nil)"
            "--eval" "(swank:create-server :port {port} :dont-close t)"
            "--eval" "(edit-serve::run-main-thread-jobs)"))))

(define (swank-log-path)
  (string-append (cdr (%swank-home)) "/../sbcl.log"))

; ── The transport (14-remote) ─────────────────────────────────────────────

(define (swank-start-conn program args dir)
  (let ((conn (%swank-start program args dir (swank-log-path) *swank-start-secs*)))
    (match (%swank-ask conn "(swank-repl:create-repl nil)" "COMMON-LISP-USER" 30)
      ((:ok (pkg prompt)) (set! *sbcl-repl-package* prompt))
      (other (%swank-close conn) (raise (string-append "sbcl: Swank's REPL did not start: " (*show-value* other)))))
    (swank-reset!)
    conn))

(hash-table-set! *backend-transports* "sbcl"
  (list (cons :start (lambda (program args dir)
                       (set! *swank-attached* #f)
                       (if (swank-server?)
                           (swank-start-conn program (swank-sbcl-args) dir)
                           (%remote-start program 0 args dir))))
        (cons :address (lambda (conn) (if (swank-server?) (and (not (%swank-closed conn)) (%swank-address conn)) (%remote-address conn))))
        (cons :close (lambda (conn)
                       (if (swank-server?)
                           (let ((was *swank-attached*))
                             (set! *swank-attached* #f)
                             (%swank-close conn)
                             (and was (string-append "detached from SBCL at " was ", which runs on")))
                           (%remote-close conn))))
        (cons :interrupt (lambda (conn) (if (swank-server?) (swank-interrupt conn) (%remote-interrupt conn))))
        (cons :subscribe (lambda (conn) (unless (swank-server?) (%remote-subscribe conn))))))

; ── Attaching (W8) ────────────────────────────────────────────────────────

(define *swank-version* "2.32")   ; what this client was written against (D1)
(define *swank-attached* #f)      ; "HOST:PORT" while attached to an image edit did not start

(define (swank-load-serve! conn)
  ; serve.lisp into an image edit did not start, sent as text (the image
  ; may be on another machine): what completion, describe, the sends and
  ; the read of a buffer's package are answered by. Compiled only, so its
  ; own listener does not start. #t, or why not.
  (let* ((text (slurp (%edit-path "sbcl/serve.lisp")))
         (form (string-append "(cl:let ((cl:*features* (cl:cons :edit-serve-compile-only cl:*features*)))"
                              " (cl:load (cl:make-string-input-stream " (lisp-string text) ")) cl:t)")))
    (match (%swank-ask conn form "COMMON-LISP-USER" *swank-start-secs*)
      ((:ok #t) #t)
      (other (*show-value* other)))))

(define (sbcl-connect (addr #f))
  "Attach to a Swank some other program started -- a cl-ray rendering, a
  cl-wgpu window, anything that ran `(swank:create-server :port 4005
  :dont-close t)` -- as SBCL, the backend Lisp buffers send to: SLIME's
  slime-connect. Edit's part (serve.lisp) is loaded into it over the
  connection; a Swank other than 2.32 is warned of, not refused. Emacs can
  be attached to the same image at the same time. M-x remote-stop detaches
  and leaves the image running. ~/.slime-secret is sent first, as Swank
  asks, when there is one."
  (cond
    ((not addr) (read-minibuffer "Attach to Swank at: " sbcl-connect #f "127.0.0.1:4005"))
    ((not (swank-server?)) (echo "sbcl-connect needs SBCL over Swank (*sbcl-server* 'swank)"))
    (else
      (echo "attaching to " addr "…")
      (stop-backends)
      (let* ((conn (%swank-connect addr))
             (info (match (%swank-ask conn "(swank:connection-info)" "COMMON-LISP-USER" 10)
                     ((:ok plist) plist)
                     (other (%swank-close conn) (raise (string-append "sbcl-connect: " addr " did not answer as Swank: " (*show-value* other))))))
             (version (plist-get info :version #f)))
        ; The contribs edit asks of: each as the image can, one missing
        ; costing only what it gives.
        (for-each (lambda (c) (%swank-ask conn (string-append "(cl:ignore-errors (swank:swank-require '(" c ")))") "COMMON-LISP-USER" 60))
                  *swank-contribs*)
        (let ((loaded (swank-load-serve! conn)))
          (unless (eq? loaded #t)
            (%swank-close conn)
            (raise (string-append "sbcl-connect: edit's part did not load into " addr ": " loaded))))
        (match (%swank-ask conn "(swank-repl:create-repl nil)" "COMMON-LISP-USER" 30)
          ((:ok (pkg prompt)) (set! *sbcl-repl-package* prompt))
          (other (%swank-close conn) (raise (string-append "sbcl-connect: Swank's REPL did not start: " (*show-value* other)))))
        (swank-reset!)
        (set! *remote* conn)
        (let ((prompt *sbcl-repl-package*))
          (remote-took! "sbcl")             ; resets the package to CL-USER
          (set! *sbcl-repl-package* prompt))
        (set! *swank-attached* addr)
        (swank-prompt-refresh)
        (echo "attached to SBCL at " addr
              (if (equal? version *swank-version*)
                  ""
                  (string-append " -- its Swank is " (if (string? version) version "of no version")
                                 ", this client was written against " *swank-version* ": a call may fail"))
              "; M-x remote-stop detaches and leaves it running")
        conn))))

(define (swank-attached?)
  ; Is the SBCL in use an image edit attached to, not one it started?
  (and *swank-attached* (sbcl-running?) #t))

; ── What is out, and the break ────────────────────────────────────────────

; Each request the shell is owed an answer to: rid -> #(KIND K ANSWERED
; LEVEL). KIND is send (a buffer's), repl (a REPL line), cmd (a break's
; command: a restart, :abort, :top), call (a procedure of its own: the read
; check) or quiet (nothing to say). A send or line ANSWERED with its break
; is parked at that break's LEVEL until it returns.
(define *swank-out* (make-hash-table equal?))

(define (swank-owed)
  "How many answers are still to come that something waits on: a send or
line not yet answered, or one whose break has been left (its return is on
its way); a command not yet seen through; a question of the editor's."
  (let ((n 0))
    (for-each
      (lambda (rid)
        (define o (hash-table-ref *swank-out* rid))
        (when (case (vector-ref o 0)
                ((send repl) (or (not (vector-ref o 2)) (< *sbcl-level* (vector-ref o 3))))
                ((cmd call) (not (vector-ref o 2)))
                (else #f))
          (set! n (+ n 1))))
      (hash-table-keys *swank-out*))
    n))

(define (swank-unanswered)
  (let ((n 0))
    (for-each (lambda (rid)
                (let ((o (hash-table-ref *swank-out* rid)))
                  (when (and (memq (vector-ref o 0) '(send repl)) (not (vector-ref o 2)))
                    (set! n (+ n 1)))))
              (hash-table-keys *swank-out*))
    n))

(define (swank-settle-cmds! (returned #f))
  ; A command is seen through once its break is left, a new one opens, or
  ; a line is asked for -- not by its own answer, which comes first.
  ; RETURNED: this is a break left, and a command going further down (q,
  ; to the top: its LEVEL) waits until the level is there, since leaving
  ; two breaks is two returns.
  (for-each (lambda (rid)
              (let ((o (hash-table-ref/default *swank-out* rid #f)))
                (when (and o (eq? (vector-ref o 0) 'cmd)
                           (or (not returned) (<= *sbcl-level* (vector-ref o 3))))
                  (hash-table-delete! *swank-out* rid))))
            (hash-table-keys *swank-out*)))
(define *swank-repl-values* '())    ; the REPL line's values, as they come, newest first
(define *swank-thread* #f)          ; the thread the innermost break is on, as text
; The innermost break, for the debugger (31-debugger): #(THREAD LEVEL
; MESSAGE TYPE RESTARTS CALLS OPENED CURRENT) -- RESTARTS Swank's ((name
; text) …), CALLS the user's ((index text) …), OPENED index -> locals for
; each call shown open, CURRENT the call the page's keys act on.
(define *swank-dbg* #f)
(define *swank-breaks* '())         ; the open breaks, innermost first: (level message listed)
(define *swank-reading* #f)         ; (thread tag) of a line Swank waits for
(define *swank-restart-value* #f)   ; a value typed with its restart's number: `1 42`
(define *swank-last-restart* #f)    ; the restart just taken, as listed
(define *swank-lines* 0)            ; lines given to a read, counted

(define (swank-reset!)
  (for-each (lambda (k) (hash-table-delete! *swank-out* k)) (hash-table-keys *swank-out*))
  (set! *swank-repl-values* '())
  (set! *swank-thread* #f)
  (set! *swank-breaks* '())
  (set! *swank-dbg* #f)
  (set! *swank-top-package* #f)
  (set! *swank-reading* #f)
  (set! *swank-restart-value* #f)
  (set! *sbcl-level* 0)
  (set! *sbcl-asking* #f)
  (set! *sbcl-restarts* '()))

(define (swank-out! rid kind k (package #f))
  ; PACKAGE: a send's, which its break is in.
  (hash-table-set! *swank-out* rid (vector kind k #f 0 package)))

(define *swank-top-package* #f)

(define *swank-package-names* (make-hash-table equal?))
(define (swank-package-shown conn name)
  ; NAME as a prompt shows it, its shortest name (COMMON-LISP-USER is
  ; CL-USER), asked once.
  (or (hash-table-ref/default *swank-package-names* name #f)
      (let ((short (swank-ask conn (string-append "(edit-serve::shortest-name (cl:or (cl:find-package " (lisp-string name) ") cl:*package*))"))))
        (if (string? short)
            (begin (hash-table-set! *swank-package-names* name short) short)
            name))))     ; the REPL's package before the breaks, while one is open

(define (swank-interrupt conn)
  (%swank-send conn "(:emacs-interrupt :repl-thread)"))

(define (swank-fold text)
  ; A condition's report on one line, as serve.lisp's message-of has it:
  ; SBCL lays "The value~%  5~%is not of type~%  LIST" over several.
  (string-join (filter (lambda (s) (not (string=? s "")))
                       (map string-trim-both (string-split text "\n")))
               " "))

(define (swank-result-base)
  ; What every answer says of where the connection is now (sbcl-heard!).
  (list (cons :level *sbcl-level*)
        (cons :asking *sbcl-asking*)
        (cons :package *sbcl-repl-package*)))

(define (swank-ok value (extra '()))
  (append (list (cons :status 'ok) (cons :value value) (cons :printed value) (cons :output "") (cons :secs 0))
          extra
          (swank-result-base)))

(define (swank-error message (extra '()))
  (append (list (cons :status 'error) (cons :message message) (cons :output ""))
          extra
          (swank-result-base)))

(define (swank-machinery? text)
  ; A frame of Swank's own request machinery, or of the evaluation that
  ; stands between it and the user's form: from here outwards the calls
  ; are not the user's.
  (any (lambda (p) (string-prefix? p text))
       '("(SWANK" "((LAMBDA NIL :IN SWANK" "((FLET SWANK" "(EDIT-SERVE:" "(EDIT-SERVE::" "((LAMBDA NIL :IN EDIT-SERVE"
         "(SB-INT:SIMPLE-EVAL-IN-LEXENV" "(EVAL " "(SB-IMPL::%SIMPLE-EVAL" "(SB-C:EVAL-WITH-COMPILE-IN-LEXENV"
         "(SB-C::%COMPILE-IN-LEXENV" "((FLET \"G\" :IN SB-C::%COMPILE-IN-LEXENV")))

(define (swank-user-frames frames)
  ; The break's calls up to Swank's own: ((index text) …).
  (let loop ((fs frames) (out '()))
    (match fs
      (() (reverse out))
      (((i text . _) . rest)
        (if (and (pair? out) (swank-machinery? text))
            (reverse out)
            (loop rest (if (swank-machinery? text) out (cons (list i text) out))))))))

(define (swank-frame-locals conn thread i)
  ; Frame I's locals, ((name printed) …), asked on the break's thread.
  (guard (e (#t '()))
    (match (%swank-ask conn (string-append "(swank:frame-locals-and-catch-tags " (number->string i) ")")
                       "COMMON-LISP-USER" *swank-ask-secs* thread)
      ((:ok (locals . _))
        (if (list? locals)
            (map (lambda (l) (list (string-downcase (plist-get l :name "?")) (plist-get l :value "")))
                 locals)
            '()))
      (_ '()))))

(define (plist-get pl key default)
  (cond ((or (null? pl) (null? (cdr pl))) default)
        ((eq? (car pl) key) (cadr pl))
        (else (plist-get (cddr pl) key default))))

(define (swank-restarts-listed restarts)
  ; Swank's restarts as the REPL lists them, "[NAME] text", as far as its
  ; "*ABORT" (to SLIME's top level): the thread's own abort after it is
  ; not a choice to offer.
  (let loop ((rs restarts) (out '()))
    (match rs
      (() (reverse out))
      (((name text) . rest)
        (let ((line (string-append "[" name "] " text)))
          (if (string=? name "*ABORT")
              (reverse (cons line out))
              (loop rest (cons line out)))))
      ((_ . rest) (loop rest out)))))

(define (swank-break! conn msg)
  ; (:debug THREAD LEVEL (MESSAGE TYPE EXTRAS) RESTARTS FRAMES PENDING): the
  ; innermost send still owed an answer is answered with the break; with
  ; none owed (a send that broke again after CONTINUE) the break is shown
  ; as one.
  (if (swank-shown-again? msg)
      ; A break already open, shown again as an inner one is left: where
      ; the REPL is now, and nothing to say.
      (let ((level (caddr msg)))
        (set! *swank-breaks* (filter (lambda (b) (<= (car b) level)) *swank-breaks*))
        (set! *sbcl-level* level)
        (set! *sbcl-restarts* (caddr (assv level *swank-breaks*)))
        (set! *swank-dbg* (swank-innermost-dbg))
        (debugger-refresh!)
        ; Nothing is seen through by it: the debug-return before it did
        ; that, and it may come late, after the next command was given.
        (swank-prompt-refresh))
      (swank-event-new! conn msg)))

(define (swank-shown-again? msg)
  (match msg
    ((:debug thread level (message . _) . _)
      (match (assv level *swank-breaks*)
        ((l m listed . _) (equal? m message))
        (_ #f)))
    (_ #f)))

(define (swank-event-new! conn msg)
  (match msg
    ((:debug thread level (message type . _) restarts frames pending)
      (let* ((thread (if (number? thread) (number->string thread) thread))
             (interrupted (string-prefix? "Interrupt from Emacs" message))
             (text (if interrupted "interrupted" (swank-fold message)))
             (user (swank-user-frames frames))
             ; The innermost few calls' locals now, for the snapshot (C-h e
             ; after the break); the rest when the debugger opens a call.
             (opened (make-hash-table eqv?))
             (calls (let loop ((fs user) (n 0) (out '()))
                      (match fs
                        (() (reverse out))
                        (((i text) . rest)
                          (let ((locals (if (< n 4) (swank-frame-locals conn thread i) '())))
                            (when (< n 4) (hash-table-set! opened i locals))
                            (loop rest (+ n 1) (cons (list text #f locals) out)))))))
             (dbg (vector thread level message (if (string? type) (string-trim-both type) "")
                          restarts user opened (if (null? user) #f (car (car user)))))
             (listed (swank-restarts-listed restarts))
             (owed (let find ((ids (reverse pending)))
                     (match ids
                       (() #f)
                       ((id . rest)
                         (let ((o (hash-table-ref/default *swank-out* id #f)))
                           (if (and o (not (vector-ref o 2)) (memq (vector-ref o 0) '(send repl))) id (find rest))))))))
        ; A send whose break was left (a runaway CONTINUEd) and that
        ; breaks again is parked at this one. One still held by an outer
        ; break that is open stays where it is: the stack lists it too.
        (for-each (lambda (id)
                    (let ((o (hash-table-ref/default *swank-out* id #f)))
                      (when (and o (memq (vector-ref o 0) '(send repl)) (vector-ref o 2)
                                 (> (vector-ref o 3) *sbcl-level*))
                        (vector-set! o 3 level))))
                  pending)
        (swank-settle-cmds!)
        (set! *swank-breaks* (cons (list level message listed dbg)
                                   (filter (lambda (b) (< (car b) level)) *swank-breaks*)))
        (set! *swank-dbg* dbg)
        (set! *swank-thread* thread)
        (set! *sbcl-level* level)
        (set! *sbcl-asking* #f)
        (let ((r (swank-error (string-append text (if interrupted "  (stopped)" ""))
                              (list (cons :frames calls) (cons :restarts listed)))))
          (if owed
              (let ((o (hash-table-ref/default *swank-out* owed #f)))
                (vector-set! o 2 #t)
                (vector-set! o 3 level)
                ; A send's break is in the send's package, as its prompt
                ; says and as lines typed in it are read; out of every
                ; break, the REPL's own again.
                (when (string? (vector-ref o 4))
                  (let ((pkg (swank-package-shown conn (vector-ref o 4))))
                    (unless *swank-top-package* (set! *swank-top-package* *sbcl-repl-package*))
                    (set! *sbcl-repl-package* pkg)
                    (set! r (append (list (cons :package pkg)) r))))
                ((vector-ref o 1) r))
              (begin
                (*transcript-append* (string-append "error: " (%alist-ref r :message "")) :error)
                (note-send-error! "break" "" (%alist-ref r :message "") calls)
                (sbcl-heard! r))))
        (debugger-refresh!)))
    (_ #f)))

(define (swank-innermost-dbg)
  ; The debugger record of the innermost break still open, or #f.
  (match *swank-breaks*
    (((l m listed dbg) . _) dbg)
    (_ #f)))

(define (swank-late! kind answer)
  ; A send already answered with its break finished after all: say how.
  (match answer
    ((:ok v)
      (let ((shown (swank-value kind v)))
        (cond ((string? shown) (*transcript-append* (string-append "=> " shown) :dim) (echo "=> " shown))
              (else #f))))
    ((:abort . _) (*transcript-append* "; Evaluation aborted" :dim))
    (_ #f)))

(define (swank-value kind v)
  ; What an answer's value shows as: a send's VALUES-TEXT, a REPL line's
  ; values as they came; #f for none worth a line.
  (case kind
    ((send) (match v ((:ok text . _) text) ((:aborted) "; Evaluation aborted") (_ #f)))
    ((repl) (let ((vs (reverse *swank-repl-values*)))
              (set! *swank-repl-values* '())
              (if (null? vs) #f (string-join vs ", "))))
    (else #f)))

(define (swank-returned! conn rid answer)
  (let ((o (hash-table-ref/default *swank-out* rid #f)))
    (when o
      ; A command's entry waits for its break to change (swank-settle-cmds!).
      (unless (eq? (vector-ref o 0) 'cmd) (hash-table-delete! *swank-out* rid))
      (match (vector->list o)
        ((kind k answered? level . _)
          (cond
            ((memq kind '(call cmd quiet)) (k answer))
            (answered? (swank-late! kind answer))
            (else
              (k (match answer
                   ((:ok v)
                     (case kind
                       ((send)
                         (match v
                           ((:ok text warnings at pkg)
                             (swank-ok text (list (cons :warnings (if (list? warnings) warnings '()))
                                                  (cons :warning-at (if (list? at) at '())))))
                           ((:read-error message) (swank-error message))
                           ((:aborted) (swank-ok "; Evaluation aborted"))
                           (_ (swank-ok (*show-value* v)))))
                       (else
                         (let ((shown (swank-value kind v)))
                           (swank-ok (or shown "; No values"))))))
                   ((:abort . _) (swank-ok "; Evaluation aborted"))
                   (other (swank-error (*show-value* other))))))))))))

(define (swank-answer-line! conn line)
  ; The line Swank is waiting for, (read-line)'s or a restart's value.
  (match *swank-reading*
    ((thread tag)
      (set! *swank-reading* #f)
      (set! *sbcl-asking* #f)
      ; In a break (a restart's value) it is seen through when the break
      ; is left, another opens or asks again; at the top the line that is
      ; reading is still owed its answer, which is enough.
      (when (positive? *sbcl-level*)
        (set! *swank-lines* (+ *swank-lines* 1))
        (hash-table-set! *swank-out* (string-append "line " (number->string *swank-lines*)) (vector 'cmd (lambda (a) #f) #f 0)))
      (%swank-send conn (string-append "(:emacs-return-string " thread " " (number->string tag) " "
                                       (lisp-string (string-append line "\n")) ")")))
    (_ #f)))

(define (swank-event! conn msg)
  (match msg
    ((:write-string text . more)
      (if (and (pair? more) (eq? (car more) :repl-result))
          (let ((v (string-trim-right text)))
            (unless (string=? v "") (set! *swank-repl-values* (cons v *swank-repl-values*))))
          (let ((t (string-trim-right text)))
            (unless (string=? t "") (*transcript-append* t)))))
    ((:return answer rid) (swank-returned! conn rid answer))
    ((:debug . _) (swank-break! conn msg))
    ((:debug-activate . _) #f)
    ((:debug-return thread level . _)
      (set! *sbcl-level* (max 0 (- level 1)))
      (when (and (zero? *sbcl-level*) *swank-top-package*)
        (set! *sbcl-repl-package* *swank-top-package*)
        (set! *swank-top-package* #f))
      (set! *swank-breaks* (filter (lambda (b) (< (car b) level)) *swank-breaks*))
      (set! *swank-dbg* (swank-innermost-dbg))
      (debugger-refresh!)
      (swank-settle-cmds! #t)
      (set! *sbcl-asking* #f)
      (set! *swank-reading* #f)
      (when (zero? *sbcl-level*) (set! *sbcl-restarts* '()) (set! *swank-thread* #f))
      (swank-prompt-refresh))
    ((:new-package name prompt)
      (set! *sbcl-repl-package* prompt)
      (swank-prompt-refresh))
    ((:read-string thread tag)
      (set! *swank-reading* (list (if (number? thread) (number->string thread) thread) tag))
      (set! *sbcl-asking* (or *swank-last-restart* "[INPUT]"))
      (set! *swank-last-restart* #f)
      (swank-settle-cmds!)
      (if *swank-restart-value*
          (let ((v *swank-restart-value*))
            (set! *swank-restart-value* #f)
            (swank-answer-line! conn v))
          (swank-prompt-refresh)))
    ; (swank:inspect x) in running code: the page shows it. Waited on, it
    ; is answered at once -- the code goes on; SLIME answers when its
    ; inspector is closed.
    ((:inspect page thread tag)
      (inspector-show! page)
      (when (and (number? tag) thread (not (null? thread)))
        (%swank-send conn (string-append "(:emacs-return " (if (number? thread) (number->string thread) (*show-value* thread))
                                         " " (number->string tag) " nil)"))))
    ((:read-aborted . _) (set! *swank-reading* #f) (set! *sbcl-asking* #f) (swank-prompt-refresh))
    ((:y-or-n-p thread tag question)
      (read-minibuffer (string-append question " (y/n) ")
                       (lambda (ans)
                         (%swank-send conn (string-append "(:emacs-return " (*show-value* thread) " " (number->string tag) " "
                                                          (if (member (string-downcase (string-trim-both ans)) '("y" "yes")) "t" "nil") ")")))
                       :plain))
    ((:read-from-minibuffer thread tag prompt initial)
      (read-minibuffer prompt
                       (lambda (ans)
                         (%swank-send conn (string-append "(:emacs-return " (*show-value* thread) " " (number->string tag) " " (lisp-string ans) ")")))
                       :plain
                       (if (string? initial) initial "")))
    ; Requests to run Emacs Lisp: never run here.
    ((:eval thread tag . _)
      (%swank-send conn (string-append "(:emacs-return " (*show-value* thread) " " (number->string tag)
                                       " (:error \"edit\" \" does not evaluate Emacs Lisp\"))")))
    ((:ed-rpc thread tag fn . _)
      (%swank-send conn (string-append "(:ed-rpc-forbidden " (*show-value* thread) " " (number->string tag) " " (lisp-string fn) ")")))
    ((:ed what)
      (when (string? what) (guard (e (#t #f)) (open-path what))))
    ((:background-message text) (echo text))
    ((:invalid-rpc rid message)
      (swank-returned! conn rid (list :abort message))
      (*transcript-append* (string-append "error: " message) :error))
    ((:closed why)
      (swank-reset!)
      (*transcript-append* (string-append "sbcl: " why) :dim))
    ((:unreadable text why)
      (*transcript-append* (string-append "error: edit could not read what Swank said (" why ")") :error))
    (_ #f)))

(define (swank-prompt-refresh)
  (guard (e (#t #f))
    (when (%editing-pane? 2) (%edit! :prompt (repl-prompt)))))

(define (swank-poll)
  (for-each (lambda (row) (swank-event! (car row) (cdr row))) (%swank-poll)))

(set! *wake-hooks* (cons swank-poll *wake-hooks*))

; ── The backend's two halves ──────────────────────────────────────────────

(define (swank-command line)
  ; What a REPL line asks of a break: (N), (N . "value"), abort, top -- or
  ; #f, for code to evaluate inside the error.
  (let* ((t (string-trim-both line))
         (sp (let find ((i 0)) (cond ((= i (string-length t)) #f) ((char=? (string-ref t i) #\space) i) (else (find (+ i 1)))))))
    (cond ((member (string-downcase t) '(":abort" ":a" ":q")) 'abort)
          ((string-ci=? t ":top") 'top)
          ((and (positive? (string-length t)) (string->number t) (exact-integer? (string->number t)))
            (list (string->number t)))
          ((and sp (string->number (substring t 0 sp)) (exact-integer? (string->number (substring t 0 sp))))
            (cons (string->number (substring t 0 sp)) (string-trim-both (substring t sp (string-length t)))))
          (else #f))))

(define (swank-take-restart conn cmd k)
  (let ((n (car cmd)) (value (cdr cmd)))
    (if (>= n (length *sbcl-restarts*))
        (k (swank-error (string-append "there is no restart " (number->string n) ": 0 to "
                                       (number->string (- (length *sbcl-restarts*) 1)))))
        (begin
          (set! *swank-last-restart* (list-ref *sbcl-restarts* n))
          (set! *swank-restart-value* (and (string? value) (not (string=? value "")) value))
          (swank-command! conn (string-append "(swank:invoke-nth-restart-for-emacs " (number->string *sbcl-level*) " " (number->string n) ")"))
          (k (swank-ok ""))))))

(define (swank-command! conn form (down-to #f))
  ; A break's command, on the break's thread. Its own answer says nothing;
  ; what it does shows as the break is left (the send it lets finish
  ; answers late) or a line is asked for. DOWN-TO: the level it leaves the
  ; breaks at (0 for q); else leaving the one it is in is enough.
  (let ((rid (%swank-rex conn form "COMMON-LISP-USER" (or *swank-thread* ":repl-thread"))))
    (swank-out! rid 'cmd (lambda (a) #f))
    (vector-set! (hash-table-ref *swank-out* rid) 3 (or down-to (max 0 (- *sbcl-level* 1))))))

(define (swank-eval-async conn src k)
  (guard (e (#t (k (swank-error (if (string? e) e (*show-value* e))))))
    (cond
      ; A buffer's send (27-lisp's wrap): edit-serve:in's arguments, to send.
      ((string-prefix? "(edit-serve:in " src)
        (swank-out! (%swank-rex conn (string-append "(edit-serve:send " (substring src 15 (string-length src)))
                                "COMMON-LISP-USER" ":repl-thread")
                    'send k
                    (guard (e (#t #f)) (read (open-input-string (substring src 15 (string-length src)))))))
      ; The line a read waits for.
      (*swank-reading* (swank-answer-line! conn src) (k (swank-ok "")))
      ; A command in a break.
      ((and (positive? *sbcl-level*) (swank-command src))
        => (lambda (cmd)
             (case cmd
               ((abort) (swank-command! conn "(swank:sldb-abort)") (k (swank-ok "")))
               ((top) (swank-command! conn "(swank:throw-to-toplevel)" 0) (k (swank-ok "")))
               (else (swank-take-restart conn cmd k)))))
      (else
        (set! *swank-repl-values* '())
        (swank-out! (%swank-rex conn (string-append "(swank-repl:listener-eval " (lisp-string src) ")")
                                *sbcl-repl-package* ":repl-thread")
                    'repl k)))))

(define (swank-base conn)
  ; The backend lisp-backend (27-lisp) builds on, over Swank.
  (list (cons :name (string-append "sbcl at " (or (%swank-address conn) "?")))
        ; What is running: sends and lines not yet answered. One answered
        ; with its break is the break's, at the REPL, not running.
        (cons :running (lambda () (swank-unanswered)))
        (cons :interrupt (lambda () (swank-interrupt conn) (echo "interrupted")))
        (cons :eval-async (lambda (src k) (swank-eval-async conn src k)))
        (cons :eval
              (lambda (src)
                ; A question the editor waits on: on a worker, never a break.
                (guard (e (#t (swank-error (if (string? e) e (*show-value* e)))))
                  (let ((form (if (string-prefix? "(edit-serve:in " src)
                                  (string-append "(edit-serve:send " (substring src 15 (string-length src)))
                                  (string-append "(edit-serve:send " (lisp-string *sbcl-repl-package*) " " (lisp-string src) ")"))))
                    (match (%swank-ask conn form "COMMON-LISP-USER" *remote-timeout*)
                      ((:ok (:ok text . _)) (swank-ok text))
                      ((:ok (:read-error m)) (swank-error m))
                      ((:abort . _) (swank-error "aborted: it raised an error (sent from the REPL or a buffer, it would be a break)"))
                      (other (swank-error (*show-value* other))))))))
        (cons :definition-sites (lambda (name) (lisp-definition-sites name)))))

; ── Questions ─────────────────────────────────────────────────────────────

(define (swank-ask conn form (package "COMMON-LISP-USER"))
  ; FORM's value, or #f when Swank will not say.
  (guard (e (#t #f))
    (match (%swank-ask conn form package *swank-ask-secs*)
      ((:ok v) v)
      (_ #f))))

(define (swank-ask-async conn form k)
  ; FORM on a worker; (K value-or-#f) when it answers.
  (swank-out! (%swank-rex conn form "COMMON-LISP-USER" "t") 'call
              (lambda (a) (k (match a ((:ok v) v) (_ #f))))))
