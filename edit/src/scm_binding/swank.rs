//! **A Swank client** (docs/swank-plan.md, W1): `edit` speaking SLIME's
//! protocol to the Lisp half of SLIME, running in an SBCL the editor starts
//! (`edit/sbcl/swank/`, the vendored copy) or in an image it attaches to.
//!
//! This is a second client beside `remote.rs`, not a change to it: that one
//! speaks scm's REPL protocol with scm's own types, and Swank's wire shares
//! nothing with it but a socket. The structure is borrowed — a reader thread
//! per connection, a request's answer matched by its id, the host woken, the
//! shell draining with a poll.
//!
//! **The wire** (`swank/rpc.lisp`): six hexadecimal digits giving the length
//! in UTF-8 octets, then one datum, both ways. A request is
//! `(:emacs-rex FORM PACKAGE THREAD ID)`; its answer `(:return (:ok V) ID)`
//! or `(:return (:abort "…") ID)`. Everything else Swank sends is an event —
//! output, a break, a prompt for a line — and goes to the shell in order.
//!
//! **A request's FORM is read by Swank in its own I/O package**, which uses
//! no other: a bare `eq` there is not CL's (W1 found it so). Every FORM the
//! shell builds names each symbol with its package -- `(swank:autodoc …)`,
//! `(cl:list …)` -- and carries the user's code as STRINGS, read by Swank
//! in the request's PACKAGE.
//!
//! **What Swank prints is read here** ([`read`]), into a [`Sx`] that can
//! cross threads, and becomes a [`Val`] on the UI thread: `nil` the empty
//! list, `t` `#t`, a keyword a keyword, any other symbol a symbol (lower
//! case as Swank prints them, `swank::foo` kept whole). FORMs go the other
//! way as text the shell builds.
//!
//! **Three things the reader thread does itself**, because the shell may be
//! busy or blocked in [`ask`]:
//!
//! - `(:ping THREAD TAG)` is answered `(:emacs-pong THREAD TAG)` at once —
//!   Swank takes silence as a dead editor.
//! - `(:write-string TEXT nil THREAD)` is acknowledged `(:write-done THREAD)`
//!   (W0: the printing thread WAITS for it). At once while the shell's queue
//!   is short; past [`ACK_HIGH`] unread messages the acknowledgement waits
//!   for the shell's next poll, so a `(loop (print 1))` is held to the pace
//!   the editor reads at and the queue cannot grow without bound.
//! - A break raised by a request nobody will read — a question [`ask`]
//!   asked, or one it gave up on — is aborted where it stands, so no worker
//!   thread is left in a break that nothing lists (the plan's "a sync
//!   question that breaks").

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use scm::Val;

use super::{val_num, val_text, val_textv};

/// Unread messages past which output is acknowledged only by a poll.
const ACK_HIGH: usize = 256;

// ── What Swank prints ─────────────────────────────────────────────────────

/// One datum as Swank prints it: `Send`, so the reader thread can route it.
#[derive(Clone, Debug, PartialEq)]
pub enum Sx {
    Nil,
    T,
    Int(i64),
    /// An integer too wide for `i64`, as its decimal text.
    Big(String),
    Float(f64),
    Str(String),
    /// A keyword, without its colon.
    Kw(String),
    /// Any other symbol, as printed (`swank::%cursor-marker%`).
    Sym(String),
    List(Vec<Sx>),
    /// `(a b . c)`: the elements, and what the last cdr is.
    Dotted(Vec<Sx>, Box<Sx>),
}

impl Sx {
    fn as_list(&self) -> &[Sx] {
        match self {
            Sx::List(xs) => xs,
            _ => &[],
        }
    }

    fn kw(&self) -> Option<&str> {
        match self {
            Sx::Kw(k) => Some(k),
            _ => None,
        }
    }

    fn int(&self) -> Option<i64> {
        match self {
            Sx::Int(n) => Some(*n),
            _ => None,
        }
    }

    /// This datum as a `Val`.
    pub fn to_val(&self) -> Val {
        match self {
            Sx::Nil => Val::Null,
            Sx::T => Val::Bool(true),
            Sx::Int(n) => Val::Int(*n),
            Sx::Big(s) => Val::BigInt(s.clone()),
            Sx::Float(x) => Val::Float(*x),
            Sx::Str(s) => Val::Str(s.clone()),
            Sx::Kw(k) => Val::Keyword(k.clone()),
            Sx::Sym(s) => Val::Sym(s.clone()),
            Sx::List(xs) => Val::List(xs.iter().map(Sx::to_val).collect()),
            Sx::Dotted(xs, tail) => xs.iter().rev().fold(tail.to_val(), |acc, x| Val::Pair(Box::new(x.to_val()), Box::new(acc))),
        }
    }

    /// The thread named in a message's field `i`: a number, or a keyword
    /// (`:repl-thread`), as text to write back.
    fn thread_text(&self) -> Option<String> {
        match self {
            Sx::Int(n) => Some(n.to_string()),
            Sx::Kw(k) => Some(format!(":{k}")),
            Sx::T => Some("t".into()),
            _ => None,
        }
    }
}

/// Read one datum from `text` as Swank prints it (`prin1` in its own
/// package, `*print-case*` down): lists and dotted pairs, strings with `\`
/// escapes, integers, floats in any of CL's exponent letters, keywords,
/// symbols with or without a package, `|quoted|` symbols, `#\` characters
/// (as one-character strings) and `'x` (as `(quote x)`). Nothing else can
/// appear outside a string in what Swank sends.
pub fn read(text: &str) -> Result<Sx, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let x = datum(&chars, &mut i)?;
    skip_blank(&chars, &mut i);
    if i < chars.len() {
        return Err(format!("text after the datum at {i}"));
    }
    Ok(x)
}

fn skip_blank(c: &[char], i: &mut usize) {
    while *i < c.len() && c[*i].is_whitespace() {
        *i += 1;
    }
}

fn datum(c: &[char], i: &mut usize) -> Result<Sx, String> {
    skip_blank(c, i);
    let Some(&ch) = c.get(*i) else { return Err("end of text".into()) };
    match ch {
        '(' => {
            *i += 1;
            let mut xs = Vec::new();
            loop {
                skip_blank(c, i);
                match c.get(*i) {
                    None => return Err("a list never closed".into()),
                    Some(')') => {
                        *i += 1;
                        return Ok(if xs.is_empty() { Sx::Nil } else { Sx::List(xs) });
                    }
                    Some('.') if c.get(*i + 1).is_none_or(|n| n.is_whitespace() || *n == '(' || *n == '"') && !xs.is_empty() => {
                        *i += 1;
                        let tail = datum(c, i)?;
                        skip_blank(c, i);
                        if c.get(*i) != Some(&')') {
                            return Err("more than one datum after a dot".into());
                        }
                        *i += 1;
                        return Ok(match tail {
                            Sx::Nil => Sx::List(xs),
                            Sx::List(more) => {
                                xs.extend(more);
                                Sx::List(xs)
                            }
                            other => Sx::Dotted(xs, Box::new(other)),
                        });
                    }
                    Some(_) => xs.push(datum(c, i)?),
                }
            }
        }
        ')' => Err(format!("a stray ) at {}", *i)),
        '"' => {
            *i += 1;
            let mut s = String::new();
            loop {
                match c.get(*i) {
                    None => return Err("a string never closed".into()),
                    Some('"') => {
                        *i += 1;
                        return Ok(Sx::Str(s));
                    }
                    Some('\\') => {
                        *i += 1;
                        if let Some(&e) = c.get(*i) {
                            s.push(e);
                        }
                        *i += 1;
                    }
                    Some(&x) => {
                        s.push(x);
                        *i += 1;
                    }
                }
            }
        }
        '\'' => {
            *i += 1;
            Ok(Sx::List(vec![Sx::Sym("quote".into()), datum(c, i)?]))
        }
        '#' if c.get(*i + 1) == Some(&'\\') => {
            // A character: `#\a`, `#\Space`, `#\(`.
            *i += 2;
            let start = *i;
            *i += 1;
            while *i < c.len() && !c[*i].is_whitespace() && c[*i] != ')' && c[*i] != '(' {
                *i += 1;
            }
            let name: String = c[start..*i].iter().collect();
            let ch = match name.to_ascii_lowercase().as_str() {
                "space" => ' ',
                "newline" | "linefeed" => '\n',
                "tab" => '\t',
                "return" => '\r',
                _ => name.chars().next().unwrap_or(' '),
            };
            Ok(Sx::Str(ch.to_string()))
        }
        _ => {
            let start = *i;
            let mut text = String::new();
            let mut quoted = false;
            while let Some(&x) = c.get(*i) {
                if x == '|' {
                    quoted = true;
                    *i += 1;
                    while let Some(&y) = c.get(*i) {
                        *i += 1;
                        if y == '|' {
                            break;
                        }
                        text.push(y);
                    }
                    continue;
                }
                if x.is_whitespace() || x == '(' || x == ')' || x == '"' || x == '\'' {
                    break;
                }
                if x == '\\' {
                    *i += 1;
                    if let Some(&y) = c.get(*i) {
                        text.push(y);
                    }
                    *i += 1;
                    continue;
                }
                text.push(x);
                *i += 1;
            }
            if *i == start {
                return Err(format!("nothing readable at {start}"));
            }
            Ok(atom(text, quoted))
        }
    }
}

fn atom(text: String, quoted: bool) -> Sx {
    if quoted {
        return Sx::Sym(text);
    }
    match text.to_ascii_lowercase().as_str() {
        "nil" => return Sx::Nil,
        "t" => return Sx::T,
        _ => {}
    }
    if let Some(k) = text.strip_prefix(':') {
        return Sx::Kw(k.to_string());
    }
    let digits = text.strip_prefix(['-', '+']).unwrap_or(&text);
    if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
        return match text.parse::<i64>() {
            Ok(n) => Sx::Int(n),
            Err(_) => Sx::Big(text.trim_start_matches('+').to_string()),
        };
    }
    // A float: CL writes its exponent with e, d, f, s or l.
    if digits.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '.') {
        let normal: String = text.chars().map(|c| if "dDfFsSlL".contains(c) { 'e' } else { c }).collect();
        if let Ok(x) = normal.parse::<f64>() {
            return Sx::Float(x);
        }
    }
    Sx::Sym(text)
}

/// A string as Common Lisp reads one: only `"` and `\` are escaped.
pub fn lisp_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

// ── The connection ────────────────────────────────────────────────────────

/// What the reader thread and the UI thread share for one connection.
#[derive(Default)]
struct Shared {
    writer: Mutex<Option<TcpStream>>,
    /// Requests a caller is blocked on, by id.
    waiting: Mutex<HashMap<u64, mpsc::Sender<Sx>>>,
    /// Async requests not yet answered.
    pending: Mutex<HashSet<u64>>,
    /// Requests whose answers nobody will read: a timed-out ask, and the
    /// aborts this client sends on its own. Their answers are dropped, and
    /// a break they raise is aborted.
    orphans: Mutex<HashSet<u64>>,
    /// Breaks this client is aborting, (thread, level): their `:debug-*`
    /// events are not the shell's. A question asked on a break's own thread
    /// (a call's locals) breaks a level below the user's, on that thread.
    quiet: Mutex<HashSet<(String, i64)>>,
    /// Everything for the shell, in order.
    inbox: Mutex<VecDeque<Sx>>,
    /// Output acknowledgements held for the next poll.
    acks: Mutex<Vec<String>>,
    /// Ids for requests this client makes on its own (aborts).
    next_id: Mutex<u64>,
    closed: Mutex<Option<String>>,
}

/// `EDIT_SWANK_TRACE=FILE`: every message to and from Swank appended to
/// FILE, for a fault that only timing shows.
fn trace(line: &str) {
    if let Some(path) = std::env::var_os("EDIT_SWANK_TRACE") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{line}");
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    /// Frame and write one message.
    fn write(&self, text: &str) -> Result<(), String> {
        let mut w = lock(&self.writer);
        let w = w.as_mut().ok_or("not connected")?;
        let bytes = text.as_bytes();
        if bytes.len() > 0xff_ffff {
            return Err(format!("a message of {} bytes is past the wire's limit", bytes.len()));
        }
        let mut framed = format!("{:06x}", bytes.len()).into_bytes();
        framed.extend_from_slice(bytes);
        w.write_all(&framed).and_then(|()| w.flush()).map_err(|e| e.to_string())
    }

    fn id(&self) -> u64 {
        let mut n = lock(&self.next_id);
        *n += 1;
        *n
    }

    /// A request, with its id.
    fn rex(&self, form: &str, package: &str, thread: &str) -> Result<u64, String> {
        if let Some(why) = lock(&self.closed).clone() {
            return Err(why);
        }
        let id = self.id();
        trace(&format!("swank -> {id} {thread} {form}"));
        self.write(&format!("(:emacs-rex {form} {} {thread} {id})", lisp_string(package)))?;
        Ok(id)
    }

    fn push(&self, x: Sx) {
        lock(&self.inbox).push_back(x);
        crate::wake::wake();
    }

    /// One message from Swank, routed.
    fn take(&self, msg: Sx) {
        trace(&format!("swank <- {msg:?}"));
        let xs = msg.as_list();
        match xs.first().and_then(Sx::kw) {
            Some("ping") if xs.len() == 3 => {
                if let (Some(t), Some(tag)) = (xs[1].thread_text(), xs[2].int()) {
                    let _ = self.write(&format!("(:emacs-pong {t} {tag})"));
                }
            }
            Some("write-string") => {
                if let Some(t) = xs.get(3).and_then(Sx::thread_text) {
                    if lock(&self.inbox).len() < ACK_HIGH {
                        let _ = self.write(&format!("(:write-done {t})"));
                    } else {
                        lock(&self.acks).push(t);
                    }
                }
                self.push(msg);
            }
            Some("return") if xs.len() == 3 => {
                let Some(id) = xs[2].int().map(|n| n as u64) else { return };
                if let Some(w) = lock(&self.waiting).remove(&id) {
                    let _ = w.send(xs[1].clone());
                } else if lock(&self.orphans).remove(&id) {
                } else {
                    lock(&self.pending).remove(&id);
                    self.push(msg);
                }
            }
            // (:debug THREAD LEVEL CONDITION RESTARTS FRAMES PENDING-IDS),
            // the pending requests innermost first (`*pending-continuations*`,
            // pushed as each is taken): the first raised it.
            Some("debug") if xs.len() == 7 => {
                let thread = xs[1].thread_text().unwrap_or_default();
                let level = xs[2].int().unwrap_or(0);
                let raised_by = xs[6].as_list().first().and_then(Sx::int).map(|n| n as u64);
                let unread = raised_by.is_some_and(|id| lock(&self.waiting).contains_key(&id) || lock(&self.orphans).contains(&id));
                if unread {
                    // This level only: the user's break below it stays.
                    lock(&self.quiet).insert((thread.clone(), level));
                    let id = self.id();
                    lock(&self.orphans).insert(id);
                    let _ = self.write(&format!("(:emacs-rex (swank:sldb-abort) \"COMMON-LISP-USER\" {thread} {id})"));
                } else {
                    self.push(msg);
                }
            }
            Some("debug-activate" | "debug-return") => {
                let key = (xs.get(1).and_then(Sx::thread_text).unwrap_or_default(), xs.get(2).and_then(Sx::int).unwrap_or(0));
                let quiet = lock(&self.quiet).contains(&key);
                if quiet {
                    if xs[0].kw() == Some("debug-return") {
                        lock(&self.quiet).remove(&key);
                    }
                } else {
                    self.push(msg);
                }
            }
            _ => self.push(msg),
        }
    }

    /// The connection is gone: every request still out fails, saying so.
    fn close(&self, why: String) {
        *lock(&self.closed) = Some(why.clone());
        lock(&self.waiting).clear();
        let ids: Vec<u64> = lock(&self.pending).drain().collect();
        for id in ids {
            self.push(Sx::List(vec![Sx::Kw("return".into()), Sx::List(vec![Sx::Kw("abort".into()), Sx::Str(why.clone())]), Sx::Int(id as i64)]));
        }
        self.push(Sx::List(vec![Sx::Kw("closed".into()), Sx::Str(why)]));
    }
}

fn read_loop(mut stream: TcpStream, shared: Arc<Shared>, addr: String) {
    let why = loop {
        let mut head = [0u8; 6];
        if let Err(e) = stream.read_exact(&mut head) {
            break format!("{addr} closed the connection ({e})");
        }
        let Some(len) = std::str::from_utf8(&head).ok().and_then(|h| usize::from_str_radix(h, 16).ok()) else {
            break format!("{addr} sent a frame with no length: {:?}", String::from_utf8_lossy(&head));
        };
        let mut body = vec![0u8; len];
        if let Err(e) = stream.read_exact(&mut body) {
            break format!("{addr} closed the connection mid-message ({e})");
        }
        let text = String::from_utf8_lossy(&body);
        match read(&text) {
            Ok(msg) => shared.take(msg),
            Err(e) => shared.push(Sx::List(vec![Sx::Kw("unreadable".into()), Sx::Str(text.into_owned()), Sx::Str(e)])),
        }
    };
    shared.close(why);
}

struct Conn {
    addr: String,
    shared: Arc<Shared>,
    /// The SBCL, when this editor started it: killed with the connection.
    child: Option<std::process::Child>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        if let Some(w) = lock(&self.shared.writer).take() {
            let _ = w.shutdown(std::net::Shutdown::Both);
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

thread_local! {
    static CONNS: RefCell<HashMap<u32, Conn>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u32> = const { Cell::new(1) };
}

fn with_conn<T>(id: u32, f: impl FnOnce(&Conn) -> Result<T, String>) -> Result<T, String> {
    CONNS.with(|c| f(c.borrow().get(&id).ok_or("no such Swank connection")?))
}

/// Connect to a Swank at `addr`, sending `~/.slime-secret` first where there
/// is one, as Swank expects of every client.
fn connect(addr: &str, child: Option<std::process::Child>) -> Result<u32, String> {
    let stream = TcpStream::connect(addr).map_err(|e| format!("{addr}: {e}"))?;
    let _ = stream.set_nodelay(true);
    let reader = stream.try_clone().map_err(|e| format!("{addr}: {e}"))?;
    let shared = Arc::new(Shared::default());
    *lock(&shared.writer) = Some(stream);
    if let Some(home) = std::env::var_os("HOME")
        && let Ok(secret) = std::fs::read_to_string(std::path::Path::new(&home).join(".slime-secret"))
        && let Some(line) = secret.lines().next()
    {
        shared.write(line)?;
    }
    let (s, a) = (shared.clone(), addr.to_string());
    std::thread::spawn(move || read_loop(reader, s, a));
    let id = NEXT.with(|n| n.replace(n.get() + 1));
    CONNS.with(|c| c.borrow_mut().insert(id, Conn { addr: addr.to_string(), shared, child }));
    Ok(id)
}

/// Run `program ARGS…`, in which each `{port}` is a free port, and connect
/// to 127.0.0.1 on it once it listens. Its output goes to `log` (or
/// nowhere); a first start compiles Swank, so the wait is long.
fn start(program: &str, args: &[String], dir: Option<&str>, log: Option<&str>, wait: Duration) -> Result<u32, String> {
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
    let addr = format!("127.0.0.1:{port}");
    let args: Vec<String> = args.iter().map(|a| a.replace("{port}", &port.to_string())).collect();
    let mut command = std::process::Command::new(program);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    let (out, err) = match log.map(std::fs::File::create) {
        Some(Ok(f)) => {
            let g = f.try_clone().map_err(|e| e.to_string())?;
            (std::process::Stdio::from(f), std::process::Stdio::from(g))
        }
        _ => (std::process::Stdio::null(), std::process::Stdio::null()),
    };
    let mut child = command
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .stderr(err)
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    let t0 = Instant::now();
    loop {
        if TcpStream::connect(&addr).is_ok() {
            return connect(&addr, Some(child));
        }
        let tail = || log.and_then(|l| std::fs::read_to_string(l).ok()).map(|t| format!(": {}", last_lines(&t, 6))).unwrap_or_default();
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("{program} exited before Swank listened ({status}){}", tail()));
        }
        if t0.elapsed() > wait {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{program}: Swank did not listen within {} s{}", wait.as_secs(), tail()));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join(" / ")
}

/// Send FORM in PACKAGE on THREAD (`t`, `:repl-thread`, a number); its
/// `:return` comes through [`poll`].
fn rex(id: u32, form: &str, package: &str, thread: &str) -> Result<u64, String> {
    with_conn(id, |c| {
        let rid = c.shared.rex(form, package, thread)?;
        lock(&c.shared.pending).insert(rid);
        Ok(rid)
    })
}

/// Ask FORM on a worker of its own and wait for its answer: `(:ok V)` or
/// `(:abort TEXT)`. A break it raises is aborted (the answer is then
/// `(:abort …)`); past `timeout` it is given up — its answer, should one
/// come, is dropped and its break aborted.
#[cfg(test)]
fn ask(id: u32, form: &str, package: &str, timeout: Duration) -> Result<Sx, String> {
    ask_on(id, form, package, "t", timeout)
}

/// [`ask`] on THREAD: a break's own (`frame-locals-and-catch-tags` must run
/// there), or `t` for a worker of its own.
fn ask_on(id: u32, form: &str, package: &str, thread: &str, timeout: Duration) -> Result<Sx, String> {
    let (rx, shared, rid) = with_conn(id, |c| {
        let (tx, rx) = mpsc::channel();
        let rid = {
            // Registered before it is written, so the answer cannot beat it.
            let rid = c.shared.id();
            lock(&c.shared.waiting).insert(rid, tx);
            rid
        };
        if let Err(e) = c.shared.write(&format!("(:emacs-rex {form} {} {thread} {rid})", lisp_string(package))) {
            lock(&c.shared.waiting).remove(&rid);
            return Err(e);
        }
        Ok((rx, c.shared.clone(), rid))
    })?;
    match rx.recv_timeout(timeout) {
        Ok(answer) => Ok(answer),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(lock(&shared.closed).clone().unwrap_or_else(|| "the connection closed".into())),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            if lock(&shared.waiting).remove(&rid).is_some() {
                lock(&shared.orphans).insert(rid);
            }
            Err(format!("no answer within {:.1} s", timeout.as_secs_f64()))
        }
    }
}

/// Write MESSAGE as it is: `(:emacs-interrupt :repl-thread)`,
/// `(:emacs-return-string T TAG "…")`, `(:emacs-return T TAG V)`.
fn send_raw(id: u32, message: &str) -> Result<(), String> {
    with_conn(id, |c| c.shared.write(message))
}

/// Every message that has come, on every connection, oldest first on each:
/// (connection, message). Output held back is acknowledged now.
fn poll() -> Vec<(u32, Sx)> {
    CONNS.with(|c| {
        let mut out = Vec::new();
        for (&id, conn) in c.borrow().iter() {
            out.extend(lock(&conn.shared.inbox).drain(..).map(|m| (id, m)));
            let acks: Vec<String> = lock(&conn.shared.acks).drain(..).collect();
            for t in acks {
                let _ = conn.shared.write(&format!("(:write-done {t})"));
            }
        }
        out
    })
}

fn pending(id: u32) -> usize {
    with_conn(id, |c| Ok(lock(&c.shared.pending).len())).unwrap_or(0)
}

fn close(id: u32) {
    drop(CONNS.with(|c| c.borrow_mut().remove(&id)));
}

/// Stop every SBCL this editor started.
pub fn close_all() {
    let ids: Vec<u32> = CONNS.with(|c| c.borrow().keys().copied().collect());
    for id in ids {
        close(id);
    }
}

fn conn_id(args: &[Val]) -> u32 {
    val_num(args, 0) as u32
}

fn text_arg(args: &[Val], i: usize, what: &str) -> Result<String, String> {
    val_text(args, i).ok_or_else(|| format!("{what}: a string"))
}

pub(super) fn install(interp: &mut scm::Interp) -> Result<Vec<&'static str>, scm::EmbedError> {
    // `(%swank-start program args dir log secs)` — run PROGRAM with ARGS
    // (each "{port}" a free port), in DIR (or here), its output to LOG (or
    // nowhere), and connect once Swank listens, waiting at most SECS: the
    // connection's id. Raises, with the log's last lines, when it cannot.
    interp.define_fn("%swank-start", |args| {
        let program = text_arg(args, 0, "%swank-start")?;
        let argv = val_textv(args, 1);
        let dir = val_text(args, 2);
        let log = val_text(args, 3);
        let secs = match args.get(4) {
            Some(Val::Int(_) | Val::Float(_)) => val_num(args, 4),
            _ => 60.0,
        };
        start(&program, &argv, dir.as_deref(), log.as_deref(), Duration::from_secs_f64(secs)).map(|id| Val::Int(id as i64))
    })?;
    // `(%swank-connect "host:port")` — attach to a Swank already running.
    interp.define_fn("%swank-connect", |args| {
        let addr = text_arg(args, 0, "%swank-connect")?;
        connect(&addr, None).map(|id| Val::Int(id as i64))
    })?;
    // `(%swank-address conn)` — "host:port".
    interp.define_fn("%swank-address", |args| with_conn(conn_id(args), |c| Ok(Val::Str(c.addr.clone()))))?;
    // `(%swank-closed conn)` — why the connection closed, or #f while open.
    interp.define_fn("%swank-closed", |args| {
        Ok(with_conn(conn_id(args), |c| Ok(lock(&c.shared.closed).clone())).ok().flatten().map_or(Val::Bool(false), Val::Str))
    })?;
    // `(%swank-close conn)` — close it, stopping an SBCL this editor started.
    interp.define_fn("%swank-close", |args| {
        close(conn_id(args));
        Ok(Val::Unspecified)
    })?;
    // `(%swank-rex conn form package thread)` — send, not waiting: the
    // request's id, whose `(:return … ID)` comes through `%swank-poll`.
    // THREAD is "t", ":repl-thread" or a thread's number, as text.
    interp.define_fn("%swank-rex", |args| {
        let form = text_arg(args, 1, "%swank-rex")?;
        let package = val_text(args, 2).unwrap_or_else(|| "COMMON-LISP-USER".into());
        let thread = match args.get(3) {
            Some(Val::Int(n)) => n.to_string(),
            _ => val_text(args, 3).unwrap_or_else(|| "t".into()),
        };
        rex(conn_id(args), &form, &package, &thread).map(|n| Val::Int(n as i64))
    })?;
    // `(%swank-ask conn form package secs [thread])` — ask and wait, on a
    // worker of its own or on THREAD (a break's, as text): `(:ok value)` or
    // `(:abort text)`. Raises when the connection is gone or SECS pass.
    interp.define_fn("%swank-ask", |args| {
        let form = text_arg(args, 1, "%swank-ask")?;
        let package = val_text(args, 2).unwrap_or_else(|| "COMMON-LISP-USER".into());
        let secs = match args.get(3) {
            Some(Val::Int(_) | Val::Float(_)) => val_num(args, 3),
            _ => 5.0,
        };
        let thread = match args.get(4) {
            Some(Val::Int(n)) => n.to_string(),
            _ => val_text(args, 4).unwrap_or_else(|| "t".into()),
        };
        ask_on(conn_id(args), &form, &package, &thread, Duration::from_secs_f64(secs)).map(|x| x.to_val())
    })?;
    // `(%swank-send conn message)` — write MESSAGE, framed, as it is.
    interp.define_fn("%swank-send", |args| {
        let message = text_arg(args, 1, "%swank-send")?;
        send_raw(conn_id(args), &message).map(|()| Val::Unspecified)
    })?;
    // `(%swank-poll)` — every message that has come: ((conn . message) …).
    interp.define_fn("%swank-poll", |_| {
        Ok(Val::List(poll().into_iter().map(|(id, m)| Val::Pair(Box::new(Val::Int(id as i64)), Box::new(m.to_val()))).collect()))
    })?;
    // `(%swank-pending conn)` — how many `%swank-rex` requests are unanswered.
    interp.define_fn("%swank-pending", |args| Ok(Val::Int(pending(conn_id(args)) as i64)))?;
    // `(%lisp-string s)` — S as Common Lisp reads a string.
    interp.define_fn("%lisp-string", |args| Ok(Val::Str(lisp_string(&val_text(args, 0).unwrap_or_default()))))?;
    // `(%swank-home)` — (sources . compiled-files): the vendored Swank's
    // directory and where SBCL is to put what it compiles of it.
    interp.define_fn("%swank-home", |_| {
        let (src, fasl) = swank_home()?;
        Ok(Val::Pair(Box::new(Val::Str(src.to_string_lossy().into_owned())), Box::new(Val::Str(fasl.to_string_lossy().into_owned()))))
    })?;
    Ok(vec![
        "%swank-home",
        "%swank-start",
        "%swank-connect",
        "%swank-address",
        "%swank-closed",
        "%swank-close",
        "%swank-rex",
        "%swank-ask",
        "%swank-send",
        "%swank-poll",
        "%swank-pending",
        "%lisp-string",
    ])
}

// ── Where Swank comes from (W2) ───────────────────────────────────────────

/// The vendored Swank's version (`edit/sbcl/swank/VENDORED.md`).
pub const SWANK_VERSION: &str = "2.32";

/// Every file of the vendored Swank that SBCL loads, compiled in: ray's
/// modeler builds `edit` from a git checkout in Cargo's cache, which may be
/// gone when the binary runs.
const SWANK_FILES: &[(&str, &str)] = &[
    ("contrib/swank-arglists.lisp", include_str!("../../sbcl/swank/contrib/swank-arglists.lisp")),
    ("contrib/swank-asdf.lisp", include_str!("../../sbcl/swank/contrib/swank-asdf.lisp")),
    ("contrib/swank-c-p-c.lisp", include_str!("../../sbcl/swank/contrib/swank-c-p-c.lisp")),
    ("contrib/swank-fancy-inspector.lisp", include_str!("../../sbcl/swank/contrib/swank-fancy-inspector.lisp")),
    ("contrib/swank-fuzzy.lisp", include_str!("../../sbcl/swank/contrib/swank-fuzzy.lisp")),
    ("contrib/swank-hyperdoc.lisp", include_str!("../../sbcl/swank/contrib/swank-hyperdoc.lisp")),
    ("contrib/swank-indentation.lisp", include_str!("../../sbcl/swank/contrib/swank-indentation.lisp")),
    ("contrib/swank-macrostep.lisp", include_str!("../../sbcl/swank/contrib/swank-macrostep.lisp")),
    ("contrib/swank-mrepl.lisp", include_str!("../../sbcl/swank/contrib/swank-mrepl.lisp")),
    ("contrib/swank-package-fu.lisp", include_str!("../../sbcl/swank/contrib/swank-package-fu.lisp")),
    ("contrib/swank-presentations.lisp", include_str!("../../sbcl/swank/contrib/swank-presentations.lisp")),
    ("contrib/swank-quicklisp.lisp", include_str!("../../sbcl/swank/contrib/swank-quicklisp.lisp")),
    ("contrib/swank-repl.lisp", include_str!("../../sbcl/swank/contrib/swank-repl.lisp")),
    ("contrib/swank-sbcl-exts.lisp", include_str!("../../sbcl/swank/contrib/swank-sbcl-exts.lisp")),
    ("contrib/swank-trace-dialog.lisp", include_str!("../../sbcl/swank/contrib/swank-trace-dialog.lisp")),
    ("contrib/swank-util.lisp", include_str!("../../sbcl/swank/contrib/swank-util.lisp")),
    ("packages.lisp", include_str!("../../sbcl/swank/packages.lisp")),
    ("slime.el", include_str!("../../sbcl/swank/slime.el")),
    ("swank-loader.lisp", include_str!("../../sbcl/swank/swank-loader.lisp")),
    ("swank.lisp", include_str!("../../sbcl/swank/swank.lisp")),
    ("swank/backend.lisp", include_str!("../../sbcl/swank/swank/backend.lisp")),
    ("swank/gray.lisp", include_str!("../../sbcl/swank/swank/gray.lisp")),
    ("swank/match.lisp", include_str!("../../sbcl/swank/swank/match.lisp")),
    ("swank/rpc.lisp", include_str!("../../sbcl/swank/swank/rpc.lisp")),
    ("swank/sbcl.lisp", include_str!("../../sbcl/swank/swank/sbcl.lisp")),
    ("swank/source-file-cache.lisp", include_str!("../../sbcl/swank/swank/source-file-cache.lisp")),
    ("swank/source-path-parser.lisp", include_str!("../../sbcl/swank/swank/source-path-parser.lisp")),
];

/// Where this user's copy lives: `$XDG_CACHE_HOME/edit/swank-VERSION`, else
/// `~/.cache/edit/swank-VERSION`.
fn cache_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("edit").join(format!("swank-{SWANK_VERSION}"))
}

/// Swank's sources and where its compiled files go: (sources, compiled).
/// The sources are the tree's while the tree is there; else the copies
/// compiled in, written under the cache -- a file only when it differs,
/// since a newer source makes swank-loader compile everything again.
pub fn swank_home() -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    let cache = cache_dir();
    let tree = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("sbcl").join("swank");
    let src = if tree.join("swank-loader.lisp").exists() {
        tree
    } else {
        let src = cache.join("src");
        write_copy(&src)?;
        src
    };
    let fasl = cache.join("fasl");
    std::fs::create_dir_all(&fasl).map_err(|e| format!("{}: {e}", fasl.display()))?;
    Ok((src, fasl))
}

/// The arguments that start SBCL with the vendored Swank (`swank_dir`),
/// compiled files under `fasl_dir`, listening on `{port}`. `userinit`:
/// load `~/.sbclrc` (sbcl-plan D1). `before`: forms evaluated once Swank
/// is loaded and before it listens, so nothing can ask before they are
/// done. `after`: once it listens; the last keeps the main thread (the
/// job loop, so a send can reach it: sbcl-plan, "The main thread").
pub fn sbcl_args(swank_dir: &str, fasl_dir: &str, userinit: bool, contribs: &[&str], before: &[String], after: &[String]) -> Vec<String> {
    // --disable-debugger: an init file that breaks exits, rather than
    // waiting at a prompt nobody sees. Swank's own threads bind a debugger
    // hook of their own (W0), so a break in a request still reaches the
    // editor.
    let mut a: Vec<String> = vec!["--noinform".into(), "--disable-debugger".into()];
    if !userinit {
        a.push("--no-userinit".into());
    }
    let loader = std::path::Path::new(swank_dir).join("swank-loader.lisp");
    let fasl = if fasl_dir.ends_with('/') { fasl_dir.to_string() } else { format!("{fasl_dir}/") };
    a.extend([
        "--load".into(),
        loader.to_string_lossy().into_owned(),
        "--eval".into(),
        format!("(setf swank-loader:*fasl-directory* {})", lisp_string(&fasl)),
        "--eval".into(),
        "(swank-loader:init :setup nil)".into(),
        "--eval".into(),
        format!("(swank:swank-require '({}))", contribs.join(" ")),
    ]);
    for form in before {
        a.push("--eval".into());
        a.push(form.clone());
    }
    a.push("--eval".into());
    a.push("(swank:create-server :port {port} :dont-close t)".into());
    for form in after {
        a.push("--eval".into());
        a.push(form.clone());
    }
    a
}

/// Write the compiled-in copy of Swank under `dir`, each file only when
/// it differs.
fn write_copy(dir: &std::path::Path) -> Result<(), String> {
    for (rel, text) in SWANK_FILES {
        let path = dir.join(rel);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(*text) {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
            }
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sx(text: &str) -> Sx {
        read(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    fn l(xs: Vec<Sx>) -> Sx {
        Sx::List(xs)
    }

    fn kw(k: &str) -> Sx {
        Sx::Kw(k.into())
    }

    fn s(t: &str) -> Sx {
        Sx::Str(t.into())
    }

    #[test]
    fn swank_reads_what_swank_prints() {
        assert_eq!(sx("(:return (:ok nil) 4)"), l(vec![kw("return"), l(vec![kw("ok"), Sx::Nil]), Sx::Int(4)]));
        assert_eq!(sx("(:write-string \"hi\n\" nil 12291)"), l(vec![kw("write-string"), s("hi\n"), Sx::Nil, Sx::Int(12291)]));
        assert_eq!(sx(r#"(:ok "=> \"two\" \\ ")"#), l(vec![kw("ok"), s("=> \"two\" \\ ")]));
        assert_eq!(sx("(:compilation-result nil t 8.510000188834965e-4 nil nil)").as_list()[3], Sx::Float(8.510000188834965e-4));
        assert_eq!(sx("1.5d0"), Sx::Float(1.5));
        assert_eq!(sx("-3"), Sx::Int(-3));
        assert_eq!(sx("123456789012345678901234567890"), Sx::Big("123456789012345678901234567890".into()));
        assert_eq!(sx("swank::%cursor-marker%"), Sx::Sym("swank::%cursor-marker%".into()));
        assert_eq!(sx("1+"), Sx::Sym("1+".into()));
        assert_eq!(sx("|Mixed Case|"), Sx::Sym("Mixed Case".into()));
        assert_eq!(sx("(a . b)"), Sx::Dotted(vec![Sx::Sym("a".into())], Box::new(Sx::Sym("b".into()))));
        assert_eq!(sx("(a . (b c))"), l(vec![Sx::Sym("a".into()), Sx::Sym("b".into()), Sx::Sym("c".into())]));
        assert_eq!(sx("(cl:debug . 3)"), Sx::Dotted(vec![Sx::Sym("cl:debug".into())], Box::new(Sx::Int(3))));
        assert_eq!(sx("'x"), l(vec![Sx::Sym("quote".into()), Sx::Sym("x".into())]));
        assert_eq!(sx("(#\\a #\\Space #\\()"), l(vec![s("a"), s(" "), s("(")]));
        assert_eq!(sx("()"), Sx::Nil);
        assert_eq!(sx("T"), Sx::T);
        // A :debug event as W0 recorded it, cut short.
        let d = sx(r#"(:debug 12291 1 ("The function COMMON-LISP-USER::UNDEFINED-FN-ZZ is undefined." "   [Condition of type UNDEFINED-FUNCTION]" nil) (("CONTINUE" "Retry calling UNDEFINED-FN-ZZ.") ("*ABORT" "Return to SLIME's top level.")) ((0 "(\"undefined function\" 42)") (1 "(ZZ-LEAF 42)" (:restartable t))) (37))"#);
        assert_eq!(d.as_list().len(), 7);
        assert_eq!(d.as_list()[6], l(vec![Sx::Int(37)]));
        for bad in ["(", ")", "\"open", "(a . b c)", "(1) 2"] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    /// Random data printed as Swank prints it reads back as itself.
    #[test]
    fn printed_data_reads_back() {
        fn print(x: &Sx) -> String {
            match x {
                Sx::Nil => "nil".into(),
                Sx::T => "t".into(),
                Sx::Int(n) => n.to_string(),
                Sx::Big(b) => b.clone(),
                Sx::Float(f) => format!("{f:?}"),
                Sx::Str(s) => lisp_string(s),
                Sx::Kw(k) => format!(":{k}"),
                Sx::Sym(s) => s.clone(),
                Sx::List(xs) => format!("({})", xs.iter().map(print).collect::<Vec<_>>().join(" ")),
                Sx::Dotted(xs, t) => format!("({} . {})", xs.iter().map(print).collect::<Vec<_>>().join(" "), print(t)),
            }
        }
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        fn arb(next: &mut dyn FnMut() -> u64, depth: u32) -> Sx {
            match next() % if depth > 3 { 7 } else { 9 } {
                0 => Sx::Nil,
                1 => Sx::T,
                2 => Sx::Int((next() as i64) >> (next() % 60)),
                3 => Sx::Float((next() % 100_000) as f64 / 64.0),
                4 => Sx::Str((0..next() % 6).map(|_| ['a', '"', '\\', ' ', '\n', 'é', '('][(next() % 7) as usize]).collect()),
                5 => Sx::Kw(["ok", "abort", "repl-result", "write-string"][(next() % 4) as usize].into()),
                6 => Sx::Sym(["swank:foo", "car", "swank::%cursor-marker%", "1+"][(next() % 4) as usize].into()),
                7 => Sx::List((0..1 + next() % 4).map(|_| arb(next, depth + 1)).collect()),
                _ => Sx::Dotted((0..1 + next() % 3).map(|_| arb(next, depth + 1)).collect(), Box::new(Sx::Int(7))),
            }
        }
        for _ in 0..2000 {
            let x = arb(&mut next, 0);
            assert_eq!(read(&print(&x)).as_ref(), Ok(&x), "{}", print(&x));
        }
    }

    /// Every file of the vendored Swank is compiled in, as it is on disk.
    #[test]
    fn every_swank_file_is_compiled_in() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("sbcl/swank");
        let mut on_disk = Vec::new();
        let mut dirs = vec![root.clone()];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "lisp") || p.file_name().is_some_and(|n| n == "slime.el") {
                    on_disk.push(p.strip_prefix(&root).unwrap().to_string_lossy().into_owned());
                }
            }
        }
        on_disk.sort();
        let mut compiled: Vec<String> = SWANK_FILES.iter().map(|(r, _)| r.to_string()).collect();
        compiled.sort();
        assert_eq!(on_disk, compiled, "a file of edit/sbcl/swank is not in SWANK_FILES, or the other way");
        for (rel, text) in SWANK_FILES {
            assert_eq!(std::fs::read_to_string(root.join(rel)).unwrap(), *text, "{rel}");
        }
        assert!(text_has_version(SWANK_FILES.iter().find(|(r, _)| *r == "slime.el").unwrap().1));
    }

    fn text_has_version(slime_el: &str) -> bool {
        slime_el.lines().any(|l| l == format!(";; Version: {SWANK_VERSION}"))
    }

    #[test]
    fn to_val_keeps_shape() {
        assert_eq!(sx("(:ok nil)").to_val(), Val::List(vec![Val::Keyword("ok".into()), Val::Null]));
        assert_eq!(sx("(a . 1)").to_val(), Val::Pair(Box::new(Val::Sym("a".into())), Box::new(Val::Int(1))));
        assert_eq!(sx("t").to_val(), Val::Bool(true));
    }
}

/// W1's exit criterion: the probe's cases against a real SBCL running the
/// vendored Swank. Skipped, saying so, without `sbcl` on the PATH.
#[cfg(test)]
mod sbcl_tests {
    use super::*;

    fn sbcl_on_path() -> bool {
        std::process::Command::new("sbcl").arg("--version").output().is_ok_and(|o| o.status.success())
    }

    fn swank_dir() -> String {
        concat!(env!("CARGO_MANIFEST_DIR"), "/sbcl/swank").to_string()
    }

    /// Compiled files shared by every test run, so only the first compiles.
    fn fasl_dir() -> String {
        std::env::temp_dir().join("edit-swank-test-fasl").to_string_lossy().into_owned()
    }

    fn start_swank() -> u32 {
        let args = sbcl_args(&swank_dir(), &fasl_dir(), false, &["swank-repl", "swank-arglists", "swank-fuzzy", "swank-fancy-inspector"], &[], &["(loop (sleep 60))".into()]);
        let log = std::env::temp_dir().join(format!("edit-swank-test-{}.log", std::process::id()));
        start("sbcl", &args, None, log.to_str(), Duration::from_secs(120)).expect("Swank listens")
    }

    thread_local! {
        /// Messages polled but not yet looked at: a poll can bring several.
        static BACKLOG: RefCell<VecDeque<(u32, Sx)>> = const { RefCell::new(VecDeque::new()) };
    }

    /// Wait for a message matching `pred` on connection `id`, keeping every
    /// message seen (for the assertion that follows).
    fn until(id: u32, seen: &mut Vec<Sx>, what: &str, pred: impl Fn(&Sx) -> bool) -> Sx {
        let t0 = Instant::now();
        loop {
            BACKLOG.with(|b| b.borrow_mut().extend(poll()));
            while let Some((c, m)) = BACKLOG.with(|b| b.borrow_mut().pop_front()) {
                if c == id {
                    seen.push(m.clone());
                    if pred(&m) {
                        return m;
                    }
                }
            }
            assert!(t0.elapsed() < Duration::from_secs(20), "no {what}; saw {seen:#?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Whatever has come on `id` and not been looked at.
    fn drain_seen(id: u32) -> Vec<Sx> {
        BACKLOG.with(|b| b.borrow_mut().extend(poll()));
        BACKLOG.with(|b| b.borrow_mut().drain(..).filter(|(c, _)| *c == id).map(|(_, m)| m).collect())
    }

    fn head(m: &Sx) -> &str {
        m.as_list().first().and_then(Sx::kw).unwrap_or("")
    }

    fn returns(m: &Sx, rid: u64) -> bool {
        head(m) == "return" && m.as_list().get(2).and_then(Sx::int) == Some(rid as i64)
    }

    fn ok(x: Sx) -> Sx {
        match x.as_list() {
            [Sx::Kw(k), v] if k == "ok" => v.clone(),
            _ => panic!("not (:ok …): {x:?}"),
        }
    }

    fn strings(seen: &[Sx], kind: Option<&str>) -> String {
        seen.iter()
            .filter(|m| head(m) == "write-string")
            .filter(|m| match kind {
                Some(k) => m.as_list().get(2).and_then(Sx::kw) == Some(k),
                None => m.as_list().get(2) != Some(&Sx::Kw("repl-result".into())),
            })
            .filter_map(|m| match m.as_list().get(1) {
                Some(Sx::Str(s)) => Some(s.as_str()),
                _ => None,
            })
            .collect()
    }

    const CL: &str = "COMMON-LISP-USER";

    #[test]
    fn swank_answers_as_w0_measured() {
        if !sbcl_on_path() {
            eprintln!("skipped: no sbcl on the PATH");
            return;
        }
        let id = start_swank();
        let info = ok(ask(id, "(swank:connection-info)", CL, Duration::from_secs(10)).unwrap());
        let version = info.as_list().windows(2).find(|w| w[0] == Sx::Kw("version".into())).map(|w| w[1].clone());
        assert_eq!(version, Some(Sx::Str("2.32".into())), "{info:?}");
        assert_eq!(ok(ask(id, "(swank-repl:create-repl nil)", CL, Duration::from_secs(10)).unwrap()), Sx::List(vec![Sx::Str(CL.into()), Sx::Str("CL-USER".into())]));

        // The REPL's line: output, then each value, then (:ok nil).
        let mut seen = Vec::new();
        let rid = rex(id, r#"(swank-repl:listener-eval "(progn (format t \"hi~%\") (values 1 \"two\"))")"#, CL, ":repl-thread").unwrap();
        until(id, &mut seen, "the REPL's answer", |m| returns(m, rid));
        assert_eq!(strings(&seen, None), "hi\n");
        assert_eq!(strings(&seen, Some("repl-result")), "1\n\"two\"\n");

        // A send's value (W0: interactive-eval takes three arguments).
        let v = ok(ask(id, r#"(swank:interactive-eval "(values 1 2)" 10 80)"#, CL, Duration::from_secs(10)).unwrap());
        assert_eq!(v, Sx::Str("=> 1, 2".into()));

        // A question answers while the REPL thread is busy.
        let mut seen = Vec::new();
        let busy = rex(id, r#"(swank-repl:listener-eval "(sleep 1.5)")"#, CL, ":repl-thread").unwrap();
        let t0 = Instant::now();
        let arg = ok(ask(id, r#"(swank:operator-arglist "mapcar" "COMMON-LISP-USER")"#, CL, Duration::from_secs(5)).unwrap());
        assert_eq!(arg, Sx::Str("(mapcar FUNCTION LIST &REST MORE-LISTS)".into()));
        assert!(t0.elapsed() < Duration::from_secs(1), "asked behind the sleep: {:?}", t0.elapsed());
        until(id, &mut seen, "the sleep's answer", |m| returns(m, busy));

        // An error is a break; the REPL is inside it; abort comes out.
        let mut seen = Vec::new();
        let rid = rex(id, r#"(swank-repl:listener-eval "(car 5)")"#, CL, ":repl-thread").unwrap();
        let debug = until(id, &mut seen, "the break", |m| head(m) == "debug");
        let thread = debug.as_list()[1].thread_text().unwrap();
        assert_eq!(debug.as_list()[2], Sx::Int(1));
        assert!(format!("{:?}", debug.as_list()[3]).contains("is not of type"), "{debug:?}");
        until(id, &mut seen, "the activation", |m| head(m) == "debug-activate");
        // A restart at a level that is not the break's is ignored.
        let stale = ask(id, "(swank:invoke-nth-restart-for-emacs 7 0)", CL, Duration::from_secs(5));
        assert!(stale.is_ok(), "{stale:?}");
        let abort = rex(id, "(swank:sldb-abort)", CL, &thread).unwrap();
        until(id, &mut seen, "the abort's answer", |m| returns(m, abort));
        let back = until(id, &mut seen, "the send's answer", |m| returns(m, rid));
        assert_eq!(head(&back.as_list()[1].clone()), "abort", "{back:?}");
        assert!(seen.iter().any(|m| head(m) == "debug-return"), "{seen:?}");

        // (read-line) asks the editor for a line.
        let mut seen = Vec::new();
        let rid = rex(id, r#"(swank-repl:listener-eval "(read-line)")"#, CL, ":repl-thread").unwrap();
        let rs = until(id, &mut seen, "the prompt for a line", |m| head(m) == "read-string");
        let (t, tag) = (rs.as_list()[1].thread_text().unwrap(), rs.as_list()[2].int().unwrap());
        send_raw(id, &format!("(:emacs-return-string {t} {tag} \"typed\n\")")).unwrap();
        until(id, &mut seen, "the answer", |m| returns(m, rid));
        assert!(strings(&seen, Some("repl-result")).starts_with("\"typed\""), "{seen:?}");

        // A runaway, interrupted, is a break with CONTINUE; out to the top.
        let mut seen = Vec::new();
        let rid = rex(id, r#"(swank-repl:listener-eval "(loop)")"#, CL, ":repl-thread").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        send_raw(id, "(:emacs-interrupt :repl-thread)").unwrap();
        let debug = until(id, &mut seen, "the interrupt's break", |m| head(m) == "debug");
        assert!(format!("{:?}", debug.as_list()[4]).contains("CONTINUE"), "{debug:?}");
        let thread = debug.as_list()[1].thread_text().unwrap();
        rex(id, "(swank:throw-to-toplevel)", CL, &thread).unwrap();
        until(id, &mut seen, "the runaway's answer", |m| returns(m, rid));

        // A flood of output, acknowledged as the editor reads it, then
        // interrupted: the interrupt gets through.
        let mut seen = Vec::new();
        let rid = rex(id, r#"(swank-repl:listener-eval "(loop (print 1) (finish-output))")"#, CL, ":repl-thread").unwrap();
        until(id, &mut seen, "some output", |m| head(m) == "write-string");
        std::thread::sleep(Duration::from_millis(300));
        send_raw(id, "(:emacs-interrupt :repl-thread)").unwrap();
        let debug = until(id, &mut seen, "the flood's break", |m| head(m) == "debug");
        let thread = debug.as_list()[1].thread_text().unwrap();
        rex(id, "(swank:throw-to-toplevel)", CL, &thread).unwrap();
        until(id, &mut seen, "the flood's answer", |m| returns(m, rid));

        // A question that breaks is aborted by the client: the shell sees
        // no break, and the ask answers (:abort …).
        let mut seen = Vec::new();
        let a = ask(id, r#"(swank:interactive-eval "(car 6)" 10 80)"#, CL, Duration::from_secs(10)).unwrap();
        assert_eq!(a.as_list().first(), Some(&Sx::Kw("abort".into())), "{a:?}");
        std::thread::sleep(Duration::from_millis(200));
        seen.extend(drain_seen(id));
        assert!(!seen.iter().any(|m| head(m).starts_with("debug")), "a question's break reached the shell: {seen:?}");

        // A second client on the same image sees what the first defined.
        ok(ask(id, r#"(swank:interactive-eval "(defun zz-shared () 42)" 10 80)"#, CL, Duration::from_secs(10)).unwrap());
        let addr = with_conn(id, |c| Ok(c.addr.clone())).unwrap();
        let second = connect(&addr, None).unwrap();
        assert_eq!(ok(ask(second, r#"(swank:interactive-eval "(zz-shared)" 10 80)"#, CL, Duration::from_secs(10)).unwrap()), Sx::Str("=> 42 (6 bits, #x2A, #o52, #b101010)".into()));
        close(second);
        close(id);
    }

    /// W2's exit criterion: SBCL started from the compiled-in copy written
    /// out (as a binary whose tree is gone starts it), with serve.lisp
    /// loaded beside Swank as a library and the main thread in its job
    /// loop; a second start, compiled files in place, is quick.
    #[test]
    fn swank_starts_from_the_copy_compiled_in() {
        if !sbcl_on_path() {
            eprintln!("skipped: no sbcl on the PATH");
            return;
        }
        let root = std::env::temp_dir().join(format!("edit-swank-w2-{}", std::process::id()));
        let (src, fasl) = (root.join("src"), root.join("fasl"));
        write_copy(&src).unwrap();
        let serve = concat!(env!("CARGO_MANIFEST_DIR"), "/sbcl/serve.lisp");
        let before = vec![
            "(push :edit-serve-compile-only *features*)".to_string(),
            format!("(load {})", lisp_string(serve)),
            "(setf *features* (remove :edit-serve-compile-only *features*))".to_string(),
        ];
        let after = vec!["(edit-serve::run-main-thread-jobs)".to_string()];
        let args = sbcl_args(&src.to_string_lossy(), &fasl.to_string_lossy(), false, &["swank-repl", "swank-arglists"], &before, &after);
        let mut times = Vec::new();
        for _ in 0..2 {
            let t0 = Instant::now();
            let id = start("sbcl", &args, None, root.join("sbcl.log").to_str(), Duration::from_secs(120)).expect("Swank listens");
            times.push(t0.elapsed());
            let v = ok(ask(id, "(cl:list swank::*swank-wire-protocol-version* (edit-serve:with-main-thread () (cl:eq sb-thread:*current-thread* (sb-thread:main-thread))))", CL, Duration::from_secs(10)).unwrap());
            assert_eq!(v, Sx::List(vec![Sx::Str(SWANK_VERSION.into()), Sx::T]));
            close(id);
        }
        assert!(times[1] < Duration::from_millis(1500), "a second start took {:?}", times[1]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_closed_swank_fails_what_is_out() {
        if !sbcl_on_path() {
            eprintln!("skipped: no sbcl on the PATH");
            return;
        }
        let id = start_swank();
        ok(ask(id, "(swank-repl:create-repl nil)", CL, Duration::from_secs(10)).unwrap());
        let mut seen = Vec::new();
        let rid = rex(id, r#"(swank-repl:listener-eval "(sleep 30)")"#, CL, ":repl-thread").unwrap();
        // The image exits under it.
        let _ = ask(id, r#"(swank:interactive-eval "(sb-ext:exit :abort t)" 10 80)"#, CL, Duration::from_millis(500));
        let back = until(id, &mut seen, "the failed send", |m| returns(m, rid));
        assert_eq!(head(&back.as_list()[1].clone()), "abort");
        until(id, &mut seen, "the close", |m| head(m) == "closed");
        assert_eq!(pending(id), 0);
        assert!(ask(id, "(swank:connection-info)", CL, Duration::from_secs(1)).is_err());
        close(id);
    }
}
