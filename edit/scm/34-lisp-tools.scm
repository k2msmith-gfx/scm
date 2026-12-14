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
  (cond ((not (sbcl-running?)) (echo "SBCL is not running: a send starts it"))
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
      (cond ((not (sbcl-running?)) (echo "SBCL is not running: a send starts it"))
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
  (when (and (eq? (%alist-ref r :status #f) 'ok)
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

; ── The keys, on one page ─────────────────────────────────────────────────
; Every Swank function and its key, by what it is for (k2, 2026-12-14:
; "a special markdown help ... that shows all the swank functions and their
; keys"). The keymap's keys are looked up live: one this host does not bind
; (the modeler has its own C-c C-z) says so. The page keys -- the
; debugger's, the inspector's, the REPL's at a break -- are handlers, not
; bindings, and are listed as they are.

(define *swank-key-sections*
  ; (heading note rows), each row (binding command what): a binding is
  ; checked against the keymap; "M-x" is a command by its name; #f is a
  ; page's key, NAME then the key itself.
  '(("Starting and connecting" "M-x and the name. The first send from a Lisp buffer starts SBCL too."
     (("M-x" "sbcl-start" "start SBCL, with Swank and edit's library loaded")
      ("M-x" "sbcl-connect" "attach to a Swank some other program started: HOST:PORT")
      ("M-x" "remote-stop" "stop the SBCL edit started, or detach from one it attached to (left running)")
      ("M-x" "sbcl-restart" "a fresh SBCL: everything sent is gone")
      ("M-x" "remote-interrupt" "stop the send that is running: a break, in the debugger")
      ("M-x" "lisp-load-system" "asdf:load-system, the project's .asd offered")
      ("M-x" "lisp-threads" "the image's threads, each with a [kill]")))
    ("Sending code" "From a Lisp buffer; the answer is in the REPL and the echo area, the compiler's warnings underlined at their forms."
     (("C-M-x" "eval-defun" "the top-level form at the cursor: a definition is compiled, anything else evaluated")
      ("C-c C-c" "lisp-compile-defun" "compile the top-level form at the cursor")
      ("C-x C-e" "eval-last-sexp" "evaluate the expression before the cursor")
      ("C-u C-x C-e" "lisp-eval-and-insert" "... and insert its value in the buffer")
      ("C-c C-r" "eval-region" "evaluate the region")
      ("C-c M-c" "lisp-compile-region" "compile the region")
      ("C-c C-b" "eval-buffer" "evaluate the whole buffer, unsaved edits included")
      ("C-c C-k" "lisp-compile-and-load-buffer" "compile the file and load it (who-calls needs compiled code)")
      ("C-c M-k" "lisp-compile-file-only" "compile the file without loading it")
      ("C-c C-l" "eval-file" "load a file")
      ("C-c C-p" "lisp-pprint-eval" "evaluate, the value pretty-printed in a page")
      ("C-c S-;" "lisp-eval-expression" "evaluate an expression typed in the minibuffer")
      ("C-c S-e" "lisp-edit-value" "edit a variable's value in the minibuffer and set it")
      ("C-c C-u" "lisp-undefine-function" "fmakunbound the function at the cursor")))
    ("The REPL" "SBCL's own REPL, in the REPL pane."
     (("C-c C-z" "repl" "to the REPL; C-x o back to the file")
      (#f "TAB" "complete from the image, in a file or at the prompt")
      (#f "0-9" "at a break, on an empty prompt: take that restart")
      (#f "a / q" "at a break: abort the innermost send / give every send up")
      (#f "c / r" "at a break: CONTINUE / RETRY, when the break has them")
      (#f "e" "at a break: the calls and their locals")))
    ("The debugger" "A send that breaks lists its restarts in the REPL; the debugger is the break as a page."
     (("C-h e" "view-debugger" "the innermost break as a page: restarts and calls, each a link")
      (#f "n / p" "next / previous call")
      (#f "RET, v" "go to the call's source, at the subform")
      (#f "t" "show or hide the call's locals")
      (#f "e" "evaluate an expression in the call, its locals in scope")
      (#f "i" "inspect an expression in the call")
      (#f "r" "restart the call")
      (#f "R" "return a value from the call; the send goes on with it")
      (#f "0-9" "take that restart (a click on one does too)")
      (#f "a" "abort this break")
      (#f "q" "leave the page")))
    ("The inspector" "An object as a page whose parts are links."
     (("C-c S-i" "lisp-inspect" "inspect a value; the expression before the cursor is offered")
      (#f "RET, click" "inspect a part, or do an action ([set value], [remove])")
      (#f "l / r" "back / forward")
      (#f "g" "inspect the object again")
      (#f "m" "more of a long object, 500 parts at a time")
      (#f "*" "the part under the cursor to the REPL, as *")
      (#f "q" "leave the page")))
    ("Finding" "SBCL is asked first, so a definition sent and never saved is found."
     (("M-." "find-definition-at-point" "go to the definition of the name at the cursor")
      ("M-," "go-back-from-definition" "back to where M-. was pressed")
      ("C-M-." "find-definition" "go to a definition, the name typed")
      ("M-S-/" "find-references-at-point" "every use of the name at the cursor in the project")
      ("C-c C-w c" "lisp-who-calls" "who calls the function (compiled code only: C-c C-k, C-c C-c, C-M-x)")
      ("C-c C-w w" "lisp-calls-who" "what the function calls")
      ("C-c C-w r" "lisp-who-references" "who references the variable")
      ("C-c C-w b" "lisp-who-binds" "who binds it")
      ("C-c C-w s" "lisp-who-sets" "who sets it")
      ("C-c C-w m" "lisp-who-macroexpands" "who uses the macro")
      ("C-c C-w a" "lisp-who-specializes" "the methods specialized on the class")))
    ("Documentation and tools" ""
     (("C-c C-d d" "editor-describe" "the name's signature and docstring")
      ("C-c C-d f" "lisp-describe-full" "SBCL's own describe, everything it says")
      ("C-c C-d a" "lisp-apropos" "the names containing a string, with their docs")
      ("C-c return" "lisp-macroexpand" "expand the macro form at the cursor once")
      ("C-c M-m" "lisp-macroexpand-all" "expand it fully")
      ("C-c M-d" "lisp-disassemble" "disassemble the function at the cursor")
      ("C-c C-t" "lisp-toggle-trace" "trace the function, or untrace it: its calls are said in the REPL")))
    ("The threads page" "M-x lisp-threads."
     ((#f "RET, click" "kill the thread")
      (#f "g" "list them again")
      (#f "q" "leave the page")))))

(define (swank-key-shown key)
  ; A binding as a person reads it: "C-c S-i" as C-c I, "return" as RET.
  (let loop ((ks (map (lambda (k)
           (cond ((equal? k "return") "RET")
                 ((equal? k "S-;") ":")
                 ((equal? k "M-S-/") "M-?")
                 ((and (= (string-length k) 3) (string-prefix? "S-" k)) (string (char-upcase (string-ref k 2))))
                 (else k)))
                       (string-split key " ")))
             (out ""))
    (cond ((null? ks) out)
          ((equal? out "") (loop (cdr ks) (car ks)))
          (else (loop (cdr ks) (string-append out " " (car ks)))))))

(define (swank-keys-bound)
  ; Every key the keymap and the panes' keymaps bind.
  (append (map car (keys-into *keymap* ""))
          (append-map (lambda (id) (map car (keys-into (hash-table-ref *pane-keymaps* id) "")))
                      (hash-table-keys *pane-keymaps*))))

(define (swank-keybindings-markdown)
  "Every Swank function and its key, by what it is for, as markdown."
  (let ((out (open-output-string))
        (bound (swank-keys-bound)))
    (display "# SBCL over Swank: the keys\n\n" out)
    (display "What edit does with an SBCL, SLIME's way (`docs/swank-plan.md`). The keymap's keys are looked up as the page is made; C-h k and a key says more of one.\n" out)
    (for-each
      (lambda (section)
        (match section
          ((heading note rows)
            (display (string-append "\n## " heading "\n\n") out)
            (unless (equal? note "") (display (string-append note "\n\n") out))
            (for-each
              (lambda (row)
                (match row
                  ((binding name what)
                    (display
                      (cond ((equal? binding "M-x") (string-append "- `M-x " name "` — " what "\n"))
                            ((not binding) (string-append "- `" name "` — " what "\n"))
                            ((member binding bound)
                              (string-append "- `" (swank-key-shown binding) "` — **" name "** — " what "\n"))
                            (else
                              (string-append "- `" (swank-key-shown binding) "` — **" name "** — " what " *(not bound here: M-x " name ")*\n")))
                      out))))
              rows))))
      *swank-key-sections*)
    (get-output-string out)))

(define (view-swank-keybindings)
  "Every Swank function and its key, on one page: sending, the REPL, the
  debugger, the inspector, finding, the tools. Opens in the reading view,
  C-c C-v flips to source."
  (show-markdown-doc "*swank-keys*" (swank-keybindings-markdown))
  (echo "Swank's keys -- q leaves, C-h b has every key"))
