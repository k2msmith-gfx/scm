;;;; serve.lisp — edit's part of an SBCL that runs over Swank
;;;; (docs/swank-plan.md; it was a REPL server of its own until W9).
;;;;
;;;; Loaded into the image after Swank: by edit, when it starts SBCL
;;;; (30-swank's `swank-sbcl-args`), or sent as text over the connection to
;;;; an image edit attaches to (M-x sbcl-connect, W8). Swank carries the
;;;; requests, the REPL, breaks, the inspector and the rest; what is here is
;;;; what edit asks that Swank does not answer as edit wants it:
;;;;
;;;; - `send`: a buffer's send -- its forms in the buffer's package, or
;;;;   compiled as SLIME's C-c C-c (D2) -- with the compiler's warnings
;;;;   placed at their forms (L6). An error is Swank's break.
;;;; - completion and describe seen from a package, the argument hints the
;;;;   suggester is told (G7), and where a name is defined (M-.'s fallback).
;;;; - the read check (what SBCL's reader cannot read, L4) and whether a
;;;;   text is whole.
;;;; - the main thread's jobs: macOS lets only the main thread open a window
;;;;   or run an event loop (Cocoa, and SDL and GLFW over it), which a send
;;;;   -- on Swank's REPL thread -- cannot do itself; `(with-main-thread ()
;;;;   …)` can, in an SBCL edit started (whose main thread runs
;;;;   `run-main-thread-jobs`).
;;;; - the macros taking a body, for edit's indenter (W7).

(eval-when (:compile-toplevel :load-toplevel :execute)
  (require :sb-introspect))

(defpackage :edit-serve
  (:use :cl)
  (:export #:send #:complete-in #:describe-in #:hints-in #:read-check
           #:on-main-thread #:with-main-thread #:*main-thread-error*))

(in-package :edit-serve)

;;; ---- printing what the image says ---------------------------------------

(defun safely (thunk fallback)
  "THUNK's value, or FALLBACK if printing it fails: a broken PRINT-OBJECT
method must not cost the answer."
  (handler-case (funcall thunk)
    (error () fallback)))

(defun printed (v)
  (safely (lambda () (prin1-to-string v)) "#<unprintable>"))

(defun message-of (c)
  "C's report on one line: SBCL lays a report out over several (\"The
value~%  5~%is not of type~%  LIST\"), and an editor's echo line shows the
first. The `Stream: …` paragraph its reader errors end in is taken off."
  (let* ((text (safely (lambda () (princ-to-string c))
                       (format nil "~a (unprintable report)" (type-of c))))
         (cut (search (format nil "~%~%") text))
         (text (string-trim '(#\Space #\Newline) (if cut (subseq text 0 cut) text))))
    (with-output-to-string (out)
      (let ((space nil))
        (loop for ch across text
              do (if (member ch '(#\Space #\Newline #\Tab))
                     (setf space t)
                     (progn (when space (write-char #\Space out) (setf space nil))
                            (write-char ch out))))))))

(defun lowercase-name (s)
  "S as a reader would have to be given it, lower case: a name with lower case
letters of its own is written |Like This|."
  (let ((name (symbol-name s)))
    (if (some #'lower-case-p name)
        (format nil "|~a|" name)
        (string-downcase name))))

(defun lambda-list-text (name list)
  "\"(name a b &rest c)\": names lower case, and no package prefixes. A
quoted default is written 'x, and of an optional or key parameter only
what a caller needs: (radius 1) or radius, never its supplied-p variable."
  (labels ((walk (x)
             (cond ((and (symbolp x) (keywordp x)) (format nil ":~a" (string-downcase (symbol-name x))))
                   ((symbolp x) (string-downcase (symbol-name x)))
                   ((and (consp x) (eq (car x) 'quote) (consp (cdr x)) (null (cddr x)))
                    (format nil "'~a" (walk (cadr x))))
                   ((consp x) (format nil "(~{~a~^ ~})" (mapcar #'walk (proper-part x))))
                   (t (printed x))))
           (parameter (x)
             ;; (var default supplied-p) -> (var default); (var nil) -> var
             (if (and (consp x) (listp (cdr x)) (symbolp (car x)))
                 (let ((x (if (cddr x) (list (car x) (cadr x)) x)))
                   (walk (if (and (cdr x) (null (cadr x))) (car x) x)))
                 (walk x)))
           (proper-part (x)
             (loop for tail on x collect (car tail)
                   unless (listp (cdr tail)) collect '|.| and collect (cdr tail))))
    (let ((after-key nil))
      (format nil "(~a~{ ~a~})" name
              (mapcar (lambda (x)
                        (when (member x '(&optional &key)) (setf after-key t))
                        (when (member x '(&rest &body &aux &allow-other-keys)) (setf after-key nil))
                        (if (and after-key (consp x)) (parameter x) (walk x)))
                      (proper-part list))))))

;;; ---- the main thread ----------------------------------------------------

(defvar *lock* (sb-thread:make-mutex :name "edit-serve") "Guards *JOBS*.")

(defvar *jobs* '() "Jobs for the main thread, oldest last.")
(defvar *jobs-ready* (sb-thread:make-semaphore :name "edit-serve jobs"))
(defvar *job* nil "The job the main thread is running, there.")
(defvar *main-thread-error* nil
  "The last error a job not waited for (`:wait nil`) raised on the main
thread, which has no one to answer it to.")

(defstruct job fn wait (done (sb-thread:make-semaphore)) values condition package out)

(defvar *jobs-running* nil
  "Is the main thread in RUN-MAIN-THREAD-JOBS? Not in an image edit
attached to (swank-plan W8): its main thread is the program's.")

(defun run-main-thread-jobs ()
  (setf *jobs-running* t)
  (loop
    (sb-thread:wait-on-semaphore *jobs-ready*)
    (let ((job (sb-thread:with-mutex (*lock*)
                 (prog1 (car (last *jobs*)) (setf *jobs* (butlast *jobs*))))))
      (let ((*job* job)
            (*package* (job-package job)))
        (catch job
          (handler-case
              (if (job-out job)
                  (let ((*standard-output* (job-out job)) (*error-output* (job-out job)) (*trace-output* (job-out job)))
                    (setf (job-values job) (multiple-value-list (funcall (job-fn job)))))
                  (setf (job-values job) (multiple-value-list (funcall (job-fn job)))))
            (error (c)
              (if (job-wait job)
                  (setf (job-condition job) c)
                  (setf *main-thread-error* c))))))
      (sb-thread:signal-semaphore (job-done job)))))

(defun on-main-thread (fn &key (wait t))
  "Call FN on the process's main thread, in this package. WAIT (the
default) returns its values here, prints what it prints with the send's
output, and raises here what it raises; giving the send up gives FN up
too. With WAIT nil, return at once and leave FN running — an event loop
that never returns — its errors in `*main-thread-error*`."
  (cond
    ((eq sb-thread:*current-thread* (sb-thread:main-thread))
      (funcall fn))
    ((not *jobs-running*)
      (error "The main thread is this program's own, not edit's: edit attached to it ~
              (M-x sbcl-connect), and nothing there runs jobs. Call FN from the program's ~
              own loop, or let edit start the SBCL (M-x sbcl-start)."))
    (t
      (let ((job (make-job :fn fn :wait wait :package *package* :out (and wait *standard-output*))))
        (sb-thread:with-mutex (*lock*) (push job *jobs*))
        (sb-thread:signal-semaphore *jobs-ready*)
        (when wait
          (let ((finished nil))
            (unwind-protect
                 (progn (sb-thread:wait-on-semaphore (job-done job))
                        (setf finished t))
              ;; Unwound while waiting (`:abort`, `:top`): stop the job too,
              ;; if the main thread is still in it -- and still owes the
              ;; semaphore, which it signals on the way out.
              (unless finished
                (ignore-errors
                 (sb-thread:interrupt-thread
                  (sb-thread:main-thread)
                  (lambda () (when (eq *job* job) (throw job nil))))))))
          (when (job-condition job) (error (job-condition job)))
          (values-list (job-values job)))))))

(defmacro with-main-thread ((&key (wait t)) &body body)
  "BODY on the process's main thread: `on-main-thread`."
  `(on-main-thread (lambda () ,@body) :wait ,wait))

;;; ---- evaluating a send's forms ------------------------------------------

(defvar *warnings* '()
  "The compiler's warnings for it, newest first, each (line . start): the
line as the output has it, and where the form it was said of begins in the
text it was sent in (*FORM-START*).")
(defvar *form-start* 0
  "Where the form being evaluated begins in the text eval-forms was given —
the user's own, inside `send` — as a character offset, past blank lines and
comments: a warning is marked at its form in the buffer (L6).")

(defun shortest-name (pkg)
  (reduce (lambda (a b) (if (< (length b) (length a)) b a))
          (package-nicknames pkg) :initial-value (package-name pkg)))

(defun failed (message)
  "Give the send up: its text did not read, MESSAGE says why. Never
returns; SEND answers (:read-error MESSAGE)."
  (throw 'request (list :error message)))

(defun eval-forms (code)
  "Every form of CODE, in order, in *PACKAGE*; the last one's values."
  (let ((in (make-string-input-stream code))
        (values '()))
    (loop
      (let* ((*form-start* (skip-blank code (file-position in)))
             (form (handler-case (read in nil in)
                    ;; What the send's text is, not what it did: no calls.
                    (end-of-file () (failed "end of file: a form is not closed"))
                    (reader-error (c) (failed (message-of c))))))
        (when (eq form in) (return values))
        (setf values (multiple-value-list (eval form)))
        ;; The REPL's history variables, as SBCL's own REPL keeps them.
        (setf *** ** ** * * (first values)
              /// // // / / values
              +++ ++ ++ + + form)))))

(defvar *print-package* nil
  "The package a send's values print in: the one `send` evaluated it in, so
a buffer's symbols print as that buffer would write them.")

(defun values-text (values)
  (let ((*package* (or *print-package* *package*)))
    (if values
        (format nil "~{~a~^, ~}" (mapcar #'printed values))
        "; No values")))

;;; ---- a buffer's send, through Swank (docs/swank-plan.md, W3) --------------

(defvar *compiling* nil
  "True while COMPILE-TEXT runs: the compiler's warnings come as Swank's
compiler conditions then, with where in the text, and are said once.")

(defvar *eval-lock* (sb-thread:make-mutex :name "edit-serve evaluation")
  "Held while code of the user's runs -- a send, a REPL line -- and while
READ-CHECK reads. The read check locks every package (KEYWORD too) as it
reads; under Swank it runs on a worker of its own, and a send interning a
keyword meanwhile would trip the lock (2026-12-13, the harness). Recursive:
a line typed in a send's break runs on the same thread.")

(defun locked-repl-eval (string)
  "Swank's REPL evaluation of STRING under *EVAL-LOCK*: what
`swank-repl:*listener-eval-function*` is set to when edit starts Swank."
  (sb-thread:with-recursive-lock (*eval-lock*)
    (funcall (find-symbol "REPL-EVAL" "SWANK-REPL") string)))

(defun send (package code &optional (mode "eval") filename position)
  "A buffer's send, as a Swank request evaluates it -- `(edit-serve:send
\"PKG\" \"…\")` on the REPL's thread: CODE's forms in order in PACKAGE (CL-USER,
saying so, when it does not exist), the last one's values printed as that
package writes them. The compiler's warnings are said in the output and
returned with where each one's form begins in CODE (L6). An error is left
to Swank's debugger, which serves it as a break; text that does not read
answers (:read-error MESSAGE) and breaks nothing. Answers (:ok VALUES-TEXT
WARNINGS WARNING-AT PACKAGE).

MODE is how (swank-plan D2): \"eval\" evaluates each form; \"defs\" (C-M-x)
compiles a form whose head begins DEF, as SLIME's C-c C-c, and evaluates
anything else; \"compile\" compiles the text as a file is compiled and loads
it (C-c C-c, C-c M-c, C-c C-k); \"pprint\" evaluates and pretty-prints the
values (C-c C-p). FILENAME is the buffer's file, for what is compiled, and
POSITION (a number, or its digits) where CODE begins in that buffer: a
compiled call's source is then a place in the buffer (W4)."
  (sb-thread:with-recursive-lock (*eval-lock*)
    (send-locked package code mode filename
                 (if (stringp position) (or (parse-integer position :junk-allowed t) 0) (or position 0)))))

(defun send-locked (package code &optional (mode "eval") filename (position 0))
  (multiple-value-bind (pkg note) (package-named package)
    (when note (format t "; ~a~%" note))
    (let* ((*warnings* '())
           (*package* pkg)
           (*print-package* pkg)
           (result
             (catch 'request
              (restart-case
               (handler-bind ((sb-kernel:redefinition-warning #'muffle-warning)
                              (warning
                                (lambda (w)
                                  ;; Compiling, Swank's own conditions say it,
                                  ;; and it must not be muffled here: Swank
                                  ;; signals it outwards before it makes one.
                                  (unless *compiling*
                                   (let ((line (format nil "; ~a: ~a"
                                                      (if (typep w 'style-warning) "style-warning" "warning")
                                                      (message-of w))))
                                    (push (cons line *form-start*) *warnings*)
                                    (format t "~a~%" line))
                                   (muffle-warning w)))))
                 (if (compiles-p mode code)
                     (compile-text code filename position)
                     (list :values (eval-forms code))))
               ;; Each send can be given up on its own, as serve.lisp's
               ;; break offered (L7): Swank's own abort goes to its top.
               (abort ()
                 :report "Give this send up."
                 (list :aborted))))))
      (finish-output)
      (let ((warnings (reverse *warnings*)))
        (case (first result)
          (:values (list :ok (if (equal mode "pprint") (pprinted-text (second result)) (values-text (second result)))
                         (mapcar #'car warnings) (mapcar #'cdr warnings)
                         (shortest-name *package*)))
          (:compiled (list :ok (if (second result)
                                   (values-text (third result))
                                   "; compilation failed")
                           (mapcar #'car warnings) (mapcar #'cdr warnings)
                           (shortest-name *package*)))
          (:aborted (list :aborted))
          ;; eval-forms' FAILED: the text did not read.
          (t (list :read-error (second result))))))))

(defun head-name (code)
  "The name at the head of CODE's first form, upcased and without its
package (`cl:defun` is DEFUN), or NIL: read off the text, interning nothing."
  (let* ((i (skip-blank code 0))
         (i (and (< i (length code)) (char= (char code i) #\() (1+ i))))
    (when i
      (let* ((end (or (position-if (lambda (c) (member c '(#\Space #\Tab #\Newline #\Return #\( #\) #\'))) code :start i)
                      (length code)))
             (token (subseq code i end))
             (colon (position #\: token :from-end t)))
        (string-upcase (if colon (subseq token (1+ colon)) token))))))

(defun compiles-p (mode code)
  (and (find-package "SWANK/BACKEND")
       (or (equal mode "compile")
           (and (equal mode "defs")
                (let ((head (head-name code)))
                  (and head (> (length head) 3) (string= "DEF" head :end2 3)))))))

(defun swank-backend (name)
  (symbol-function (find-symbol name "SWANK/BACKEND")))

(defun note-offset (location)
  "Where in the text compiled a Swank location (:location (:buffer B)
(:offset START OFFSET) HINTS) is; 0 when it says nowhere."
  (let ((pos (and (consp location) (third location))))
    (if (and (consp pos) (eq (first pos) :offset) (integerp (third pos)))
        (third pos)
        0)))

(defun defined-names (code)
  "The names CODE's forms define, `(defun sq …)` is SQ: what a compile
answers for a value, as an evaluated defun would."
  (let ((in (make-string-input-stream code)) (names '()))
    (ignore-errors
      (loop
        (let ((form (read in nil in)))
          (when (eq form in) (return))
          (when (and (consp form) (symbolp (first form))
                     (let ((h (symbol-name (first form)))) (and (> (length h) 3) (string= "DEF" h :end2 3)))
                     (consp (rest form)))
            (push (second form) names)))))
    (and names (list (first names)))))

(defun compile-text (code filename &optional (position 0))
  "CODE compiled as SLIME compiles a buffer's text -- a file's compilation,
then loaded -- each compiler condition said, and kept with where it is in
CODE. Answers (:compiled OK NAMES)."
  (let* ((type (find-symbol "COMPILER-CONDITION" "SWANK/BACKEND"))
         (ok (let ((*compiling* t)
                   ;; The compiler's own account of the temporary file it
                   ;; writes is not the user's: its conditions are said below.
                   (*compile-verbose* nil) (*compile-print* nil)
                   (*error-output* (make-broadcast-stream)))
               (handler-bind ((condition
                                (lambda (c)
                                  (when (typep c type)
                                    (let ((line (format nil "; ~(~a~): ~a"
                                                        (funcall (swank-backend "SEVERITY") c)
                                                        (funcall (swank-backend "MESSAGE") c))))
                                      (push (cons line (note-offset (funcall (swank-backend "LOCATION") c))) *warnings*)
                                      (format t "~a~%" line))))))
                 (let ((file (and filename (plusp (length filename)) filename)))
                   (funcall (swank-backend "SWANK-COMPILE-STRING") code
                            :buffer (or file "edit") :position position :filename file))))))
    (list :compiled ok (and ok (defined-names code)))))

(defun pprinted-text (values)
  (let ((*package* (or *print-package* *package*)) (*print-pretty* t) (*print-right-margin* 80))
    (if values
        (format nil "~{~a~^~%~}" (mapcar (lambda (v) (string-trim '(#\Newline #\Space) (with-output-to-string (s) (pprint v s)))) values))
        "; No values")))

(defun body-macro-p (symbol)
  "Does SYMBOL name a macro whose lambda list has &BODY -- one whose uses
indent as a body form? Swank's own rule (symbol-indentation), so edit's
indenter agrees with Emacs's."
  (let ((f (find-symbol "SYMBOL-INDENTATION" "SWANK")))
    (and f (macro-function symbol) (ignore-errors (funcall f symbol)) t)))

(defun body-macros (package code)
  "The names, lower case, of the macros CODE's forms define (DEFMACRO) in
PACKAGE that take a body: after a send, so edit indents their uses (W7)."
  (let ((*package* (or (find-package package) (find-package :cl-user)))
        (in (make-string-input-stream code)) (names '()))
    (ignore-errors
      (loop
        (let ((form (let ((*read-eval* nil)) (read in nil in))))
          (when (eq form in) (return))
          (when (and (consp form) (symbolp (first form)))
            (cond ((string= (symbol-name (first form)) "IN-PACKAGE")
                   (let ((p (find-package (string (second form))))) (when p (setf *package* p))))
                  ((and (string= (symbol-name (first form)) "DEFMACRO") (symbolp (second form))
                        (body-macro-p (second form)))
                   (push (string-downcase (symbol-name (second form))) names)))))))
    names))

(defun all-body-macros ()
  "Every macro taking a body in the image's own packages (not CL's, not
SBCL's): after a system is loaded."
  (let ((names '()))
    (dolist (p (user-packages))
      (unless (or (eq p (find-package :common-lisp)) (sbcl-package-p p)
                  (eql 0 (search "SWANK" (package-name p))) (eql 0 (search "EDIT-SERVE" (package-name p))))
        (do-symbols (s p)
          (when (and (eq (symbol-package s) p) (body-macro-p s))
            (pushnew (string-downcase (symbol-name s)) names :test #'string=)))))
    names))

(defun evaluated (code)
  "CODE's first form read in CL-USER and evaluated: its value, as data. A
Swank request's own form is read in a package that uses no other, so the
editor's questions written in plain Common Lisp come through this."
  (let ((*package* (find-package :cl-user)))
    (eval (read-from-string code))))

;;; ---- scratch packages, for the read check --------------------------------

(defvar *packages-lock* (sb-thread:make-mutex :name "edit-serve packages")
  "Held while a scratch package lives, and while the package list is
walked: under Swank, questions run on workers side by side, and a walk that
meets a scratch package as it is deleted fails on it.")

(defmacro with-packages-held (&body body)
  `(sb-thread:with-recursive-lock (*packages-lock*) ,@body))

(defun user-packages ()
  "Every package but the scratch ones: those come and go as a read check
runs on another thread."
  (with-packages-held
    (remove-if (lambda (p)
                 (let ((n (package-name p)))
                   (or (null n) (eql 0 (search "EDIT-SERVE-SCRATCH-" n)))))
               (list-all-packages))))

(defun scratch-package ()
  "A package to read in that interns nothing in the user's: the same
use-list as *PACKAGE*, so `car` still reads as CL's."
  (make-package (format nil "EDIT-SERVE-SCRATCH-~a" (random most-positive-fixnum))
                :use (package-use-list *package*)))

(defun reading-readtable ()
  "The current readtable, but `#.` reads its form and evaluates nothing."
  (let ((rt (copy-readtable)))
    (set-dispatch-macro-character #\# #\. (lambda (s c n) (declare (ignore c n)) (read s t nil t) nil) rt)
    rt))

;;; ---- read-check: what SBCL's reader cannot read (L4) ---------------------

(defun line-and-column (text position)
  "POSITION, a character index into TEXT, as (line column), both from 0."
  (let ((line 0) (start 0))
    (loop for i below (min position (length text))
          when (char= (char text i) #\Newline)
            do (incf line) (setf start (1+ i)))
    (list line (- position start))))

(defun read-check (text)
  "Read TEXT, a buffer, to its end as SBCL would load it — each form in the
package of the `in-package` before it — and answer T, or (line column
message) where the reader stopped: just past what it could not read, in
SBCL's words. Nothing is evaluated (`#.` reads its form and runs nothing)
and nothing is left behind: forms are read in a throwaway package with the
real one's use-list, and every other package is locked meanwhile, so
`pkg::new-name` cannot intern there. Under *EVAL-LOCK*: nothing of the
user's runs meanwhile to find the packages locked."
  (sb-thread:with-recursive-lock (*eval-lock*)
    (with-packages-held (read-check-locked text))))

(defun read-check-locked (text)
  (let* ((in (make-string-input-stream text))
         (scratch (scratch-package))
         (*package* scratch)
         (*readtable* (reading-readtable))
         (*read-eval* nil)
         (locked '()))
    (unwind-protect
         (progn
           (dolist (p (list-all-packages))
             (unless (or (eq p scratch) (sb-ext:package-locked-p p))
               (sb-ext:lock-package p)
               (push p locked)))
           (loop
             (let* ((start (file-position in))
                    (form (handler-case
                              (handler-case (read in nil in)
                                ;; A name the reader would intern in a real
                                ;; package: read the form again for its syntax
                                ;; alone.
                                (sb-ext:package-locked-error ()
                                  (file-position in start)
                                  (let ((*read-suppress* t)) (read in nil in) nil)))
                            ((or reader-error end-of-file) (c)
                              (return (append (line-and-column text (file-position in))
                                              (list (if (typep c 'end-of-file) "end of file" (message-of c)))))))))
               (when (eq form in) (return t))
               ;; (in-package :shapes): the rest reads as SHAPES would see it.
               (when (and (consp form) (symbolp (car form)) (string= (symbol-name (car form)) "IN-PACKAGE")
                          (consp (cdr form)) (typep (cadr form) '(or string symbol character)))
                 (let ((pkg (find-package (string (cadr form)))))
                   (when pkg
                     (let ((next (make-package (format nil "EDIT-SERVE-SCRATCH-~a" (random most-positive-fixnum))
                                               :use (package-use-list pkg))))
                       (delete-package *package*)
                       (setf scratch next *package* next))))))))
      (dolist (p locked) (sb-ext:unlock-package p))
      (when (package-name *package*) (delete-package *package*)))))

;;; ---- complete and describe ----------------------------------------------

(defun meaningful-p (s)
  (or (fboundp s) (boundp s) (find-class s nil) (special-operator-p s)))

(defun completions (prefix)
  "The names PREFIX begins, sorted: the symbols *PACKAGE* can see that name
something, or with `pkg:` the package's external ones (`pkg::`, all of its
own), and package names themselves as `pkg:`."
  (let ((names '())
        (colon (position #\: prefix)))
    (flet ((starts (name part) (and (>= (length name) (length part))
                                    (string-equal part name :end2 (length part)))))
      (cond
        ((eql colon 0) nil)                 ; keywords: too many to be useful
        (colon
         (let* ((pkg-name (subseq prefix 0 colon))
                (double (and (< (1+ colon) (length prefix)) (char= (char prefix (1+ colon)) #\:)))
                (part (subseq prefix (+ colon (if double 2 1))))
                (pkg (find-package (string-upcase pkg-name))))
           (when pkg
             (flet ((take (s)
                      (when (and (starts (symbol-name s) part) (meaningful-p s))
                        (push (format nil "~a~a~a" (string-downcase pkg-name) (if double "::" ":") (lowercase-name s))
                              names))))
               (if double
                   (do-symbols (s pkg) (when (eq (symbol-package s) pkg) (take s)))
                   (do-external-symbols (s pkg) (take s)))))))
        (t
         (do-symbols (s *package*)
           (when (and (starts (symbol-name s) prefix) (meaningful-p s))
             (push (lowercase-name s) names)))
         (dolist (p (user-packages))
           (dolist (n (cons (package-name p) (package-nicknames p)))
             (when (and (starts n prefix) (plusp (length prefix)))
               (push (format nil "~a:" (string-downcase n)) names)))))))
    (sort (remove-duplicates names :test #'string=) #'string<)))

(defun find-named (name)
  "The symbol NAME names, as the reader would take it, without interning:
`foo`, `pkg:foo`, `pkg::foo`, `|Mixed|`. NIL when there is none."
  (let* ((colon (position #\: name))
         (pkg (if (and colon (plusp colon)) (find-package (string-upcase (subseq name 0 colon))) *package*))
         (base (if colon (string-left-trim ":" (subseq name colon)) name))
         (key (if (and (> (length base) 1) (char= (char base 0) #\|) (char= (char base (1- (length base))) #\|))
                  (subseq base 1 (1- (length base)))
                  (string-upcase base))))
    (and pkg (plusp (length key)) (find-symbol key (if (eql colon 0) (find-package :keyword) pkg)))))

(defun describe-parts (s &optional shown)
  "What describe says of symbol S: (kind value signature doc), the last two
NIL when there are none. SHOWN: the name the signature is written with, S's
own lower-case name when not given."
  (let* ((fn (and (fboundp s) (not (special-operator-p s)) (not (macro-function s)) (fdefinition s)))
         (kind (cond ((special-operator-p s) "special operator")
                     ((macro-function s) "macro")
                     ((typep fn 'generic-function) "generic function")
                     (fn "procedure")
                     ((boundp s) (if (constantp s) "constant" "variable"))
                     (t "class")))
         (lambda-list (and (fboundp s)
                           (ignore-errors (sb-introspect:function-lambda-list
                                           (or (macro-function s) (fdefinition s))))))
         (signature (and (fboundp s) (lambda-list-text (or shown (lowercase-name s)) lambda-list)))
         (doc (or (and (fboundp s) (documentation s 'function))
                  (and (boundp s) (documentation s 'variable))
                  (and (find-class s nil) (documentation s 'type))))
         (value (cond ((fboundp s) (printed (if (macro-function s) (macro-function s) (fdefinition s))))
                      ((boundp s) (let ((*print-length* 20) (*print-level* 4)) (printed (symbol-value s))))
                      (t (printed (find-class s))))))
    (list kind value signature doc)))

;;; ---- a buffer's package -------------------------------------------------
;;; A send from a buffer is read and evaluated in the package of the
;;; nearest `(in-package …)` above it, as SLIME's are — the editor finds the
;;; name in the text and asks through an ordinary `eval` of these. The REPL
;;; panel's lines are evaluated in the connection's own *PACKAGE*.

(defun package-named (name)
  "The package NAME (as `find-package` takes it), else CL-USER and a note
saying so."
  (let ((pkg (and name (plusp (length name)) (find-package name))))
    (if pkg
        (values pkg nil)
        (values (find-package :cl-user)
                (format nil "package ~a does not exist yet: read in CL-USER" name)))))

(defun complete-in (package prefix)
  "The names PREFIX begins, as `complete` answers them, seen from PACKAGE."
  (let ((*package* (package-named package)))
    (completions prefix)))

(defun sbcl-package-p (p)
  (let ((n (package-name p)))
    (and (> (length n) 3) (string= "SB-" n :end2 3))))

(defun exported-elsewhere (name)
  "For a NAME without a package that *PACKAGE* does not see as a function:
the function of that name ONE loaded package exports (not CL's, not
SBCL's own) -- a library's verb asked for from a package that does not use
it, as cl-ray's add-sphere at a REPL still in CL-USER. NIL for none, or
more than one."
  (and (not (find #\: name))
       (let ((key (string-upcase name)) (found '()))
         (dolist (p (user-packages))
           (unless (or (eq p (find-package :common-lisp)) (eq p (find-package :keyword)) (sbcl-package-p p))
             (multiple-value-bind (s how) (find-symbol key p)
               (when (and (eq how :external) (eq (symbol-package s) p)
                          (fboundp s) (not (special-operator-p s)))
                 (pushnew s found)))))
         (and found (null (cdr found)) (car found)))))

(defun seen-from-here (name)
  "The symbol NAME names seen from *PACKAGE*, and the name to write it with:
its own, or -- a function only another package exports (exported-elsewhere)
-- `pkg:name`, and a note saying where it is and how to reach it. Values
symbol, shown name (NIL: its own) and note (NIL: none); NIL when nothing."
  (let ((s (find-named name)))
    (if (and s (fboundp s))
        (values s nil nil)
        (let ((e (exported-elsewhere name)))
          (if (null e)
              (values (and s (meaningful-p s) s) nil nil)
              (let* ((home (symbol-package e))
                     (user (find-if (lambda (p) (not (sbcl-package-p p))) (package-used-by-list home)))
                     (pkg (string-downcase (package-name home)))
                     (shown (format nil "~a:~a" pkg (lowercase-name e))))
                (values e shown
                        (format nil "~a is ~a's and not seen from ~a~@[: (in-package :~(~a~)) first~], or write ~a."
                                (lowercase-name e) (package-name home) (package-name *package*)
                                (and user (package-name user)) shown))))))))

(defun describe-in (package name)
  "(kind signature doc) of NAME seen from PACKAGE — \"\" where there is
none — or NIL when it names nothing. A function only another package
exports is described as `pkg:name`, its documentation led by where it is
(seen-from-here)."
  (let ((*package* (package-named package)))
    (multiple-value-bind (s shown note) (seen-from-here name)
      (and s
           (destructuring-bind (kind value signature doc) (describe-parts s shown)
             (declare (ignore value))
             (list kind (or signature "")
                   (cond ((and note doc) (format nil "~a~%~%~a" note doc))
                         (note note)
                         (t (or doc "")))))))))

;;; ---- what the suggester is told (G7) -------------------------------------

(defun split-names (text)
  "TEXT's words, as split at spaces."
  (loop with at = 0 and n = (length text)
        for start = (position #\Space text :start at :test-not #'char=)
        while start
        collect (let ((end (or (position #\Space text :start start) n)))
                  (prog1 (subseq text start end) (setf at end)))))

(defun hints-in (package names whole)
  "For the suggester: each of NAMES (a string of names, or a list of them)
that names a function or macro
seen from PACKAGE, and is not the standard language's, as its signature
and its documentation -- all of it for the first WHOLE of them, its first
line for the rest -- in the order given. The model knows Common Lisp; it
does not know the verbs of what is loaded, and these are them."
  (let ((*package* (package-named package))
        (cl (find-package :common-lisp))
        (out '())
        (n 0)
        (whole (if (stringp whole) (or (parse-integer whole :junk-allowed t) 0) whole)))
    (dolist (name (if (stringp names) (split-names names) names) (nreverse out))
      (multiple-value-bind (s shown note) (ignore-errors (seen-from-here name))
        (when (and s (fboundp s) (not (special-operator-p s))
                   (not (eq (symbol-package s) cl)))
          (destructuring-bind (kind value signature doc) (describe-parts s shown)
            (declare (ignore kind value))
            (let* ((doc (if note (format nil "~a~@[~%~a~]" note doc) (or doc "")))
                   (line (subseq doc 0 (or (position #\Newline doc) (length doc))))
                   (text (if (< n whole)
                             (subseq doc 0 (min (length doc) 2000))
                             line)))
              (incf n)
              (push (if (plusp (length text))
                        (format nil "~a~%~a" signature text)
                        signature)
                    out))))))))

;;; ---- where a form begins ------------------------------------------------

(defun skip-blank (text at)
  "The first position from AT in TEXT that is not white space or a
comment: where a top-level form begins whose reading began at AT."
  (let ((n (length text)))
    (loop
      (cond ((>= at n) (return n))
            ((member (char text at) '(#\Space #\Tab #\Newline #\Return #\Page)) (incf at))
            ((char= (char text at) #\;)
             (setf at (or (position #\Newline text :start at) n)))
            ((and (char= (char text at) #\#) (< (1+ at) n) (char= (char text (1+ at)) #\|))
             (setf at (let ((end (search "|#" text :start2 (+ at 2)))) (if end (+ end 2) n))))
            (t (return at))))))

