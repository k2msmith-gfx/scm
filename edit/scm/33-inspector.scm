;## 33-inspector.scm — SLIME's inspector for SBCL over Swank
;## (docs/swank-plan.md, W6): an object as a page whose parts are links.
;##
;## Opened by C-c I (an expression, the one before the point offered), by
;## `i` on the debugger's page (a call's local), and by Swank's :inspect
;## event (`(swank:inspect x)` in running code). On the page:
;##
;##   RET, click  a part: inspect it; an action ([set value], [remove]): do it
;##   l, r        back, forward through what was inspected
;##   g           inspect the object again (it may have changed)
;##   m           more of a long object: the page shows 500 parts at a time
;##   *           the part under the cursor to the REPL, as its `*`
;##   q           leave the page
;##
;## Each is a procedure too -- (inspector-part 3), (inspector-back) -- as
;## the test drives them.

(define *inspector-page* "*inspector*")
(define *inspector* #f)   ; the page shown: (title id items more-from), items as Swank gives them

(define (inspector-showing?)
  (let ((buf (buffer-for-path *inspector-page*)))
    (and buf (equal? buf (%editor-active-buffer (editor-pane-id))))))

(define (md-safe s)
  ; S as page text: what markdown would read as markup goes in a code span.
  (if (any (lambda (c) (memv c '(#\* #\_ #\` #\[ #\] #\# #\> #\< #\|))) (string->list s))
      (md-code s)
      s))

(define (md-link-text s)
  ; S as a link's text: its brackets would end the link.
  (list->string (map (lambda (c) (case c ((#\[) #\⁅) ((#\]) #\⁆) (else c))) (string->list s))))

(define (inspector-markdown)
  (match *inspector*
    ((title id items more)
      (let ((out (open-output-string)))
        (define (emit . parts) (for-each (lambda (p) (display p out)) parts))
        (emit "# " (md-safe (swank-fold title)) "\n\n")
        (emit "RET on a part inspects it, `l` `r` back and forward, `g` again, `*` a part to the REPL, `q` leaves.\n\n")
        ; Swank's lines, each kept a line of the page (a line break is two
        ; blanks before the newline in markdown; a blank line between is
        ; plainer, and the page is read, not printed).
        (let ((line (open-output-string)))
          (define (flush)
            (let ((l (get-output-string line)))
              (emit (if (string=? (string-trim-both l) "") "" l) "\n\n"))
            (set! line (open-output-string)))
          (for-each
            (lambda (item)
              (if (string? item)
                (let loop ((parts (string-split item "\n")))
                  (match parts
                    ((p) (display (md-safe p) line))
                    ((p . rest) (display (md-safe p) line) (flush) (loop rest))
                    (_ #f)))
               (match item
                ((:value text n) (display (string-append "[" (md-link-text text) "](insp:part:" (number->string n) ")") line))
                ((:action text n) (display (string-append "[" (md-link-text text) "](insp:action:" (number->string n) ")") line))
                ((:label text) (display (string-append "**" (md-link-text text) "**") line))
                (_ #f))))
            items)
          (flush))
        (when more
          (emit "_More: `m` shows the next 500._\n"))
        (get-output-string out)))
    (_ "# Nothing inspected\n")))

(define (inspector-show! page)
  "Show PAGE, Swank's (:title T :id N :content (ITEMS LENGTH START END)),
  or say there is nothing; answers #t when shown."
  (match page
    ((:title title :id id :content (items len start end))
      (set! *inspector* (list (if (string? title) title "?") id (if (list? items) items '())
                              (and (> len end) end)))
      (if (inspector-showing?)
          (%editor-markdown-refresh (editor-pane-id) (inspector-markdown))
          (show-markdown-doc *inspector-page* (inspector-markdown)))
      #t)
    (_ #f)))

(define (inspector-ask form (thread #f) (package #f))
  ; FORM's answer from Swank's inspector, or #f. FORM's strings are read in
  ; PACKAGE, else the buffer's.
  (guard (e (#t #f))
    (match (%swank-ask (sbcl-conn) form (or package (lisp-buffer-package)) *swank-ask-secs* (or thread "t"))
      ((:ok v) v)
      (_ #f))))

(define (inspector-ready?)
  (cond ((not (sbcl-running?)) (echo "SBCL is not running: a send starts it") #f)
        (else #t)))

(define (inspect-expression src)
  "Inspect the value of SRC, read and evaluated in the buffer's package."
  (and (inspector-ready?)
       (or (inspector-show! (inspector-ask (string-append "(swank:init-inspector " (lisp-string src) ")")))
           (begin (echo "could not inspect " src) #f))))

(define (inspect-in-call i src)
  "Inspect SRC's value evaluated in the debugger's call I -- a local's name,
  read in the call's package, as e reads it (the page itself is no Lisp
  buffer: in CL-USER, A would not be the call's A)."
  (let ((d (debugger-live)))
    (and d (inspector-ready?)
         (or (inspector-show! (inspector-ask (string-append "(swank:inspect-in-frame " (lisp-string src) " " (number->string i) ")")
                                             (dbg-thread d)
                                             (let ((p (debugger-ask d (string-append "(swank:frame-package-name " (number->string i) ")"))))
                                               (and (string? p) p))))
             (begin (echo "could not inspect " src " in that call") #f)))))

(define (inspector-part n)
  "Inspect part N of the page."
  (and (inspector-ready?) (inspector-show! (inspector-ask (string-append "(swank:inspect-nth-part " (number->string n) ")")))))

(define (inspector-action n)
  "Do the page's action N ([set value], [remove], …), and show it again."
  (and (inspector-ready?) (inspector-show! (inspector-ask (string-append "(swank:inspector-call-nth-action " (number->string n) ")")))))

(define (inspector-back)
  "Back to what was inspected before."
  (and (inspector-ready?)
       (or (inspector-show! (inspector-ask "(swank:inspector-pop)")) (begin (echo "nothing before this") #f))))

(define (inspector-forward)
  "Forward again, after l."
  (and (inspector-ready?)
       (or (inspector-show! (inspector-ask "(swank:inspector-next)")) (begin (echo "nothing after this") #f))))

(define (inspector-again)
  "Inspect the object again: it may have changed."
  (and (inspector-ready?) (inspector-show! (inspector-ask "(swank:inspector-reinspect)"))))

(define (inspector-more)
  "The next 500 parts of a long object, added to the page."
  (match *inspector*
    ((title id items from)
     (if (not (number? from))
      (begin (echo "that is all of it") #f)
      (match (inspector-ask (string-append "(swank:inspector-range " (number->string from) " " (number->string (+ from 500)) ")"))
        ((more len start end)
          (set! *inspector* (list title id (append items (if (list? more) more '())) (and (> len end) end)))
          (%editor-markdown-refresh (editor-pane-id) (inspector-markdown))
          #t)
        (_ (echo "Swank gave no more") #f))))
    (_ (echo "nothing is inspected") #f)))

(define (inspector-part-to-repl n)
  "Part N's value at the REPL, as its `*`."
  (when (inspector-ready?)
    (repl)
    (swank-eval-async (sbcl-conn) (string-append "(swank:inspector-nth-part " (number->string n) ")")
                      (lambda (r) (send-answer "inspect" (string-append "part " (number->string n)) r)))))

; ── The page's keys ───────────────────────────────────────────────────────

(define (inspector-link-at-point)
  ; (kind n) of the link under the cursor, or #f.
  (let ((link (%editor-markdown-link (editor-pane-id))))
    (and link (string? (car link)) (string-prefix? "insp:" (car link))
         (let* ((rest (substring (car link) 5 (string-length (car link))))
                (colon (string-contains rest ":")))
           (and colon
                (let ((n (string->number (substring rest (+ colon 1) (string-length rest)))))
                  (and n (list (substring rest 0 colon) n))))))))

(define (inspector-follow)
  (match (inspector-link-at-point)
    (("part" n) (inspector-part n))
    (("action" n) (inspector-action n))
    (_ (echo "no part here"))))

(define (inspector-key s)
  (cond ((equal? s "l") (inspector-back) #t)
        ((equal? s "r") (inspector-forward) #t)
        ((equal? s "g") (inspector-again) #t)
        ((equal? s "m") (inspector-more) #t)
        ((equal? s "*") (match (inspector-link-at-point)
                          (("part" n) (inspector-part-to-repl n))
                          (_ (echo "no part here")))
                        #t)
        (else #f)))

(add-handler *text-handlers* 44 :inspector-keys
  (lambda (s) (and (editor-typing?) (inspector-showing?) (inspector-key s))))
(add-handler *key-handlers* 13 :inspector-return
  (lambda (k) (and (equal? k "return") (editor-typing?) (inspector-showing?) (begin (inspector-follow) #t))))
(add-handler *click-handlers* 71 :inspector-click
  (lambda (x y shift)
    (let ((hit (%pane-at x y)))
      (and (not (menu-open?)) hit (equal? (cadr hit) "editor") (inspector-showing?)
           (begin
             (%editor-act (editor-pane-id) "click" #f x y)
             (when (inspector-link-at-point) (inspector-follow))
             #t)))))

; The debugger's `i`: a local of the current call, by name.
(set! *debugger-extra-keys*
  (cons (cons "i" (lambda (i)
                    (read-minibuffer "Inspect, in this call: " (lambda (src) (inspect-in-call i src)))))
        *debugger-extra-keys*))

(define (lisp-inspect)
  "Inspect a value -- C-c I: an expression, the one before the point
  offered."
  (let* ((span (and (lisp-buffer-active?) (lisp-span 'before)))
         (offer (and span (substring (%editor-text (editor-pane-id)) (car span) (cadr span)))))
    (read-minibuffer "Inspect: " inspect-expression #f offer)))

(bind-key "C-c S-i" (lambda () (if (or (lisp-buffer-active?) (*at-repl?*)) (lisp-inspect) #f)))
(hash-table-set! *editor-key-labels* "C-c S-i" "lisp-inspect")

(define (inspector-part-named text)
  "The number of the page's first part whose text contains TEXT, or #f."
  (match *inspector*
    ((title id items more)
      (let loop ((is items))
        (match is
          (() #f)
          (((:value t n) . rest) (if (string-contains t text) n (loop rest)))
          ((_ . rest) (loop rest)))))
    (_ #f)))
