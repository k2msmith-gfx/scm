;## 21-ray.scm — a Scheme file written for ray: a scene, or a part of one.
;## Its verbs (add-box, set-camera, render) live in ray's image, not in
;## scm's, so the modeline says so: "Scheme (ray)" (Kevin, 2026-11-15).
;## The modeler, where every Scheme file runs in ray's image, says it of
;## them all (its own detector, asked first).
;##
;## And ray as THE backend (14-remote), which is where those verbs are
;## found (Kevin, 2026-12-01: "when I edit a scm scene with rust verbs in
;## it, it can find them - even better if I run the sceme program it's able
;## to link with ray"): M-x ray-start runs `ray --serve`, and M-. on a name
;## ray defines goes to it -- a prelude procedure's Scheme, a verb's Rust.

(define *ray-verbs*
  ; Calls that only a ray scene makes. A part of a scene (Fallingwater's
  ; masonry-04.scm) may make none of them; it is found by where it lives.
  '("(set-camera " "(render " "(render)" "(load-scene " "(clear-scene)" "(set-sky "
    "(add-sphere " "(add-box " "(add-cylinder " "(add-plane " "(add-mesh " "(add-light "
    "(add-sun " "(make-material "))

(define (ray-checkout-root path)
  "The ray checkout PATH is inside — the nearest directory above it holding
ray's prelude, scripts/scm/prelude.scm — or #f."
  (let loop ((dir (path-parent path)) (n 0))
    (and dir (< n 32)
         (if (file-exists? (string-append dir "/scripts/scm/prelude.scm"))
           dir
           (loop (path-parent dir) (+ n 1))))))

(define (ray-checkout-file? path)
  "Is PATH inside a ray checkout?"
  (and (ray-checkout-root path) #t))

(define (path-parent path)
  "PATH's directory, or #f at the top."
  (let loop ((i (- (string-length path) 1)))
    (cond ((< i 1) #f)
          ((char=? (string-ref path i) #\/) (substring path 0 i))
          (else (loop (- i 1))))))

(define (ray-text? path text)
  "Is the Scheme file at PATH, holding TEXT, written for ray?"
  (or (any (lambda (v) (string-contains text v)) *ray-verbs*)
      (and path (ray-checkout-file? path))))

(add-dialect-detector! "ray" ray-text?)

;; ── ray, started as the backend ────────────────────────────────────────────
;; One more Scheme remote-start can start (14-remote's *schemes*): `ray
;; --serve ADDR`, the protocol scm's speaks, so sends, the REPL, completion
;; and docs work as they do for a scm. It runs in the checkout the buffer is
;; in, where a scene's paths mean what they mean to `ray FILE` run there;
;; from a file outside one, in the editor's own directory. remote-connect
;; attaches to a `ray --tcp` already running instead.
(define *ray-program* "ray")      ; what remote-start runs for ray, with --serve

(define-scheme! "ray" (lambda () *ray-program*) (lambda () '()) "scheme")

(hash-table-set! *scheme-dirs* "ray"
  (lambda ()
    (let ((path (buffer-path (%editor-active-buffer (editor-pane-id)))))
      (and (string? path) (ray-checkout-root path)))))

(define (ray-start)
  "Start ray in a process of its own — `ray --serve`, in the ray checkout
this buffer's file is in — as the backend every Scheme file sends to: C-c
C-c builds the scene there, (render \"out.png\") at the REPL traces it, and
ray's verbs complete, describe and answer M-.. M-x remote-stop stops it.
(remote-start \"ray\")."
  (remote-start "ray"))

;; ── Where ray defines a name (M-., 10-xref) ────────────────────────────────
;; Two halves, because ray's API is in two languages. A procedure of ray's
;; prelude is Scheme: its files go in the index. A verb is Rust, which no
;; index of Scheme text holds: ray says where it is, (verb-source NAME) → (path
;; line) — asked of the ray the buffer sends to, or of this image where this
;; image IS ray's (the modeler).

(define (ray-ask conn code)
  ; CODE's value in the image at CONN, read back — or #f: the image busy
  ; with a send, an error there, or a value that does not read.
  (and (zero? (%remote-running conn))
       (guard (e (#t #f))
         (let ((r (%remote-eval conn code #f 5)))
           (and (eq? (%alist-ref r :status #f) 'ok)
                (read (open-input-string (%alist-ref r :value "#f"))))))))

(define (ray-verb-source name)
  ; (verb-source NAME) as ray answers it, or #f: asked of the Scheme the
  ; buffer's sends go to, inside a guard so that one that is not ray —
  ; scm, lux — answers #f rather than an error; else of this image.
  (let* ((b (running-image-backend (%editor-active-buffer (editor-pane-id))))
         (conn (and b (%alist-ref b :conn #f))))
    (cond (conn
            (and (equal? (remote-language) "scheme")
                 (ray-ask conn (string-append "(guard (e (#t #f)) (verb-source "
                                              (let ((out (open-output-string))) (write name out) (get-output-string out))
                                              "))"))))
          (b #f)
          ((%env-ref 'verb-source #f) => (lambda (ask) (guard (e (#t #f)) (ask name))))
          (else #f))))

(define (ray-verb-site answer)
  ; ANSWER — (path line), the line from 1 — as a definition site, the
  ; column after the line's `fn `; #f when it is no answer, or names a file
  ; that is not on this machine (ray says where it was BUILT).
  (match answer
    ((path line)
      (and (string? path) (number? line) (file-exists? path)
           (let* ((at (- (exact (round line)) 1))
                  (text (%list-ref/default (string-split (slurp path) "\n") at ""))
                  (i (string-contains text "fn ")))
             (list path at (if i (+ i 3) 0) "fn"))))
    (_ #f)))

(define (ray-verb-sites name)
  "Where ray's verb NAME is written in Rust, as definition sites — one, or
none: for a name that is not a verb, with no ray to ask, or a ray built
somewhere else."
  (if-let ((site (ray-verb-site (ray-verb-source name)))) (list site) '()))

(set! *definition-fallbacks* (append *definition-fallbacks* (list ray-verb-sites)))

; ray's Scheme, into the index: scripts/scm/*.scm of a checkout, once each
; (a file saved from a buffer re-indexes itself, 05-buffers).
(define *ray-roots-indexed* (make-hash-table equal?))   ; root -> #t
(define *ray-remote-roots* (make-hash-table equal?))    ; connection -> root, or #f

(define (ray-index-root! root)
  (unless (hash-table-ref/default *ray-roots-indexed* root #f)
    (hash-table-set! *ray-roots-indexed* root #t)
    (let ((dir (string-append root "/scripts/scm")))
      (for-each (lambda (name)
                  (when (string-suffix? ".scm" name)
                    (let ((file (string-append dir "/" name)))
                      (guard (e (#t #f)) (%xref-update (real-file file) (slurp file))))))
                (or (%os-dir dir) '())))))

(define (ray-remote-root conn)
  ; The source tree the ray at CONN was built in — what its verbs' paths
  ; are under — or #f; asked once for each connection that could answer.
  (if (not (eq? (hash-table-ref/default *ray-remote-roots* conn 'unasked) 'unasked))
    (hash-table-ref/default *ray-remote-roots* conn #f)
    (and (zero? (%remote-running conn))
         (let ((root (match (ray-ask conn "(guard (e (#t #f)) (verb-source \"verb-source\"))")
                       ((path . _)
                         (and (string? path)
                              (if-let ((i (string-contains path "/src/"))) (substring path 0 i) #f)))
                       (_ #f))))
           (hash-table-set! *ray-remote-roots* conn root)
           root))))

(define (ray-note-preludes!)
  ; Before a lookup: the preludes of the checkout the buffer is in, and of
  ; the tree the ray it sends to was built in. Not where the host indexes
  ; ray's preludes itself (the modeler's xref-reindex).
  (unless (%env-ref '%xref-prelude-dirs #f)
    (let ((path (buffer-path (%editor-active-buffer (editor-pane-id)))))
      (when (string? path)
        (when-let ((root (ray-checkout-root path))) (ray-index-root! root))))
    (when-let ((conn (scheme-remote)))
      (when (equal? (remote-language) "scheme")
        (when-let ((root (ray-remote-root conn)))
          (when (file-exists? (string-append root "/scripts/scm/prelude.scm"))
            (ray-index-root! root)))))))

(set! *xref-note-hooks* (append *xref-note-hooks* (list ray-note-preludes!)))
