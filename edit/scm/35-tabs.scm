; ── Tabs across the top of the editor pane (2026-12-15) ────────────────────
; One tab per open buffer, in the order they were opened (Kevin: "small
; tabs at top of buffer that allow you to select a buffer"). The widget
; draws them and says what is under a point (%editor-tab-at); what a press
; means is here:
;
;   a press on a tab        shows its buffer
;   a press on its x        closes it (confirming when it has unsaved edits)
;   the dot before a name   the buffer has edits not yet saved
;   the chevron at the right, when the tabs do not all fit: a menu of every
;                           buffer, the hidden ones too; its number is how
;                           many are hidden
;   a right-press on a tab  Close, Close others, Close to the left, Close to
;                           the right
;
; (set-tab-bar #f) in your init.scm hides the bar; the settings page has it.

(define *tab-bar* #t)

(define (set-tab-bar (on #t))
  "(set-tab-bar [ON])  ->  ON

Show the tab bar across the top of the editor pane — one tab per open
buffer, a press on one shows it, its x closes it — or, with #f, hide it. On
by default; put (set-tab-bar #f) in your init.scm to start without it."
  (set! *tab-bar* (if on #t #f))
  (%editor-set-tab-bar (if on 1 0))
  (echo "tab bar " (if on "on" "off"))
  *tab-bar*)

(define (tab-buffers)
  "The open buffers in tab order: the order they were opened."
  (map car (%editor-buffer-list (editor-pane-id))))

(define (show-tab-buffer buf)
  "Show BUF and give the editor typing focus — a press on its tab."
  (focus-scene-editor)
  (unless (equal? buf (%editor-active-buffer (editor-pane-id)))
    (visit-buffer buf)))

(define (tabs-menu x y)
  "The menu of every open buffer in tab order, at (X, Y): the active one in
[brackets], unsaved ones starred — the chevron's, when the tabs do not all
fit."
  (define active (%editor-active-buffer (editor-pane-id)))
  (define bufs (tab-buffers))
  (define items
    (map
      (lambda (b)
        (let ((nm (%text (buffer-name b)))
              (star (if (buffer-dirty? b) "*" "")))
          (list (if (equal? b active) (string-append "[" nm star "]") (string-append " " nm star " "))
                (lambda () (show-tab-buffer b)))))
      bufs))
  (show-menu-items items x y (or (list-index (lambda (b) (equal? b active)) bufs) 0) #t))

; A left press on the bar. Above the editor's own press handler (60), which
; would put the cursor where the press was; an open popup menu wins, as it
; does there.
(add-handler
  *click-handlers*
  65
  :editor-tabs
  (lambda (x y shift)
    (let ((hit (%pane-at x y)))
      (and (not (menu-open?))
           hit
           (equal? (cadr hit) "editor")
           (let ((part (%editor-tab-at (car hit) x y)))
             (and part
                  (begin
                    (cond ((equal? (car part) "tab") (show-tab-buffer (cadr part)))
                          ((equal? (car part) "close") (close-buffers (list (cadr part))))
                          ((equal? (car part) "more") (tabs-menu (cadr part) (caddr part)))
                          (else #f))
                    #t)))))))

; ── A tab's own menu ───────────────────────────────────────────────────────

(define *tab-menu-buffer* #f)   ; the tab a right-press was on

(define (tab-menu-close what)
  ; Close, relative to the tab the menu was opened on: :this, :others,
  ; :left or :right of it.
  (let* ((buf *tab-menu-buffer*)
         (bufs (tab-buffers))
         (at (list-index (lambda (b) (equal? b buf)) bufs)))
    (if (not at)
      (echo "that tab is gone")
      (let ((these (case what
                     ((:this) (list buf))
                     ((:others) (filter (lambda (b) (not (equal? b buf))) bufs))
                     ((:left) (take bufs at))
                     ((:right) (drop bufs (+ at 1)))
                     (else '()))))
        (if (null? these)
          (echo (case what
                  ((:left) "no tabs to the left")
                  ((:right) "no tabs to the right")
                  (else "no other tabs")))
          (close-buffers these))))))

(define (close-tab) "Close the tab the menu was opened on." (tab-menu-close :this))
(define (close-other-tabs) "Close every tab but the one the menu was opened on." (tab-menu-close :others))
(define (close-tabs-to-the-left) "Close the tabs left of the one the menu was opened on." (tab-menu-close :left))
(define (close-tabs-to-the-right) "Close the tabs right of the one the menu was opened on." (tab-menu-close :right))

(define-menu
  :tab
  (list (list "Close" close-tab)
        (list "Close others" close-other-tabs)
        (list "Close to the left" close-tabs-to-the-left)
        (list "Close to the right" close-tabs-to-the-right)))

; A right-press on a tab opens :tab, whatever the host's menu for the
; editor pane is; anywhere else on the pane, the host's.
(set! *press-menus*
  (cons (lambda (x y id kind)
          (and (equal? kind "editor")
               (let ((part (%editor-tab-at id x y)))
                 (and part
                      (member (car part) '("tab" "close"))
                      (begin (set! *tab-menu-buffer* (cadr part)) :tab)))))
        *press-menus*))

(define-setting "tab-bar" :kind :toggle :label "tab bar"
  :get (lambda () *tab-bar*)
  :set (lambda (on) (set-tab-bar on)))
