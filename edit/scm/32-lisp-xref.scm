;## 32-lisp-xref.scm — finding things in SBCL over Swank (docs/swank-plan.md,
;## W5): M-. asks Swank where a name is defined before the project's own
;## index (27-lisp's), and SLIME's who-calls family lists into the
;## minibuffer as M-? does (10-xref), RET going to the place.
;##
;##   C-c C-w c  who calls the function at the point
;##   C-c C-w w  what it calls
;##   C-c C-w r  who references the variable      C-c C-w b  who binds it
;##   C-c C-w s  who sets it                       C-c C-w m  who macroexpands
;##   C-c C-w a  methods specialized on the class
;##
;## A place Swank gives is (:offset START OFF) into a file or a buffer as it
;## was compiled; when lines have moved since, the snippet Swank keeps with
;## it finds the form again.

(define (location-snippet loc)
  ; The snippet hint of a Swank location, or #f.
  (match loc
    ((:location where pos . hints)
      (let loop ((hs hints))
        (match hs
          (((:snippet s) . _) s)
          ((:snippet s . _) s)
          ((_ . rest) (loop rest))
          (_ #f))))
    (_ #f)))

(define (text-of-place file)
  ; FILE's text as edit has it: an open buffer's (unsaved edits included),
  ; else the file on disk; #f when neither.
  (let ((buf (buffer-for-path file)))
    (cond (buf (let ((eid (editor-pane-id)))
                 (let loop ((bs (%buffer-mru eid)))
                   (match bs
                     (() (and (file-exists? file) (slurp file)))
                     ((b . rest) (if (equal? (real-file (%buffer-path eid b)) (real-file file))
                                     (%text (%buffer-text eid b))
                                     (loop rest)))))))
          ((file-exists? file) (slurp file))
          (else #f))))

(define (string-index-from text pattern from)
  ; Where PATTERN next occurs in TEXT at or after FROM, or #f.
  (let ((hit (string-contains (substring text from (string-length text)) pattern)))
    (and hit (+ from hit))))

(define (snippet-found text at snippet)
  ; AT, or where SNIPPET's first line is nearest AT when the text there no
  ; longer begins with it (lines moved since it was compiled).
  (let* ((head (let ((nl (string-contains snippet "\n")))
                 (string-trim-both (if nl (substring snippet 0 nl) snippet))))
         (head (if (> (string-length head) 40) (substring head 0 40) head)))
    (cond ((or (string=? head "") (not at)) at)
          ((and (<= (+ at (string-length head)) (string-length text))
                (string=? (substring text at (+ at (string-length head))) head))
            at)
          (else
            (let loop ((from 0) (best #f))
              (let ((hit (string-index-from text head from)))
                (if (not hit)
                    (or best at)
                    (loop (+ hit 1) (if (or (not best) (< (abs (- hit at)) (abs (- best at)))) hit best)))))))))

(define (swank-place loc (inner #f))
  "Swank's LOCATION as a site (path line column), or #f. INNER, a name:
  the place is a definition that mentions it (who-calls), and the site is
  the first `(INNER` within that form."
  (match (location-place loc)
    ((file at line)
      (let ((text (text-of-place file)))
        (and text
             (let* ((at (if at (snippet-found text (min at (string-length text)) (or (location-snippet loc) "")) #f))
                    (at (if (and at inner)
                            (let* ((low (string-downcase text))
                                   (end (or (string-index-from low "\n(" (+ at 1)) (string-length text)))
                                   (hit (string-index-from low (string-append "(" (string-downcase inner)) at)))
                              (if (and hit (< hit end)) hit at))
                            at))
                    (lc (cond (at (offset->line+column text at))
                              (line (list line 0))
                              (else (list 0 0)))))
               (list file (car lc) (cadr lc))))))
    (_ #f)))

(define (swank-definition-sites name)
  "Where Swank says NAME is defined, as sites (path line column dspec):
  what was compiled from a buffer (C-M-x) or loaded from a file."
  (if (sbcl-running?)
      (let ((defs (swank-ask (sbcl-conn) (string-append "(swank:find-definitions-for-emacs " (lisp-string name) ")")
                             (lisp-buffer-package))))
        (if (list? defs)
            (filter-map (lambda (d)
                          (match d
                            ((dspec loc) (let ((site (swank-place loc))) (and site (append site (list dspec)))))
                            (_ #f)))
                        defs)
            '()))
      '()))

; ── Who calls, references, binds … ────────────────────────────────────────

(define *lisp-xref-kinds*
  ; key, Swank's type, what the list says, whether a place is a use of the
  ; name inside a definition (so RET goes to the use).
  '(("c" :calls "calls of" #t) ("w" :calls-who "calls made by" #f)
    ("r" :references "references to" #t) ("b" :binds "bindings of" #t)
    ("s" :sets "settings of" #t) ("m" :macroexpands "expansions of" #t)
    ("a" :specializes "methods specialized on" #f)))

(define (lisp-xref-sites type name inner?)
  ; ((label site) …) for Swank's xref TYPE of NAME.
  (let ((xs (swank-ask (sbcl-conn)
                       (string-append "(swank:xref " (symbol->string* type) " " (lisp-string name) ")")
                       (lisp-buffer-package))))
    (if (list? xs)
        (filter-map (lambda (x)
                      (match x
                        ((dspec loc)
                          (let ((site (swank-place loc (and inner? name))))
                            (and site (list (string-append dspec "  " (buffer-basename (car site)) ":" (number->string (+ (cadr site) 1)))
                                            site))))
                        (_ #f)))
                    xs)
        '())))

(define (symbol->string* k)
  ; :calls as Lisp writes it.
  (string-append ":" (keyword->string k)))

(define (lisp-xref key (name #f))
  "List Swank's answer to `who …` for NAME (the name at the point) in the
  minibuffer: typing narrows, RET goes there, M-, comes back. KEY is the
  last key of its C-c C-w binding: c calls, w callees, r references, b
  binds, s sets, m macroexpands, a specializes."
  (let* ((kind (assoc key *lisp-xref-kinds*))
         (name (or name (let ((tp (editor-text+point))) (editor-token-around (car tp) (cadr tp))))))
    (cond ((not kind) (echo "no xref " key))
          ((string=? name "") (echo "no name at point"))
          ((not (sbcl-running?)) (echo "SBCL is not running: a send starts it"))
          (else
            (let* ((rows (lisp-xref-sites (cadr kind) name (cadddr kind)))
                   (labels (map car rows))
                   (eid (editor-pane-id)))
              (if (null? rows)
                  ; SBCL keeps who calls what for compiled code only: C-c C-b
                  ; and C-x C-e evaluate, and record none.
                  (echo "no " (caddr kind) " " name " that SBCL knows -- it knows them in compiled code: C-c C-k, C-c C-c, C-M-x")
                  (begin
                    (read-minibuffer
                      (string-append (number->string (length rows)) " " (caddr kind) " " name ": ")
                      (lambda (ans)
                        (let ((row (find (lambda (r) (string=? (string-trim-both (car r)) (string-trim-both ans))) rows)))
                          (if row
                              (begin (push-definition-mark! eid) (goto-site (cadr row)))
                              (unless (string=? (string-trim-both ans) "") (echo "no such place: " ans)))))
                      labels)
                    (comp-open labels #f)))
              rows)))))

(define (lisp-who-calls (name #f)) "Who calls NAME -- C-c C-w c." (lisp-xref "c" name))
(define (lisp-calls-who (name #f)) "What NAME calls -- C-c C-w w." (lisp-xref "w" name))
(define (lisp-who-references (name #f)) "Who references NAME -- C-c C-w r." (lisp-xref "r" name))
(define (lisp-who-binds (name #f)) "Who binds NAME -- C-c C-w b." (lisp-xref "b" name))
(define (lisp-who-sets (name #f)) "Who sets NAME -- C-c C-w s." (lisp-xref "s" name))
(define (lisp-who-macroexpands (name #f)) "Who macroexpands NAME -- C-c C-w m." (lisp-xref "m" name))
(define (lisp-who-specializes (name #f)) "Methods specialized on NAME -- C-c C-w a." (lisp-xref "a" name))

(for-each (lambda (row)
            (bind-key (string-append "C-c C-w " (car row)) (lisp-key (cadr row)))
            (hash-table-set! *editor-key-labels* (string-append "C-c C-w " (car row)) (caddr row)))
          (list (list "c" lisp-who-calls "lisp-who-calls") (list "w" lisp-calls-who "lisp-calls-who")
                (list "r" lisp-who-references "lisp-who-references") (list "b" lisp-who-binds "lisp-who-binds")
                (list "s" lisp-who-sets "lisp-who-sets") (list "m" lisp-who-macroexpands "lisp-who-macroexpands")
                (list "a" lisp-who-specializes "lisp-who-specializes")))
