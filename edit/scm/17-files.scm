;## 17-files.scm — the file tree: a column of the files under the git
;## checkout the editor is working in (Kevin, 2026-11-13). Folders expand and
;## collapse; RET or a click opens a file as C-x C-f does (open-path); what
;## git ignores is hidden unless asked for; the tree follows the buffer on
;## screen. The pane is a text pane in list layout; each row carries two
;## mark cells the host paints its icon over — a folder, braces for source,
;## a picture, a page — which the text pane draws, with the indent guides,
;## in any host (edit's textpane.rs, for a proportional list pane).
;## A file that changes on disk is drawn in the theme's warning ink until it
;## is loaded into the editor (Kevin, 2026-12-10).
;## The tree follows the disk (Kevin, 2026-12-12): a file or folder made or
;## removed in an open folder shows within the second, with no refresh; one
;## made since the tree began is drawn NEW (the theme's green) until it is
;## opened; a closed folder with something changed under it is drawn in the
;## warning ink until it is opened. What git ignores shows, dimmed, unless
;## i hides it.

; What the HOST supplies, as FORWARD HOOKS:
;   *files-pane*    the pane the tree shows in, or #f (the standalone's left
;                   column; in the modeler, a column of the left dock beside
;                   the editor)
;   *files-shown*   show or hide that pane (#t / #f)
;   *files-shown?*  whether it shows
(define *files-pane* (lambda () (*pane-id* :files)))
(define *files-shown* (lambda (on) #f))
(define *files-shown?* (lambda () #f))
;   *files-root-changed*  told the new root whenever it moves (the
;                   standalone re-indexes M-. over it)
(define *files-root-changed* (lambda (root) #f))

(define (files-mark n) (string (integer->char n) (integer->char n)))
(define folder-mark (files-mark #xE000))

; Which icon a file shows, by its extension: source as braces, images as a
; picture, the rest as a page (Kevin, 2026-11-14, after Zed's panel).
(define *files-code-extensions*
  '("scm" "ss" "sld" "guile" "janet" "lisp" "el" "rs" "py" "js" "ts" "c" "h"
    "cpp" "nix" "toml" "json" "sh" "glsl" "wgsl" "lua" "go"))
(define *files-image-extensions*
  '("png" "jpg" "jpeg" "gif" "webp" "svg" "exr" "hdr" "tif" "tiff" "bmp"
    "mp4" "mov" "m4v" "webm" "mkv" "avi"))

(define (files-extension p)
  (let ((b (files-base p)))
    (let loop ((k (- (string-length b) 1)))
      (cond ((<= k 0) "")
            ((char=? (string-ref b k) #\.) (string-downcase (substring b (+ k 1) (string-length b))))
            (else (loop (- k 1)))))))

(define (files-file-mark p)
  (let ((ext (files-extension p)))
    (files-mark (cond ((member ext *files-code-extensions*) #xE001)
                      ((member ext *files-image-extensions*) #xE002)
                      (else #xE003)))))

(define *files-root* #f)                          ; the directory at the top
(define *files-open* (make-hash-table equal?))    ; expanded folder → #t
(define *files-ignored* (make-hash-table equal?)) ; ignored path → #t
(define *files-show-ignored* #t)                  ; i hides it
(define *files-rows* '#())                        ; per row: (path dir? depth)
(define *files-sel* 0)

(define (files-path dir name)
  (if (string-suffix? "/" dir) (string-append dir name) (string-append dir "/" name)))

(define (files-dir? p) (eq? :directory (%alist-ref (or (%os-stat p) '()) :mode #f)))

(define (files-load-ignored!)
  ; What git ignores under the root, as absolute paths (a directory once).
  (set! *files-ignored* (make-hash-table equal?))
  (for-each (lambda (rel)
              (hash-table-set! *files-ignored*
                               (files-path *files-root* (if (string-suffix? "/" rel)
                                                          (substring rel 0 (- (string-length rel) 1))
                                                          rel))
                               #t))
            (%git-ignored *files-root*)))

(define (files-entries dir)
  "DIR's entries the tree shows: folders first, then files, each sorted;
  dotfiles and .git always hidden, what git ignores hidden unless shown."
  (let* ((names (or (%os-dir dir) '()))
         (shown (filter (lambda (n)
                          (and (not (string-prefix? "." n))
                               (or *files-show-ignored*
                                   (not (hash-table-ref/default *files-ignored* (files-path dir n) #f)))))
                        names))
         (paths (map (lambda (n) (files-path dir n)) shown))
         (dirs (list-sort string<? (filter files-dir? paths)))
         (files (list-sort string<? (filter (lambda (p) (not (files-dir? p))) paths))))
    (append (map (lambda (p) (list p #t)) dirs) (map (lambda (p) (list p #f)) files))))

(define (files-base p)
  (let ((i (let loop ((k (- (string-length p) 1)))
             (cond ((< k 0) #f) ((char=? (string-ref p k) #\/) k) (else (loop (- k 1)))))))
    (if i (substring p (+ i 1) (string-length p)) p)))

(define (files-row-text row)
  (match row
    ((path dir? depth)
      (string-append (make-string (* 2 depth) #\space)
                     (if dir? (if (hash-table-ref/default *files-open* path #f) "▾ " "▸ ") "  ")
                     (string-append (if dir? folder-mark (files-file-mark path)) " ")
                     (files-base path)))))

(define (files-collect)
  ; The rows: the root, then each shown entry, open folders' entries under
  ; them.
  (let walk ((dir *files-root*) (depth 1) (acc (list (list *files-root* #t 0))))
    (fold (lambda (e acc)
            (match e
              ((path dir?)
                (let ((acc (cons (list path dir? depth) acc)))
                  (if (and dir? (hash-table-ref/default *files-open* path #f))
                    (walk path (+ depth 1) acc)
                    acc)))))
          acc
          (files-entries dir))))

(define (files-render)
  "Lay the tree out in its pane, keeping the selection on the same path."
  (let* ((id (*files-pane*))
         (was (files-selected))
         ; Where the pane is scrolled to: clearing it goes back to the top,
         ; and revealing the selection from there puts the row just opened
         ; at the bottom of the column. Put back, a row in sight stays put.
         (top (and id (%pane-scroll id 0))))
    (when (and id *files-root*)
      (set! *files-rows* (list->vector (reverse (files-collect))))
      (set! *files-sel*
        (or (and was (let loop ((i 0))
                       (cond ((= i (vector-length *files-rows*)) #f)
                             ((equal? (car (vector-ref *files-rows* i)) was) i)
                             (else (loop (+ i 1))))))
            (min *files-sel* (max 0 (- (vector-length *files-rows*) 1)))))
      (files-watch-rows!)
      (%pane-clear id)
      (let loop ((i 0))
        (when (< i (vector-length *files-rows*))
          (%pane-append id (files-row-style i) (files-row-text (vector-ref *files-rows* i)))
          (loop (+ i 1))))
      (%pane-scroll id top)
      (%pane-reveal-row id *files-sel*))))

; ── Changed on disk ────────────────────────────────────────────────────────
; The tree hands the watch thread the files it lists (edit's watch.rs, the
; same second's poll that reloads an open buffer). One that moves from how
; the editor last had it is STALE until a buffer visits it, saves it or
; reloads it — the moment it is loaded. A buffer with unsaved edits is not
; reloaded, so its file stays marked until :e! takes it.

(define *files-stale* (make-hash-table equal?))   ; path → its mark: "new" or "warning"

(define (files-ignored? path)
  ; Does git ignore PATH, or a folder it is in (below the root)?
  (let loop ((p path))
    (cond ((hash-table-ref/default *files-ignored* p #f) #t)
          ((or (not *files-root*) (<= (string-length p) (string-length *files-root*))) #f)
          (else (let ((b (files-base p)))
                  (loop (substring p 0 (max 0 (- (string-length p) (string-length b) 1)))))))))

(define (files-row-style i)
  (let ((path (car (vector-ref *files-rows* i))))
    (cond ((= i *files-sel*) "accent")
          ((zero? i) "dim")
          ((hash-table-ref/default *files-stale* path #f) => (lambda (mark) mark))
          ((files-ignored? path) "dim")
          (else "normal"))))

(define (files-watch-rows!)
  ; The files the tree lists, and its folders open and closed — a closed
  ; one git ignores is not looked inside (a build's output churns).
  (let loop ((i (- (vector-length *files-rows*) 1)) (files '()) (open '()) (closed '()))
    (if (< i 0)
      (begin (%files-watch-dirs open closed) (%files-watch files))
      (match (vector-ref *files-rows* i)
        ((path #f depth) (loop (- i 1) (cons path files) open closed))
        ((path #t depth)
          (cond ((hash-table-ref/default *files-open* path #f) (loop (- i 1) files (cons path open) closed))
                ((files-ignored? path) (loop (- i 1) files open closed))
                (else (loop (- i 1) files open (cons path closed)))))
        (_ (loop (- i 1) files open closed)))))
  (files-take-stale!))

(define (files-take-stale!)
  ; The marks from the watch — new first, then changed (a file) or changed
  ; inside (a closed folder); the paths whose mark changed.
  (let ((now (make-hash-table equal?)) (moved '()))
    (for-each (lambda (p) (hash-table-set! now p "warning")) (%files-stale))
    (for-each (lambda (p) (hash-table-set! now p "warning")) (%files-inside))
    (for-each (lambda (p) (hash-table-set! now p "new")) (%files-new))
    (hash-table-walk now (lambda (p m) (unless (equal? (hash-table-ref/default *files-stale* p #f) m) (set! moved (cons p moved)))))
    (hash-table-walk *files-stale* (lambda (p _) (unless (hash-table-ref/default now p #f) (set! moved (cons p moved)))))
    (set! *files-stale* now)
    moved))

(define (files-restyle!)
  "Draw again the rows whose file was marked or unmarked since the last
  look — on every wake, after the open buffers have taken their files."
  (let ((id (*files-pane*)))
    (when (and id *files-root*)
      ; An open folder gained or lost an entry: list the tree again (what
      ; git ignores too — the new file may be).
      (when (%files-relist?)
        (files-load-ignored!)
        (files-render))
      (let ((moved (files-take-stale!)))
        (unless (null? moved)
          (let loop ((i 0))
            (when (< i (vector-length *files-rows*))
              (when (member (car (vector-ref *files-rows* i)) moved)
                (%pane-set-row id i (files-row-style i) (files-row-text (vector-ref *files-rows* i))))
              (loop (+ i 1)))))))))

; Last of the wake's hooks: files-changed-on-disk (05-buffers) has seen
; what the open buffers reloaded by then.
(set! *wake-hooks* (append *wake-hooks* (list files-restyle!)))

(define (files-selected)
  (and (< *files-sel* (vector-length *files-rows*)) (car (vector-ref *files-rows* *files-sel*))))

(define (files-select! i)
  (let ((id (*files-pane*)) (n (vector-length *files-rows*)))
    (when (and id (positive? n))
      (let ((old *files-sel*) (new (max 0 (min i (- n 1)))))
        (set! *files-sel* new)
        (%pane-set-row id old (files-row-style old) (files-row-text (vector-ref *files-rows* old)))
        (%pane-set-row id new (files-row-style new) (files-row-text (vector-ref *files-rows* new)))
        (%pane-reveal-row id new)))))

; ── Commands ───────────────────────────────────────────────────────────────

(define (files-open-root dir)
  "Root the tree at the git checkout DIR is in (DIR itself outside git),
  with the root open."
  (files-root-at! (or (%git-root dir) (real-file dir))))

(define (files-root-at! root)
  ; Root the tree at exactly ROOT, a real path, with the root open.
  (set! *files-root* root)
  (set! *files-open* (make-hash-table equal?))
  (hash-table-set! *files-open* root #t)
  (set! *files-sel* 0)
  (files-load-ignored!)
  (files-render)
  (*files-root-changed* root)
  root)

(define (files-set-root (dir #f))
  "Change the tree's root to DIR — prompted for, starting at the root it
  has, when not given. Exactly that directory, not the checkout it is in,
  so the tree can show one corner of a big checkout or a folder outside
  git. The root is also where a relative path at C-x C-f starts. A
  directory that does not exist is made, with the ones above it, once you
  answer y."
  (define (root-at p)
    (let ((rp (real-file p)))
      (files-root-at! rp) (*files-shown* #t) (echo "files: " rp)))
  (define (go d)
    (let* ((p (resolve-path (if (equal? d "") "." d)))
           (mkdir (%env-ref '%os-mkdir #f)))
      (cond ((files-dir? p) (root-at p))
            ((or (%os-stat p) (not mkdir)) (echo "not a directory: " d))
            (else
              (read-minibuffer
                (string-append p " does not exist; create it? (y/n) ")
                (lambda (ans)
                  (if (member (string-downcase (string-trim-both ans)) '("y" "yes"))
                    (guard (e (#t (echo "can't create " p ": " (if (string? e) e (*show-value* e)))))
                      (mkdir p)
                      (root-at p))
                    (echo "root unchanged"))))))))
  (if dir
    (go dir)
    (read-minibuffer "Root: " go :files (and *files-root* (string-append *files-root* "/")))))

(define (files-root-here)
  "Root the tree at the selected folder (or the folder the selected file
  is in)."
  (match (and (positive? (vector-length *files-rows*)) (vector-ref *files-rows* *files-sel*))
    ((path #t depth) (files-set-root path))
    ((path #f depth) (files-set-root (substring path 0 (- (string-length path) (string-length (files-base path)) 1))))
    (_ #f)))

(define (files-root-up)
  "Root the tree at the folder above its root."
  (when (and *files-root* (not (equal? *files-root* "/")))
    (let ((b (files-base *files-root*)))
      (files-set-root (let ((up (substring *files-root* 0 (- (string-length *files-root*) (string-length b) 1))))
                        (if (equal? up "") "/" up))))))

(define (files-refresh)
  "Read the tree again from disk — what changed since, and what git now
  ignores. The open folders stay open."
  (when *files-root*
    (files-load-ignored!)
    (files-render)
    (echo "files: " *files-root*)))

(define (files-expand)
  "Open the selected folder — right, or + in the tree."
  (match (and (positive? (vector-length *files-rows*)) (vector-ref *files-rows* *files-sel*))
    ((path #t depth) (hash-table-set! *files-open* path #t) (files-render))
    (_ #f)))

(define (files-collapse)
  "Close the selected folder, or, on a file or a closed folder, go up to
  the folder it is in — left, or - in the tree."
  (match (and (positive? (vector-length *files-rows*)) (vector-ref *files-rows* *files-sel*))
    ((path dir? depth)
      (if (and dir? (hash-table-ref/default *files-open* path #f) (positive? depth))
        (begin (hash-table-delete! *files-open* path) (files-render))
        ; Up to the parent row: the nearest row above with a smaller depth.
        (let loop ((i (- *files-sel* 1)))
          (cond ((< i 0) #f)
                ((< (caddr (vector-ref *files-rows* i)) depth) (files-select! i))
                (else (loop (- i 1)))))))
    (_ #f)))

(define (files-collapse-all)
  "Close every folder but the root."
  (set! *files-open* (make-hash-table equal?))
  (when *files-root* (hash-table-set! *files-open* *files-root* #t))
  (set! *files-sel* 0)
  (files-render))

(define (files-toggle-ignored)
  "Show or hide what git ignores — shown, dimmed, until i hides it."
  (set! *files-show-ignored* (not *files-show-ignored*))
  (files-render)
  (echo (if *files-show-ignored* "showing" "hiding") " what git ignores — i again to "
        (if *files-show-ignored* "hide" "show") " it"))

(define (files-activate)
  "RET in the tree: open the selected file as C-x C-f does — the keyboard
  goes to the editor — or open or close the selected folder."
  (match (and (positive? (vector-length *files-rows*)) (vector-ref *files-rows* *files-sel*))
    ((path #t depth)
      (if (and (hash-table-ref/default *files-open* path #f) (positive? depth))
        (hash-table-delete! *files-open* path)
        (hash-table-set! *files-open* path #t))
      (files-render))
    ((path #f depth) (open-path path) (focus-scene-editor))
    (_ #f)))

(define (files-load)
  "l in the tree: open the selected file and run it whole in its own
  language's image -- a .lisp file in SBCL, a .scm file in Scheme -- as
  C-c C-b would from its buffer."
  (match (and (positive? (vector-length *files-rows*)) (vector-ref *files-rows* *files-sel*))
    ((path #f depth) (open-path path) (focus-scene-editor) (eval-buffer))
    ((path #t depth) (echo "a folder: l loads a file"))
    (_ #f)))

(define (files-delete)
  "Delete the selected file from the disk, once you answer y — the
  delete key in the tree. Gone for good: it is not moved to a trash. A
  folder is not deleted from here, nor the root. A buffer showing the file
  stays open, and saving it writes the file again."
  (match (and (positive? (vector-length *files-rows*)) (vector-ref *files-rows* *files-sel*))
    ((path #t depth) (echo "delete: " (files-base path) " is a folder; only a file is deleted from the tree"))
    ((path #f depth)
      (read-minibuffer
        (string-append "Delete " (files-base path) " from the disk? (y/n) ")
        (lambda (ans)
          (if (member (string-downcase (string-trim-both ans)) '("y" "yes"))
            (guard (e (#t (echo "can't delete " path ": " (if (string? e) e (*show-value* e)))))
              (delete-file path)
              (files-render)
              (echo "deleted " path (if (buffer-for-file path) " — its buffer is still open" "")))
            (echo "not deleted")))))
    (_ #f)))

(define (files-reveal path)
  "Select PATH in the tree, opening the folders above it — how the tree
  follows the buffer on screen. Nothing outside the root."
  (when (and *files-root* path)
    (let ((rp (real-file path)))
      (when (and rp (string-prefix? (string-append *files-root* "/") rp))
        ; Open each folder between the root and the file.
        (let loop ((i (+ (string-length *files-root*) 1)))
          (let ((slash (string-contains rp "/" i)))
            (when slash
              (hash-table-set! *files-open* (substring rp 0 slash) #t)
              (loop (+ slash 1)))))
        (files-render)
        (let find ((i 0))
          (when (< i (vector-length *files-rows*))
            (if (equal? (car (vector-ref *files-rows* i)) rp)
              (files-select! i)
              (find (+ i 1)))))))))

(define (files-focus)
  "Give the tree the keys: the FOCUS, not typing — a typing pane takes a
  bare key as text, and the tree's keys (n, p, g, +, -) are commands in its
  own keymap."
  (let ((id (*files-pane*)))
    (when id
      (*files-shown* #t)
      (when (%typing-pane) (%release-typing))
      (set! *focus-held* #f)
      (%focus-pane id))))

(define (toggle-files)
  "Show or hide the file tree — the strip's folder icon."
  (if (*files-shown?*)
    (begin (*files-shown* #f) (when (equal? (%typing-pane) (*files-pane*)) (focus-scene-editor)))
    (begin (*files-shown* #t) (unless *files-root* (files-open-root ".")) (files-render))))

; ── Keys, the mouse, the menu ──────────────────────────────────────────────

(define (files-next)
  "Select the next row of the tree — down, or n."
  (files-select! (+ *files-sel* 1)))

(define (files-previous)
  "Select the row above in the tree — up, or p."
  (files-select! (- *files-sel* 1)))

(define (bind-files-keys)
  "(bind-files-keys)  ->  :files

The tree's own keys: up/down (p/n) move, RET opens, l opens and runs the file in its image, right/left (+/-)
expand and collapse, g reads the disk again, i hides what git ignores
(shown, dimmed, by default) or shows it again, r
changes the root, . roots it at the selected folder, ^ a level up, delete
(either of the two keys) deletes the selected file once you answer y, q
gives the keyboard back. Call it once the host's tree pane exists."
  (for-each (lambda (row) (bind-key (car row) (cadr row) :files))
            (list (list "down" files-next)
                  (list "n" files-next)
                  (list "up" files-previous)
                  (list "p" files-previous)
                  (list "return" files-activate)
                  (list "l" files-load)
                  (list "right" files-expand)
                  (list "+" files-expand)
                  (list "left" files-collapse)
                  (list "-" files-collapse)
                  (list "g" files-refresh)
                  (list "i" files-toggle-ignored)
                  (list "r" files-set-root)
                  (list "." files-root-here)
                  (list "^" files-root-up)
                  ; Both: a Mac's delete key is backspace.
                  (list "delete" files-delete)
                  (list "backspace" files-delete)
                  (list "q" focus-scene-editor)
                  (list "C-g" echo-clear)))
  :files)

; A click on a row selects it; on a file, opens it; on a folder, opens or
; closes it.
(add-handler
  *click-handlers*
  58
  :files
  (lambda (x y . _)
    ; Not while a menu is up: the click is the menu's.
    (let ((id (*files-pane*)))
      (and id (not (menu-open?))
           (let ((hit (%pane-at x y)))
             (and hit (equal? (car hit) id)
                  (begin
                    (files-focus)
                    (let ((row (%pane-row-at id x y)))
                      (when row (files-select! row) (files-activate)))
                    #t)))))))

(add-handler
  *wheel-handlers*
  36
  :files-scroll
  (lambda (d x y . _)
    (let ((id (*files-pane*)) (hit (and x y (%pane-at x y))))
      (and id hit (equal? (car hit) id)
           (begin (%pane-scroll id (* 3 (if (positive? d) 1 -1))) #t)))))

; The tree's menu acts on the row under the press, as the outliner's does.
(set-pane-menu! :files
  (lambda (x y id shift)
    (let ((row (%pane-row-at id x y)))
      (when row (files-select! row)))
    :files))

(define-menu
  :files
  (list (list "open" files-activate "RET")
        (list "load into the image" files-load "l")
        (list "expand" files-expand "+")
        (list "collapse" files-collapse "-")
        (list "collapse all" files-collapse-all)
        (list "refresh" files-refresh "g")
        (list "show/hide ignored" files-toggle-ignored "i")
        (list "root here" files-root-here ".")
        (list "root up a level" files-root-up "^")
        (list "change root…" files-set-root "r")
        (list "delete file…" files-delete "DEL")
        (list "hide the tree" toggle-files)))
