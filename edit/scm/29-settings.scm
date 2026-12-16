;;; 29-settings.scm — a value changed where it is read.
;;;
;;; Kevin, 2026-12-06 (in ray's modeler): "on a view-* page (a markup page in
;;; the editor), if you click on a setting, a small little UI gadget appears
;;; over the value and you can change it. examples: a mouse thumbwheel for
;;; values; a toggle for on/off, yes/no. values would have to change
;;; appropriately; for example integer values should stay integer, float
;;; should stay float"; "for most values, you would want to be able to type
;;; something in as well as use mouse"; and of where it lives, "there might
;;; be standalone editor settings we may want to change (theme etc.)".
;;;
;;; THREE PARTS, each usable without the next.
;;;
;;; THE GADGET — (edit-value-at RECT SPEC). SPEC says what a value is: its
;;; kind, how to read it, how to set it, its limits. RECT is where it is
;;; drawn, in window pixels. What opens there is by kind:
;;;
;;;   an on/off        flips at once
;;;   one of a list    a menu, under the value
;;;   anything else    a little field over the value, its text selected so
;;;                    typing replaces it. Return keeps it, Escape puts the
;;;                    old value back, a click elsewhere keeps it. A number
;;;                    has a thumbwheel at the field's end: the mouse wheel,
;;;                    a drag on the thumbwheel, or up/down step it, and each
;;;                    step is set at once.
;;;
;;; The KIND is the value's and not the text's: an integer steps by whole
;;; numbers and refuses 1.5, and a float typed as 2 is still a float.
;;; `default` typed into a field unsets a value that can be unset. Anything
;;; that draws a value can hand it to the gadget — a page, a strip of chips.
;;;
;;; THE SETTINGS — (define-setting NAME …) keeps a SPEC under a name, and
;;; (set-setting NAME VALUE) changes one by verb with the same checks.
;;;
;;; THE PAGES — a markdown page whose values are links, [64](setting:samples).
;;; The reading view says which link a click fell on and where its text is
;;; (%editor-markdown-link); the link's name is a setting's, and the gadget
;;; opens over it. (show-settings-page) opens such a page and writes it again
;;; after each change. (view-editor-settings) is the editor's own.

;; ── a value's description ─────────────────────────────────────────────────

(define (%spec-opt plist key (default #f))
  (let ((hit (memq key plist)))
    (if (and hit (pair? (cdr hit))) (cadr hit) default)))

(define (make-value-spec . opts)
  "(make-value-spec :kind K :get THUNK :set PROC …)  ->  a spec

What a value is, for the gadget that changes one in place (edit-value-at).

  :kind     :integer, :float, :toggle, :choice, :vector or :text
  :get      a thunk → the value in force
  :set      a procedure of the new value
  :reset    a thunk that makes it unset again, when it can be — what typing
            `default` runs
  :unset?   a thunk → #t while the value is not the user's own (so Escape
            after a wheel step can hand it back rather than set it)
  :min :max limits a typed number is refused beyond, and a step stops at
  :step     what one notch of the wheel adds (1; an integer's is whole)
  :choices  a :choice's keywords in menu order, or a thunk → them
  :size     how many numbers a :vector has (3)
  :label    what the echo line calls it
  :parse    a procedure (text) → value, in place of the kind's own reading
            — it raises to refuse
  :format   a procedure (value) → text, in place of the kind's own
  :done     a thunk run when the gadget has finished with the value, kept
            or not
  :stepper  a procedure (notches fine?) that steps the value its own way —
            a ring that cycles, a step that scales with the value — in
            place of the kind's arithmetic. The field has the thumbwheel
            whatever the kind, and shows the value again after each step
  :save     a thunk → a thunk that puts the value back exactly as it is
            now, for Escape after a step, where setting the shown text
            again would lose what the text rounds away
  :note     words added to what the echo line says of a change — where the
            change now is, what writes it down

Example: (make-value-spec :kind :integer :min 1 :label \"columns\"
           :get (lambda () *columns*) :set (lambda (n) (set! *columns* n)))"
  (%make-state :name (%spec-opt opts :name)
               :kind (%spec-opt opts :kind :float)
               :get (%spec-opt opts :get)
               :set (%spec-opt opts :set)
               :reset (%spec-opt opts :reset)
               :unset? (%spec-opt opts :unset?)
               :min (%spec-opt opts :min)
               :max (%spec-opt opts :max)
               :step (%spec-opt opts :step 1)
               :choices (%spec-opt opts :choices '())
               :size (%spec-opt opts :size 3)
               :label (%spec-opt opts :label (or (%spec-opt opts :name) "value"))
               :parse (%spec-opt opts :parse)
               :format (%spec-opt opts :format)
               :done (%spec-opt opts :done)
               :stepper (%spec-opt opts :stepper)
               :save (%spec-opt opts :save)
               :note (%spec-opt opts :note)))

(define (%spec-value s) ((%state-ref s :get)))

(define (%spec-choices s)
  (let ((c (%state-ref s :choices))) (if (procedure? c) (c) c)))

;; ── a value as text, and text as a value ──────────────────────────────────

(define (%value-num x)
  "A number as a field shows it: a whole one without a point, any other to
six places — an f32's 1.4 reads back as 1.399999976, which nobody typed."
  (cond ((not (number? x)) (*show-value* x))
        ((= x (round x)) (number->string (exact (round x))))
        (else (number->string (/ (round (* x 1e6)) 1e6)))))

(define (%spec-number-text kind v)
  (if (eq? kind :integer)
      (number->string (exact (round v)))
      (%value-num v)))

(define (%spec-text s v)
  "The value V of spec S as the field shows it."
  (if-let ((format (%state-ref s :format)))
    (format v)
    (case (%state-ref s :kind)
      ((:integer :float) (%spec-number-text (%state-ref s :kind) v))
      ((:vector) (let loop ((xs (%as-list v)) (out ""))
                   (if (null? xs)
                       out
                       (loop (cdr xs) (string-append out (if (string=? out "") "" " ") (%value-num (car xs)))))))
      ((:toggle) (if v "on" "off"))
      ((:choice) (if (keyword? v) (keyword->string v) (*show-value* v)))
      (else (if (string? v) v (if v (*show-value* v) ""))))))

(define (%value-words text)
  "TEXT cut into words at spaces, commas, brackets and a multiplication
sign — so `[1 2 3]`, `1, 2, 3` and `640 × 480` all read as their numbers."
  (let loop ((cs (string->list text)) (cur '()) (out '()))
    (let ((flush (lambda () (if (null? cur) out (cons (list->string (reverse cur)) out)))))
      (cond ((null? cs) (reverse (flush)))
            ((memv (car cs) '(#\space #\tab #\, #\[ #\] #\( #\) #\# #\xd7))
             (loop (cdr cs) '() (flush)))
            (else (loop (cdr cs) (cons (car cs) cur) out))))))

(define (%spec-check-range s x)
  (let ((lo (%state-ref s :min)) (hi (%state-ref s :max)) (label (%state-ref s :label)))
    (cond ((and lo (< x lo))
           (error (string-append label ": " (%value-num x) " is below its least, " (%value-num lo))))
          ((and hi (> x hi))
           (error (string-append label ": " (%value-num x) " is above its most, " (%value-num hi))))
          (else x))))

(define (%spec-parse s text)
  "TEXT as a value of spec S's kind, or an error that says what is wrong
with it. An integer stays one: 1.5 is refused, not rounded."
  (let* ((kind (%state-ref s :kind))
         (label (%state-ref s :label))
         (text (string-trim-both text))
         (number (lambda (word)
                   (let ((x (string->number word)))
                     (if (and x (real? x))
                         x
                         (error (string-append label ": " (*show-value* word) " is not a number")))))))
    (if-let ((parse (%state-ref s :parse)))
      (parse text)
      (case kind
        ((:integer)
         (let ((x (number text)))
           (if (= x (round x))
               (%spec-check-range s (exact (round x)))
               (error (string-append label " is a whole number; " text " is not")))))
        ((:float) (%spec-check-range s (inexact (number text))))
        ((:vector)
         (let ((xs (map number (%value-words text))) (n (%state-ref s :size)))
           (if (= (length xs) n)
               (list->vector (map (lambda (x) (%spec-check-range s x)) xs))
               (error (string-append label " is " (number->string n) " numbers; "
                                     (number->string (length xs)) " given")))))
        ((:toggle)
         (cond ((member text '("on" "yes" "true" "#t" "1")) #t)
               ((member text '("off" "no" "false" "#f" "0")) #f)
               (else (error (string-append label " is on or off")))))
        ((:choice)
         (let ((k (string->keyword (if (string-prefix? ":" text) (substring text 1 (string-length text)) text))))
           (if (memq k (%spec-choices s))
               k
               (error (string-append label " is one of"
                                     (apply string-append
                                            (map (lambda (c) (string-append " " (keyword->string c)))
                                                 (%spec-choices s))))))))
        (else
         ; text: quotes round it are the page's, not the value's
         (let ((n (string-length text)))
           (if (and (>= n 2) (char=? (string-ref text 0) #\") (char=? (string-ref text (- n 1)) #\"))
               (substring text 1 (- n 1))
               text)))))))

;; ── changing one ──────────────────────────────────────────────────────────

;; Run after any value is changed through a spec: the pages that show
;; values are written again, and a host adds what it owes (the modeler: a
;; live render traces again).
(define *value-changed-hooks* '())

(define (add-value-changed-hook name thunk)
  "(add-value-changed-hook NAME THUNK)  ->  NAME

Run THUNK after every value changed through the gadget or (set-setting).
Adding NAME again replaces it."
  (set! *value-changed-hooks*
    (append (filter (lambda (r) (not (equal? (car r) name))) *value-changed-hooks*)
            (list (cons name thunk))))
  name)

(define (value-spec-set! s value)
  "(value-spec-set! SPEC VALUE)  ->  the value in force afterwards

Set the value SPEC describes, as the gadget does: VALUE is checked against
the kind and limits (a string is read as typed text), then set through the
spec's own :set. 'default — or the text \"default\" — unsets it where it
can be."
  (if (or (eq? value 'default) (equal? value "default"))
      (if-let ((reset (%state-ref s :reset)))
        (reset)
        (error (string-append (%state-ref s :label) " has no default to go back to")))
      ((%state-ref s :set) (%spec-parse s (if (string? value) value (%spec-text s value)))))
  (for-each (lambda (h) ((cdr h))) *value-changed-hooks*)
  (%spec-value s))

(define (%spec-said s before)
  (let ((label (%state-ref s :label)) (after (%spec-text s (%spec-value s))))
    (echo (if (equal? before after)
              (string-append label " " after " — unchanged")
              (string-append label " " before " → " after
                             (if-let ((note (%state-ref s :note))) (string-append " — " note) ""))))))

(define (%spec-done s)
  (when-let ((done (%state-ref s :done))) (done)))

;; ── the field ─────────────────────────────────────────────────────────────

;; #f, or the edit in hand: :s the spec, :text and :caret what is typed,
;; :selected (the next key replaces the lot), :rect the value's rectangle,
;; :field the field's as drawn, :before the text the value had when the
;; field opened, :unset? whether it was not the user's own then (so Escape
;; can hand it back), :stepped? whether the wheel has changed it.
(define *value-edit* #f)

(define (value-editing?)
  "(value-editing?)  ->  #t while a value's field is open"
  (if *value-edit* #t #f))

(define (%value-numeric? s)
  "Does the field step — a number, or a value with a stepper of its own?"
  (or (%state-ref s :stepper) (memq (%state-ref s :kind) '(:integer :float))))

(define (%value-edit-draw)
  (let* ((e *value-edit*)
         (r (%state-ref e :rect))
         (drawn (%set-value-field (%state-ref e :text)
                                  (list-ref r 0) (list-ref r 1) (list-ref r 2) (list-ref r 3)
                                  (%state-ref e :caret)
                                  (+ (if (%state-ref e :selected) 1 0)
                                     (if (%value-numeric? (%state-ref e :s)) 2 0)))))
    (hash-table-set! e :field (%as-list drawn))))

(define (%value-edit-open s rect (typed #f))
  "Open the field for spec S over RECT. TYPED, a string, starts it with
that already typed in place of the value — a digit that opened it."
  (let* ((before (%spec-text s (%spec-value s)))
         (text (or typed before)))
    (set! *value-edit*
      (%make-state :s s :text text :caret (string-length text) :selected (not typed) :rect rect :field rect
                   :before before
                   :unset? (if-let ((u (%state-ref s :unset?))) (u) #f)
                   :restore (if-let ((save (%state-ref s :save))) (save) #f)
                   :stepped? #f :wheel-drag #f))
    (%value-edit-draw)
    (echo (string-append (%state-ref s :label) ": type a value, Return keeps it, Escape puts "
                         before " back"
                         (if (%value-numeric? s) " · the wheel steps it" "")
                         (if (%state-ref s :reset) " · `default` unsets it" "")))))

(define (%value-edit-close)
  (let ((s (and *value-edit* (%state-ref *value-edit* :s))))
    (set! *value-edit* #f)
    (%clear-value-field)
    (when s (%spec-done s))))

(define (%value-edit-commit)
  "Keep what the field holds. #t when the field has gone; #f when the text
was refused and the field stays for another go."
  (let* ((e *value-edit*) (s (%state-ref e :s)) (text (string-trim-both (%state-ref e :text))))
    (guard (err (#t (echo (if (error-object? err) (error-object-message err) (*show-value* err))) #f))
      (cond
        ((and (equal? text (%state-ref e :before)) (not (%state-ref e :stepped?)))
         (%value-edit-close)
         (echo (string-append (%state-ref s :label) " " text " — unchanged"))
         #t)
        ; A STEP IS ALREADY SET, and exactly: the text is what the field
        ; shows of it. Setting the text again would round a value stepped to
        ; 0.6743 down to the 0.674 on show.
        ((and (%state-ref e :stepped?) (equal? text (%state-ref e :step-text)))
         (%value-edit-close)
         (%spec-said s (%state-ref e :before))
         #t)
        (else
          (begin
            ; the field's own text is what is kept — a step already set is
            ; that same text, so this is a no-op for it
            (value-spec-set! s text)
            (%value-edit-close)
            (%spec-said s (%state-ref e :before))
            #t))))))

(define (%value-edit-cancel)
  (when *value-edit*
    (let* ((e *value-edit*) (s (%state-ref e :s)))
      (when (%state-ref e :stepped?)
        (cond ((%state-ref e :restore)
               ((%state-ref e :restore))
               (for-each (lambda (h) ((cdr h))) *value-changed-hooks*))
              ((and (%state-ref e :unset?) (%state-ref s :reset)) (value-spec-set! s 'default))
              (else (value-spec-set! s (%state-ref e :before)))))
      (%value-edit-close)
      (echo (string-append (%state-ref s :label) " " (%state-ref e :before) " — left as it was")))))

(define (%value-edit-insert str)
  (let* ((e *value-edit*)
         (text (if (%state-ref e :selected) "" (%state-ref e :text)))
         (caret (if (%state-ref e :selected) 0 (%state-ref e :caret))))
    (hash-table-set! e :text (string-append (substring text 0 caret) str
                                            (substring text caret (string-length text))))
    (hash-table-set! e :caret (+ caret (string-length str)))
    (hash-table-set! e :selected #f)
    (%value-edit-draw)))

(define (%value-edit-step notches fine?)
  "Step the number in the field by NOTCHES of the spec's step — a tenth of
it with FINE? for a float, ten of it for an integer — and set it at once. A
step that would pass a limit stops at the limit."
  (let* ((e *value-edit*) (s (%state-ref e :s)) (stepper (%state-ref s :stepper)))
    (when stepper
      ; the value's own step: taken, then read back
      (guard (err (#t (echo (if (error-object? err) (error-object-message err) (*show-value* err)))))
        (stepper notches fine?)
        (for-each (lambda (h) ((cdr h))) *value-changed-hooks*)
        (let ((text (%spec-text s (%spec-value s))))
          (hash-table-set! e :text text)
          (hash-table-set! e :caret (string-length text))
          (hash-table-set! e :selected #t)
          (hash-table-set! e :stepped? #t)
          (hash-table-set! e :step-text text)
          (%value-edit-draw))))
    (when (and (not stepper) (%value-numeric? s))
      (let* ((kind (%state-ref s :kind))
             (typed (string->number (string-trim-both (%state-ref e :text))))
             (from (if (and typed (real? typed)) typed (%spec-value s)))
             (step (* (%state-ref s :step) (cond ((not fine?) 1) ((eq? kind :integer) 10) (else 0.1))))
             (raw (+ from (* notches step)))
             (lo (%state-ref s :min)) (hi (%state-ref s :max))
             (held (let* ((x (if (and lo (< raw lo)) lo raw)) (x (if (and hi (> x hi)) hi x))) x))
             (next (if (eq? kind :integer)
                       (exact (round held))
                       ; a float stepped by tenths gathers binary dust: 0.1 + 0.2
                       (/ (round (* held 1e6)) 1e6)))
             (text (%spec-number-text kind next)))
        (guard (err (#t (echo (if (error-object? err) (error-object-message err) (*show-value* err)))))
          (value-spec-set! s text)
          (hash-table-set! e :text text)
          (hash-table-set! e :caret (string-length text))
          (hash-table-set! e :selected #t)
          (hash-table-set! e :stepped? #t)
          (hash-table-set! e :step-text text)
          (%value-edit-draw))))))

(define (%in-field? r x y)
  (and r (>= x (- (list-ref r 0) 6)) (< x (+ (list-ref r 0) (list-ref r 2)))
       (>= y (- (list-ref r 1) 3)) (< y (+ (list-ref r 1) (list-ref r 3) 3))))

(define (%on-wheel-knob? e x)
  "Is X over the thumbwheel at the field's end?"
  (let ((f (%state-ref e :field)))
    (and (%value-numeric? (%state-ref e :s))
         (>= x (- (+ (list-ref f 0) (list-ref f 2)) (list-ref f 3) 10)))))

;; ── the gadget ────────────────────────────────────────────────────────────

(define (edit-value-at rect spec (typed #f))
  "(edit-value-at RECT SPEC [TYPED])  ->  #t

Open the gadget for the value SPEC describes (make-value-spec) over RECT,
the (x y w h) of where the value is drawn, in window pixels. An on/off
flips; one of a list gets a menu under RECT; anything else gets the field —
with TYPED, a string, already typed in place of the value. A field already
open is kept first."
  (when *value-edit* (%value-edit-commit))
  (unless *value-edit*
    (let ((before (%spec-text spec (%spec-value spec))))
      (case (%state-ref spec :kind)
        ((:toggle)
         (value-spec-set! spec (if (%spec-value spec) "off" "on"))
         (%spec-said spec before)
         (%spec-done spec))
        ((:choice)
         (let ((cur (%spec-value spec))
               (pick (lambda (v) (lambda () (value-spec-set! spec v) (%spec-said spec before) (%spec-done spec)))))
           (show-menu-items
             (append
               (map (lambda (c) (list (string-append (if (eq? c cur) "• " "  ") (keyword->string c)) (pick c)))
                    (%spec-choices spec))
               (if (%state-ref spec :reset) (list (list "  default" (pick 'default))) '()))
             ; opaque: it opens over text, or over a strip of other values.
             ; THE HIGHLIGHT STARTS ON THE VALUE THERE IS, where the bullet
             ; is: it started on the first row, so Down and Return from the
             ; second of three chose the second again
             (list-ref rect 0) (+ (list-ref rect 1) (list-ref rect 3))
             (or (list-index (lambda (c) (eq? c cur)) (%spec-choices spec)) 0)
             #t #f)))
        (else (%value-edit-open spec rect typed)))))
  #t)

;; A click with a field open: in the field it is the field's; anywhere else
;; it keeps the value and then goes on as a click (a refused value holds the
;; click too, so the field is not lost with its text in it). Above every
;; other click handler, pages' and panes' alike.
(add-handler
  *click-handlers*
  90
  :value-field
  (lambda (x y shift)
    (and *value-edit*
         (if (%in-field? (%state-ref *value-edit* :field) x y)
             (begin
               (if (%on-wheel-knob? *value-edit* x)
                   (hash-table-set! *value-edit* :wheel-drag 0)
                   (begin
                     ; a click in the text: the caret goes to its end and
                     ; the selection lets go, so the next key adds
                     (hash-table-set! *value-edit* :selected #f)
                     (hash-table-set! *value-edit* :caret (string-length (%state-ref *value-edit* :text)))
                     (%value-edit-draw)))
               #t)
             (not (%value-edit-commit))))))

;; … and after every click, whoever claimed it: a click a tool took never
;; reached the handler above, and the field must not stay up over it.
(add-handler
  *click-handlers*
  0
  :value-field-sweep
  (lambda (x y shift)
    (when (and *value-edit* (not (%in-field? (%state-ref *value-edit* :field) x y)))
      (%value-edit-commit))
    #f))

(add-handler
  *text-handlers*
  40
  :value-field
  (lambda (str) (and *value-edit* (begin (%value-edit-insert str) #t))))

;; Above an open menu's (80) and any host tool's: the field is in front.
(add-handler
  *key-handlers*
  85
  :value-field
  (lambda (key)
    (and *value-edit*
         (let* ((e *value-edit*) (text (%state-ref e :text)) (n (string-length text))
                (caret (%state-ref e :caret)) (sel (%state-ref e :selected)))
           (cond
             ((equal? key "return") (%value-edit-commit))
             ((equal? key "escape") (%value-edit-cancel))
             ((equal? key "backspace")
              (cond (sel (hash-table-set! e :text "") (hash-table-set! e :caret 0))
                    ((> caret 0)
                     (hash-table-set! e :text (string-append (substring text 0 (- caret 1)) (substring text caret n)))
                     (hash-table-set! e :caret (- caret 1))))
              (hash-table-set! e :selected #f)
              (%value-edit-draw))
             ((equal? key "delete")
              (cond (sel (hash-table-set! e :text "") (hash-table-set! e :caret 0))
                    ((< caret n)
                     (hash-table-set! e :text (string-append (substring text 0 caret) (substring text (+ caret 1) n)))))
              (hash-table-set! e :selected #f)
              (%value-edit-draw))
             ((member key '("left" "home"))
              (hash-table-set! e :caret (if (or sel (equal? key "home")) 0 (max 0 (- caret 1))))
              (hash-table-set! e :selected #f)
              (%value-edit-draw))
             ((member key '("right" "end"))
              (hash-table-set! e :caret (if (or sel (equal? key "end")) n (min n (+ caret 1))))
              (hash-table-set! e :selected #f)
              (%value-edit-draw))
             ((equal? key "up") (%value-edit-step 1 #f))
             ((equal? key "down") (%value-edit-step -1 #f))
             ((equal? key "S-up") (%value-edit-step 1 #t))
             ((equal? key "S-down") (%value-edit-step -1 #t))
             ; a chord is a command: the value is kept and the chord goes on
             ((chorded? key) (%value-edit-commit))
             ; with no typing surface under the field (a chip on a strip)
             ; a printable key arrives as a key, not as text
             ((equal? key "space") (%value-edit-insert " "))
             ((= 1 (string-length key)) (%value-edit-insert key)))
           ; every key but a chord is the field's
           (not (chorded? key))))))

(add-handler
  *escape-handlers*
  40
  :value-field
  (lambda () (and *value-edit* (begin (%value-edit-cancel) #t))))

;; The wheel, anywhere, while a field is open: a number is stepped, and any
;; other field keeps what is under it from scrolling away. NOT WITH OPTION:
;; that is the camera's chord in a host with one (ray's modeler, where
;; Option and two fingers on a trackpad is the dolly), and the camera wins —
;; it stepped the field instead (Kevin, 2026-12-07: "when focus is in chip,
;; I can't use option-drag to move camera. camera should override").
(add-handler
  *wheel-handlers*
  40
  :value-field
  (lambda (d x y alt shift)
    (and *value-edit*
         (not alt)
         (begin
           (%value-edit-step (if (> d 0) 1 -1) shift)
           #t))))

;; A drag that began on the thumbwheel: every 8 px across is a notch.
(add-handler
  *drag-handlers*
  40
  :value-field
  (lambda (button dx dy alt shift)
    (and *value-edit* (%state-ref *value-edit* :wheel-drag)
         (let* ((e *value-edit*) (acc (+ (%state-ref e :wheel-drag) dx (- dy)))
                (notches (truncate (/ acc 8))))
           (hash-table-set! e :wheel-drag (- acc (* notches 8)))
           (unless (= notches 0) (%value-edit-step (exact notches) shift))
           #t))))

(add-handler
  *release-handlers*
  40
  :value-field
  (lambda (x y)
    (when (and *value-edit* (%state-ref *value-edit* :wheel-drag))
      (hash-table-set! *value-edit* :wheel-drag #f))
    #f))

;; ── the settings ──────────────────────────────────────────────────────────

(define *settings* '())          ; ((name . spec) …), name a string

(define (define-setting name . opts)
  "(define-setting NAME :kind K :get THUNK :set PROC …)  ->  NAME

A value a page can change in place, kept under NAME — the string after
`setting:` in the page's link. The rest is (make-value-spec)'s; defining a
name again replaces it.

Example: (define-setting \"columns\" :kind :integer :min 20 :max 200
           :get (lambda () *columns*) :set (lambda (n) (set! *columns* n)))"
  (let ((spec (apply make-value-spec :name name
                     (if (memq :label opts) opts (append (list :label name) opts)))))
    (set! *settings* (cons (cons name spec)
                           (filter (lambda (r) (not (equal? (car r) name))) *settings*)))
    name))

(define (setting name)
  "(setting NAME)  ->  the spec (define-setting) keeps under NAME, or #f"
  (if-let ((hit (assoc name *settings*))) (cdr hit) #f))

(define (settings)
  "(settings)  ->  the names of every setting a page can change, sorted"
  (list-sort string<? (map car *settings*)))

(define (set-setting name value)
  "(set-setting NAME VALUE)  ->  the value in force afterwards

Change the setting NAME as a click on its page does: VALUE is checked
against the setting's kind and limits (a string is read as typed text, so
\"1.5\" for an integer is refused), set through the setting's own verb, and
the page showing it is written again. VALUE 'default makes it unset where
it can be.

Example: (set-setting \"line-numbers\" :relative)
         (set-setting \"vi-keys\" \"off\")"
  (value-spec-set!
    (or (setting name)
        (error (string-append "set-setting: no setting " (*show-value* name) " — (settings) lists them")))
    value))

(define (edit-setting-at name rect)
  "(edit-setting-at NAME RECT)  ->  #t

Open the gadget for the setting NAME over RECT, the (x y w h) of its value
in window pixels — what a click on the value on its page does."
  (edit-value-at rect (or (setting name) (error (string-append "no setting " (*show-value* name))))))

;; ── the pages ─────────────────────────────────────────────────────────────

;; The pages whose values are links: buffer name → the thunk that writes the
;; page again. After a value changes, the page showing it is written again
;; in place — its view, cursor and scroll kept (%editor-markdown-refresh).
(define *setting-pages* '())

(define (setting-link name text)
  "(setting-link NAME TEXT)  ->  the markdown link [TEXT](setting:NAME)

What a page writes a changeable value as. NAME is a setting's, a string or
a keyword."
  (string-append "[" text "](setting:" (if (keyword? name) (keyword->string name) name) ")"))

(define (show-settings-page name thunk)
  "(show-settings-page NAME THUNK)  ->  the editor pane's id

Open the markdown THUNK writes as the page NAME in the editor's reading
view, and remember THUNK: the page is written again whenever a value is
changed in place. Its links of the form [text](setting:NAME) are the values
a click changes."
  (set! *setting-pages* (cons (cons name thunk)
                              (filter (lambda (r) (not (equal? (car r) name))) *setting-pages*)))
  (show-markdown-doc name (thunk)))

(define (%refresh-setting-pages)
  "Write again the settings page the editor is showing, if it is showing one."
  (let ((eid (editor-pane-id)))
    (for-each
      (lambda (page)
        (let ((buf (buffer-for-path (car page))))
          (when (and buf (equal? buf (%editor-active-buffer eid)))
            (%editor-markdown-refresh eid ((cdr page))))))
      *setting-pages*)))

(add-value-changed-hook :setting-pages %refresh-setting-pages)

(define (%setting-link-name href)
  (and (string? href) (string-prefix? "setting:" href)
       (substring href 8 (string-length href))))

(define (%in-link-rect? x y r)
  "Is window point X, Y inside R, a link's (x y w h)?"
  (match r
    ((rx ry rw rh) (and (<= rx x (+ rx rw)) (<= ry y (+ ry rh))))
    (_ #f)))

;; A click on a page's value. Above the editor's own handler (60), under the
;; open field's (90).
(add-handler
  *click-handlers*
  70
  :setting-click
  (lambda (x y shift)
    (let ((hit (%pane-at x y)))
      (and (not (menu-open?)) hit (equal? (cadr hit) "editor")
           (= 1 (%editor-markdown? (editor-pane-id)))
           (begin
             ; the cursor goes where the click is, as the editor's own
             ; handler would put it; the link is read from there
             (%editor-act (editor-pane-id) "click" #f x y)
             (let* ((link (%editor-markdown-link (editor-pane-id)))
                    (name (and link (%setting-link-name (car link)))))
               ; ON the value's own text: a click below the page's last line
               ; puts the cursor on that line, which was a link (vi keys), and
               ; flipped it — a click to focus the page turned vi off
               (and name (setting name) (%in-link-rect? x y (cddr link))
                    (begin
                      ; the field's typing comes through the editor's focus
                      (focus-scene-editor)
                      (edit-setting-at name (cddr link))
                      #t))))))))

;; ── the editor's own settings ─────────────────────────────────────────────

(define-setting "line-numbers" :kind :choice :choices '(:absolute :relative :off) :label "line numbers"
  :get (lambda () (or *line-numbers* :off))
  :set (lambda (k) (set-line-numbers (if (eq? k :off) #f k))))

(define-setting "vi-keys" :kind :toggle :label "vi keys"
  :get (lambda () (= 1 (%editor-vi?)))
  :set (lambda (on) (set-editor-vi on)))

(define (editor-settings-markdown)
  "The editor's settings as a markdown page, each value a link
(view-editor-settings) lets a click change."
  (let* ((row (lambda (label name)
                (if-let ((s (setting name)))
                  (string-append "- **" label ":** " (setting-link name (%spec-text s (%spec-value s))) "\n")
                  ""))))
    (string-append
      "# Editor settings\n\n"
      "Click a value to change it. Your init file can set the same things, and runs at each start.\n\n"
      (row "Theme" "theme")
      (row "Line numbers" "line-numbers")
      (row "Vi keys" "vi-keys")
      (row "Tab bar" "tab-bar"))))

(define (view-editor-settings)
  "Show the editor's settings — the theme, the line numbers, vi keys — as a
page in the editor, each value a link: click one to change it. A list opens
a menu and an on/off flips."
  (show-settings-page "*editor-settings*" editor-settings-markdown)
  (echo "editor settings — click a value to change it"))
