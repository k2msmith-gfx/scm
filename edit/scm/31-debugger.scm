;## 31-debugger.scm — SLIME's sldb for SBCL over Swank (docs/swank-plan.md,
;## W4): the innermost break, live, as a page.
;##
;## C-h e during a break opens it (after the break, C-h e is the snapshot,
;## 12-error-pane). The page lists the break's restarts and the user's calls,
;## each a link; the keys act on the CURRENT call, the one whose line the
;## cursor is on or was last on, as sldb's do:
;##
;##   RET, v   go to the call's source: the buffer it was sent from, at the
;##            subform, or the file it was loaded from
;##   t        show or hide the call's locals
;##   e        evaluate an expression in the call, its locals in scope
;##   r        restart the call (SBCL restarts only calls compiled to allow it)
;##   R        return a value from the call: the send goes on with it
;##   n, p     the next or previous call
;##   0-9      take that restart; a aborts this break; q leaves the page
;##
;## A click on a call makes it current; on a restart, takes it. The page is
;## written again as the break changes: a call opened, a break inside it, or
;## the break left (the page then says so). Each command is a procedure of a
;## call's number, (debugger-eval-in 0 "x") and the rest, as tests drive them.

(define *debugger-page* "*debugger*")

(define (debugger-live)
  ; The innermost break's record (30-swank), or #f.
  (and (sbcl-running?) *swank-dbg*))

(define (dbg-ref d i) (vector-ref d i))
(define (dbg-thread d) (dbg-ref d 0))
(define (dbg-level d) (dbg-ref d 1))
(define (dbg-calls d) (dbg-ref d 5))
(define (dbg-opened d) (dbg-ref d 6))
(define (dbg-current d) (dbg-ref d 7))

(define (debugger-call-text d i)
  (let ((c (assv i (dbg-calls d)))) (if c (cadr c) (string-append "call " (number->string i)))))

(define (debugger-markdown d)
  "The debugger's page for D, a break's record."
  (let ((out (open-output-string)))
    (define (emit . parts) (for-each (lambda (p) (display p out)) parts))
    (emit "# " (md-escape (swank-fold (dbg-ref d 2))) "\n\n")
    (unless (string=? (dbg-ref d 3) "") (emit "_" (md-escape (dbg-ref d 3)) "_\n\n"))
    (emit "Break " (number->string (dbg-level d)) ", live. On a call: RET or `v` its source, `t` its locals, "
          "`e` evaluate in it, `r` restart it, `R` return a value from it; `n` `p` move. "
          "A digit takes a restart, `a` aborts, `q` leaves the page.\n")
    (emit "\n## Restarts\n\n")
    (let loop ((rs (dbg-ref d 4)) (n 0))
      (match rs
        (((name text) . rest)
          (emit "- [" n " · \\[" (md-escape name) "\\] " (md-escape text) "](dbg:restart:" n ")\n")
          (unless (string=? name "*ABORT") (loop rest (+ n 1))))
        (_ #f)))
    (emit "\n## Calls\n")
    (for-each
      (lambda (c)
        (match c
          ((i text)
            (emit "\n### [" i " · " (md-escape text) "](dbg:call:" i ")"
                  (if (eqv? i (dbg-current d)) "  ◂" "") "\n\n")
            (let ((locals (hash-table-ref/default (dbg-opened d) i #f)))
              (cond ((not locals) #f)
                    ((null? locals) (emit "no locals\n"))
                    (else (for-each (lambda (l) (match l ((name value) (emit "- " (md-code name) " = " (md-code value) "\n"))))
                                    locals)))))))
      (dbg-calls d))
    (get-output-string out)))

(define (debugger-left-markdown)
  "# No break\n\nThe break this page showed has been left: its send went on, or was given up. `q` leaves the page.\n")

(define (debugger-showing?)
  ; Is the debugger's page the editor's active buffer?
  (let ((buf (buffer-for-path *debugger-page*)))
    (and buf (equal? buf (%editor-active-buffer (editor-pane-id))))))

(define (debugger-refresh!)
  "Write the debugger's page again, where it is open: the break changed."
  (when (debugger-showing?)
    (%editor-markdown-refresh (editor-pane-id)
                              (let ((d (debugger-live))) (if d (debugger-markdown d) (debugger-left-markdown))))))

(define (view-debugger)
  "The live break as a page -- SLIME's sldb (W4): its restarts and calls,
  each call's source, locals, evaluation in it, restart and return. C-h e
  during an SBCL break; q leaves it."
  (let ((d (debugger-live)))
    (if d
        (begin (show-markdown-doc *debugger-page* (debugger-markdown d))
               (echo "the break, live — RET source, t locals, e eval, r restart, R return, a abort, q leaves"))
        (echo "no break is open"))))

; ── What the keys do: each takes a call's number ──────────────────────────

(define (debugger-ask d form)
  ; FORM's value, asked on the break's own thread; #f when Swank will not say.
  (guard (e (#t #f))
    (match (%swank-ask (sbcl-conn) form "COMMON-LISP-USER" *swank-ask-secs* (dbg-thread d))
      ((:ok v) v)
      (_ #f))))

(define (debugger-call d i)
  ; I, a call of D's, made current.
  (vector-set! d 7 i)
  i)

(define (debugger-toggle-locals i)
  "Show call I's locals on the page, or hide them."
  (let ((d (debugger-live)))
    (when d
      (debugger-call d i)
      (if (hash-table-ref/default (dbg-opened d) i #f)
          (hash-table-delete! (dbg-opened d) i)
          (hash-table-set! (dbg-opened d) i (swank-frame-locals (sbcl-conn) (dbg-thread d) i)))
      (debugger-refresh!))))

(define (location-place loc)
  "Swank's LOCATION as (path-or-buffer offset-or-#f line-or-#f), or #f:
  (:location (:buffer-and-file B F) (:offset START OFF) …) is F at
  START+OFF, (:file F) (:position P) is F at P (from 1), and (:line L) a
  line; (:error …) is nowhere."
  (match loc
    ((:location where pos . _)
      (let ((file (match where
                    ((:buffer-and-file b f) f)
                    ((:file f) f)
                    ((:buffer b) b)
                    (_ #f)))
            (at (match pos
                  ((:offset start off) (+ start off))
                  ((:position p) (max 0 (- p 1)))
                  (_ #f)))
            (line (match pos ((:line l . _) (- l 1)) (_ #f))))
        (and (string? file) (list file at line))))
    (_ #f)))

(define (offset->line+column text at)
  (let loop ((i 0) (line 0) (col 0))
    (cond ((or (>= i at) (>= i (string-length text))) (list line col))
          ((char=? (string-ref text i) #\newline) (loop (+ i 1) (+ line 1) 0))
          (else (loop (+ i 1) line (+ col 1))))))

(define (debugger-source i)
  "Go to where call I is: the subform, in the buffer it was sent from or the
  file it was loaded from. M-, comes back. Answers the place (path line
  column), or #f with the reason echoed."
  (let ((d (debugger-live)))
    (when d (debugger-call d i))
    (let* ((loc (and d (debugger-ask d (string-append "(swank:frame-source-location " (number->string i) ")"))))
           (place (location-place loc)))
      (cond ((not d) (echo "no break is open") #f)
            ((not place)
              (echo "no source for " (debugger-call-text d i)
                    (match loc ((:error m) (string-append ": " m)) (_ "")))
              #f)
            (else
              (match place
                ((file at line)
                  (let* ((open (buffer-for-path file))
                         (text (cond (open (begin (visit-buffer open) (%text (%editor-text (editor-pane-id)))))
                                     ((file-exists? file) (slurp file))
                                     (else #f)))
                         (lc (cond (at (and text (offset->line+column text at)))
                                   (line (list line 0))
                                   (else (list 0 0)))))
                    (if (not lc)
                        (begin (echo "the source of " (debugger-call-text d i) " is " file ", which is gone") #f)
                        (let ((site (list file (car lc) (cadr lc))))
                          (push-definition-mark! (editor-pane-id))
                          (goto-site site)
                          site))))))))))

(define (debugger-eval-in i src)
  "Evaluate SRC in call I, its locals in scope, in the call's package: the
  values as text, said in the transcript and the echo area."
  (let ((d (debugger-live)))
    (if (not d)
        (begin (echo "no break is open") #f)
        (let* ((pkg (let ((p (debugger-ask d (string-append "(swank:frame-package-name " (number->string i) ")"))))
                      (if (string? p) p "COMMON-LISP-USER")))
               (said (debugger-ask d (string-append "(swank:eval-string-in-frame " (lisp-string src) " "
                                                    (number->string i) " " (lisp-string pkg) " 10 100)"))))
          (debugger-call d i)
          (*transcript-append* (string-append ";; in " (debugger-call-text d i) ": " src) :accent)
          (if (string? said)
              (begin (*transcript-append* said) (echo said) said)
              (begin (*transcript-append* "error: it raised (a break in the break is aborted)" :error)
                     (echo "it raised") #f))))))

(define (debugger-restart-call i)
  "Run call I again from its start, with the arguments it had: what is
  fixed since (a function sent again) runs this time."
  (let ((d (debugger-live)))
    (if d
        (begin (debugger-call d i)
               (swank-command! (sbcl-conn) (string-append "(swank:restart-frame " (number->string i) ")"))
               (echo "restarting " (debugger-call-text d i)))
        (echo "no break is open"))))

(define (debugger-return-from i src)
  "Return SRC's value from call I: the send goes on as though the call had
  answered it."
  (let ((d (debugger-live)))
    (if d
        (begin (debugger-call d i)
               (swank-command! (sbcl-conn) (string-append "(swank:sldb-return-from-frame " (number->string i) " " (lisp-string src) ")"))
               (echo "returning from " (debugger-call-text d i)))
        (echo "no break is open"))))

(define (debugger-take-restart n)
  (let ((d (debugger-live)))
    (when d
      (swank-command! (sbcl-conn) (string-append "(swank:invoke-nth-restart-for-emacs "
                                                 (number->string (dbg-level d)) " " (number->string n) ")")))))

; ── The page's keys ───────────────────────────────────────────────────────

(define (debugger-link-at-point)
  ; The page's link under the cursor, as (kind number), or #f.
  (let ((link (%editor-markdown-link (editor-pane-id))))
    (and link
         (let ((href (car link)))
           (and (string? href) (string-prefix? "dbg:" href)
                (let* ((rest (substring href 4 (string-length href)))
                       (colon (let find ((i 0)) (cond ((= i (string-length rest)) #f) ((char=? (string-ref rest i) #\:) i) (else (find (+ i 1)))))))
                  (and colon
                       (let ((n (string->number (substring rest (+ colon 1) (string-length rest)))))
                         (and n (list (substring rest 0 colon) n))))))))))

(define (debugger-current-call)
  ; The call the keys act on: the one under the cursor, else the last one
  ; the page was on.
  (let ((d (debugger-live)) (at (debugger-link-at-point)))
    (cond ((not d) #f)
          ((and at (equal? (car at) "call")) (debugger-call d (cadr at)))
          (else (dbg-current d)))))

(define (debugger-cursor-to-call i)
  ; The cursor onto call I's link on the page; #t when it is there.
  (let* ((eid (editor-pane-id))
         (mark (string-append (number->string i) " · "))
         (lines (string-split (%editor-text eid) "\n")))
    (let loop ((ls lines) (n 0))
      (cond ((null? ls) #f)
            ((and (string-contains (car ls) mark)
                  (begin (%editor-goto-line eid n)
                         (let ((at (debugger-link-at-point))) (and at (equal? at (list "call" i))))))
              #t)
            (else (loop (cdr ls) (+ n 1)))))))

(define (debugger-move dir)
  ; To the next (1) or previous (-1) call, by the break's list of calls:
  ; the cursor goes to that call's link. Off a call, the current one first.
  ; (It walked the cursor line by line, and stuck on a paragraph wrapped
  ; over two rows: down kept to the row, home went back to its start.)
  (let ((d (debugger-live)))
    (when d
      (let* ((calls (map car (dbg-calls d)))
             (at (debugger-link-at-point))
             (on (and at (equal? (car at) "call") (cadr at)))
             (k (let find ((cs calls) (k 0))
                  (cond ((null? cs) #f) ((eqv? (car cs) (or on (dbg-current d))) k) (else (find (cdr cs) (+ k 1))))))
             (to (cond ((null? calls) #f)
                       ((not k) (car calls))
                       ((not on) (list-ref calls k))
                       (else (list-ref calls (max 0 (min (- (length calls) 1) (+ k dir))))))))
        (when to
          (debugger-call d to)
          (debugger-cursor-to-call to)
          (echo (debugger-call-text d to)))))))

; More keys on a call, ("key" . (lambda (call) …)): the inspector's `i`.
(define *debugger-extra-keys* '())

(define (debugger-key s)
  "A key typed on the debugger's page; #t when it was the debugger's."
  (let ((i (debugger-current-call)))
    (define (on-call f) (if i (f i) (echo "no call here: n moves to one")) #t)
    (cond ((not (debugger-live)) #f)
          ((member s '("v")) (on-call debugger-source))
          ((equal? s "t") (on-call debugger-toggle-locals))
          ((equal? s "e") (on-call (lambda (i) (read-minibuffer (string-append "Eval in " (debugger-call-text *swank-dbg* i) ": ")
                                                                (lambda (src) (debugger-eval-in i src))))))
          ((equal? s "r") (on-call debugger-restart-call))
          ((equal? s "R") (on-call (lambda (i) (read-minibuffer (string-append "Return from " (debugger-call-text *swank-dbg* i) ": ")
                                                                (lambda (src) (debugger-return-from i src))))))
          ((assoc s *debugger-extra-keys*) => (lambda (k) (on-call (cdr k))))
          ((equal? s "n") (debugger-move 1) #t)
          ((equal? s "p") (debugger-move -1) #t)
          ((equal? s "a") (swank-command! (sbcl-conn) "(swank:sldb-abort)") #t)
          ((and (= (string-length s) 1) (char-numeric? (string-ref s 0)))
            (debugger-take-restart (string->number s)) #t)
          (else #f))))

(define (debugger-return)
  ; RET on the page: a restart's link takes it; elsewhere, the current
  ; call's source.
  (let ((at (debugger-link-at-point)))
    (cond ((and at (equal? (car at) "restart")) (debugger-take-restart (cadr at)) #t)
          ((debugger-current-call) => (lambda (i) (debugger-source i) #t))
          (else (echo "no call here: n moves to one") #t))))

; Above the editor's typing (30) and its keymap (10), under search (17, 49) and
; any menu: only on the page itself.
(add-handler *text-handlers* 45 :debugger-keys
  (lambda (s) (and (editor-typing?) (debugger-showing?) (debugger-key s))))
(add-handler *key-handlers* 12 :debugger-return
  (lambda (k) (and (equal? k "return") (editor-typing?) (debugger-showing?) (debugger-live) (debugger-return))))

; A click on a call makes it current; on a restart, takes it. Above the
; editor's own click handler (60), as the settings page's is.
(add-handler *click-handlers* 72 :debugger-click
  (lambda (x y shift)
    (let ((hit (%pane-at x y)))
      (and (not (menu-open?)) hit (equal? (cadr hit) "editor")
           (debugger-showing?) (debugger-live)
           (begin
             (%editor-act (editor-pane-id) "click" #f x y)
             (let ((at (debugger-link-at-point)))
               (when at
                 (if (equal? (car at) "restart")
                     (debugger-take-restart (cadr at))
                     (begin (debugger-call *swank-dbg* (cadr at)) (debugger-refresh!))))
               #t))))))

; C-h e: the live break while there is one, else the last error's snapshot.
(bind-key "C-h e" (lambda () (if (debugger-live) (view-debugger) (view-last-error))))
(hash-table-set! *editor-key-labels* "C-h e" "view-debugger, or view-last-error with no break open")
