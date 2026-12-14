;## 34-lisp-tools.scm — SLIME's small ones, for SBCL over Swank
;## (docs/swank-plan.md, W7):
;##
;##   C-c RET    macroexpand the form at the point once, in a page
;##   C-c M-m    macroexpand it fully
;##   C-c M-d    disassemble the function named at the point
;##   C-c C-d a  apropos: the names containing a string, with their docs
;##   C-c C-d f  SBCL's full describe of the name at the point
;##   C-c C-t    trace the function at the point, or untrace it
;##   M-x lisp-threads       the image's threads; RET on one's [kill] kills it
;##   M-x lisp-load-system   load an ASDF system (the project's .asd offered)
;##
;## And the indenter is told which macros take a body: after a send that
;## defines one, and after a system is loaded, a macro whose lambda list
;## has &body indents its uses as a body form (Swank's rule).

(define (swank-say form k (what "this"))
  ; FORM asked of Swank in the buffer's package; (K value) with its answer.
  (cond ((not (swank-server?)) (echo what " needs SBCL over Swank"))
        ((not (sbcl-running?)) (echo "SBCL is not running: a send starts it"))
        (else (k (swank-ask (sbcl-conn) form (lisp-buffer-package))))))

(define (show-lisp-page name title text)
  ; TEXT, Lisp, in a page called NAME under TITLE.
  (show-markdown-doc name (string-append "# " title "\n\n```lisp\n" text "\n```\n")))

(define (name-at-point)
  (let ((tp (editor-text+point))) (editor-token-around (car tp) (cadr tp))))

(define (form-at-point)
  ; The form the point is on, when it is on a `(` (as SLIME's C-c RET),
  ; else the expression before the point, else the top-level form.
  (let* ((text (%editor-text (editor-pane-id)))
         (p (editor-point text))
         (span (or (and (< p (string-length text)) (char=? (string-ref text p) #\()
                        (let ((end (form-end text p))) (and end (list p end))))
                   (lisp-span 'before)
                   (lisp-span 'top))))
    (and span (substring text (car span) (cadr span)))))

(define (form-end text start)
  ; Where the bracketed form opening at START ends (past its `)`), or #f;
  ; strings, `;` comments and `#\` characters skipped.
  (let ((n (string-length text)))
    (let loop ((i start) (depth 0))
      (if (>= i n)
          #f
          (let ((c (string-ref text i)))
            (cond ((char=? c #\") (let str ((j (+ i 1)))
                                    (cond ((>= j n) #f)
                                          ((char=? (string-ref text j) #\\) (str (+ j 2)))
                                          ((char=? (string-ref text j) #\") (loop (+ j 1) depth))
                                          (else (str (+ j 1))))))
                  ((char=? c #\;) (let skip ((j i)) (if (or (>= j n) (char=? (string-ref text j) #\newline)) (loop j depth) (skip (+ j 1)))))
                  ((and (char=? c #\#) (< (+ i 1) n) (char=? (string-ref text (+ i 1)) #\\)) (loop (+ i 3) depth))
                  ((char=? c #\() (loop (+ i 1) (+ depth 1)))
                  ((char=? c #\)) (if (= depth 1) (+ i 1) (loop (+ i 1) (- depth 1))))
                  (else (loop (+ i 1) depth))))))))

(define (lisp-macroexpand (all #f) (src #f))
  "Expand the form before the point once (all: fully) and show it in a
  page -- C-c RET, C-c M-m. SRC, given, is expanded instead."
  (let ((src (or src (form-at-point))))
    (if (not src)
        (echo "no form at point")
        (swank-say (string-append (if all "(swank:swank-macroexpand-all " "(swank:swank-macroexpand-1 ") (lisp-string src) ")")
          (lambda (text)
            (if (string? text)
                (begin (show-lisp-page "*macroexpansion*" (if all "Expanded fully" "Expanded once") text) text)
                (echo "could not expand " (send-shown src))))
          "macroexpanding"))))

(define (lisp-macroexpand-all) "C-c M-m." (lisp-macroexpand #t))

(define (lisp-disassemble (name #f))
  "Disassemble the function NAME (the name at the point) -- C-c M-d."
  (let ((name (or name (name-at-point))))
    (swank-say (string-append "(swank:disassemble-form " (lisp-string (string-append "(function " name ")")) ")")
      (lambda (text)
        (if (string? text)
            (begin (show-lisp-page "*disassembly*" (string-append "Disassembly of " name) text) text)
            (echo "could not disassemble " name)))
      "disassembling")))

(define (lisp-apropos (pattern #f))
  "The names containing PATTERN, each with what it is and its doc -- C-c
  C-d a."
  (if (not pattern)
      (read-minibuffer "Apropos: " lisp-apropos)
      (swank-say (string-append "(swank:apropos-list-for-emacs " (lisp-string pattern) " nil nil nil)")
        (lambda (rows)
          (if (and (list? rows) (pair? rows))
              (let ((out (open-output-string)))
                (display (string-append "# Apropos " (md-code pattern) "\n\n") out)
                (for-each (lambda (row)
                            (when (list? row)
                              (display (string-append "- " (md-code (plist-get row :designator "?"))) out)
                              (let loop ((pl (cddr row)))
                                (when (and (pair? pl) (pair? (cdr pl)))
                                  (display (string-append " — " (string-downcase (keyword->string (car pl))) ": "
                                                          (let ((d (cadr pl))) (if (string? d) d "(no doc)")))
                                           out)
                                  (loop (cddr pl))))
                              (newline out)))
                          rows)
                (show-markdown-doc "*apropos*" (get-output-string out))
                (length rows))
              (begin (echo "nothing matches " pattern) 0)))
        "apropos")))

(define (lisp-describe-full (name #f))
  "SBCL's own describe of NAME, everything it says -- C-c C-d f."
  (let ((name (or name (name-at-point))))
    (swank-say (string-append "(swank:describe-symbol " (lisp-string name) ")")
      (lambda (text)
        (if (string? text)
            (begin (show-markdown-doc "*describe*" (string-append "# " (md-code name) "\n\n```\n" text "\n```\n")) text)
            (echo "nothing to describe for " name)))
      "describing")))

(define (lisp-toggle-trace (name #f))
  "Trace the function NAME (the name at the point), or untrace it --
  C-c C-t. Its calls and values are said in the REPL as it runs."
  (let ((name (or name (name-at-point))))
    (swank-say (string-append "(swank:swank-toggle-trace " (lisp-string name) ")")
      (lambda (said) (echo (if (string? said) said "could not trace it")) said)
      "tracing")))

; ── Threads ───────────────────────────────────────────────────────────────

(define *lisp-threads* '())   ; the rows last listed: (id name status …)

(define (lisp-threads-markdown)
  (let ((out (open-output-string)))
    (display "# Threads\n\nRET or a click on a thread's [kill] kills it; `g` lists them again, `q` leaves.\n\n" out)
    (let loop ((rows *lisp-threads*) (i 0))
      (match rows
        (((id name status . _) . rest)
          (display (string-append "- " (md-code (if (number? id) (number->string id) (*show-value* id))) " "
                                  (md-safe (if (string? name) name "?")) " — " (if (string? status) status "")
                                  " [kill](thr:kill:" (number->string i) ")\n")
                   out)
          (loop rest (+ i 1)))
        (_ #f)))
    (get-output-string out)))

(define (lisp-threads)
  "The image's threads, each with a [kill] -- M-x lisp-threads."
  (swank-say "(swank:list-threads)"
    (lambda (rows)
      (if (and (list? rows) (pair? rows))
          (begin (set! *lisp-threads* (cdr rows))
                 (show-markdown-doc "*threads*" (lisp-threads-markdown))
                 (length *lisp-threads*))
          (echo "no threads listed")))
    "listing threads"))

(define (lisp-kill-thread i)
  "Kill the I-th thread of the last list."
  (swank-say (string-append "(swank:kill-nth-thread " (number->string i) ")")
    (lambda (v) (echo "killed " (match (list-ref *lisp-threads* i) ((id name . _) name) (_ "it"))) (lisp-threads))
    "killing a thread"))

(define (threads-showing?)
  (let ((buf (buffer-for-path "*threads*"))) (and buf (equal? buf (%editor-active-buffer (editor-pane-id))))))

(define (threads-link)
  (let ((link (%editor-markdown-link (editor-pane-id))))
    (and link (string? (car link)) (string-prefix? "thr:kill:" (car link))
         (string->number (substring (car link) 9 (string-length (car link)))))))

(add-handler *key-handlers* 14 :threads-return
  (lambda (k) (and (equal? k "return") (editor-typing?) (threads-showing?)
                   (begin (let ((i (threads-link))) (if i (lisp-kill-thread i) (echo "no [kill] here"))) #t))))
(add-handler *text-handlers* 43 :threads-keys
  (lambda (s) (and (editor-typing?) (threads-showing?) (equal? s "g") (begin (lisp-threads) #t))))
(add-handler *click-handlers* 70 :threads-click
  (lambda (x y shift)
    (let ((hit (%pane-at x y)))
      (and (not (menu-open?)) hit (equal? (cadr hit) "editor") (threads-showing?)
           (begin (%editor-act (editor-pane-id) "click" #f x y)
                  (let ((i (threads-link))) (when i (lisp-kill-thread i)))
                  #t)))))

; ── Systems ───────────────────────────────────────────────────────────────

(define (project-asd)
  ; The system named by the nearest .asd at or above the active buffer's
  ; directory, or #f.
  (let ((path (buffer-path (%editor-active-buffer (editor-pane-id)))))
    (let loop ((dir (and path (path-parent path))) (up 0))
      (and dir (< up 8)
           (let* ((files (%os-dir dir))
                  (asd (and (list? files) (find (lambda (f) (string-suffix? ".asd" f)) files))))
            (if asd (substring asd 0 (- (string-length asd) 4)) (loop (path-parent dir) (+ up 1))))))))

(define (lisp-load-system (name #f))
  "Load the ASDF system NAME (the project's .asd offered) -- M-x
  lisp-load-system. Its compiler's output goes to the REPL; a failure is a
  break, as a send's is. After it, its body macros indent as bodies."
  (if (not name)
      (read-minibuffer "Load system: " lisp-load-system #f (project-asd))
      (cond ((not (swank-server?)) (echo "loading a system needs SBCL over Swank"))
            ((not (sbcl-running?)) (echo "SBCL is not running: a send starts it"))
            (else
              (*transcript-append* (string-append ";; load-system: " name) :accent)
              (swank-eval-async (sbcl-conn) (string-append "(asdf:load-system " (lisp-string name) ")")
                                (lambda (r)
                                  (send-answer "load-system" name r)
                                  (lisp-learn-body-macros! "(edit-serve::all-body-macros)")))))))

; ── Body macros, for the indenter ─────────────────────────────────────────

(define (lisp-learn-body-macros! form)
  ; Ask FORM for macro names taking a body; tell the indenter each.
  (swank-ask-async (sbcl-conn) form
                   (lambda (names) (when (list? names) (for-each (lambda (n) (when (string? n) (%lisp-body-form n))) names)))))

(define (lisp-after-send! run r)
  ; After a send RUN answered R: what it defined that the indenter should
  ; know.
  (when (and (swank-server?) (eq? (%alist-ref r :status #f) 'ok)
             (string-contains (string-downcase run) "defmacro"))
    (lisp-learn-body-macros! (string-append "(edit-serve::body-macros " (lisp-string (lisp-buffer-package)) " " (lisp-string run) ")"))))

(for-each (lambda (row)
            (bind-key (car row) (lisp-key (cadr row)))
            (hash-table-set! *editor-key-labels* (car row) (caddr row)))
          (list (list "C-c return" lisp-macroexpand "lisp-macroexpand")
                (list "C-c M-m" lisp-macroexpand-all "lisp-macroexpand-all")
                (list "C-c M-d" lisp-disassemble "lisp-disassemble")
                (list "C-c C-d a" lisp-apropos "lisp-apropos")
                (list "C-c C-d f" lisp-describe-full "lisp-describe-full")
                (list "C-c C-t" lisp-toggle-trace "lisp-toggle-trace")))
