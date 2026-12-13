//! **The suggester: a `claude` of its own, asked what comes next**
//! (docs/suggest-plan.md, G3). The shell (`edit/scm/28-suggest.scm`) hands
//! over a prompt each time the user types where a suggestion may show; this
//! waits out the pause, asks, and queues the answer for [`poll`].
//!
//! It shares the agent's login and nothing else of [`crate::agent`]: no
//! conversation, no tools, no leave to ask, and no part of its state — a
//! request here cannot end the agent's turn, nor the agent's this one's.
//!
//! What G0 measured decides the shape:
//!
//! - **A process answers ONE request.** A conversation remembers, so the
//!   hundredth suggestion down one process was asked with ninety-nine
//!   buffers before it (113k tokens by the sixtieth) and answered worse.
//! - **A spare is kept started.** A process left idle answers its first
//!   request as fast as a warm one (0.5 s to the first token against 0.9),
//!   so the next request's process is started as this one's is used, and
//!   the start-up is paid while nobody is waiting.
//! - **A request out of date is dropped by killing its process** — there
//!   is nothing in it to keep.
//! - **The pause is here**, because the shell has no clock: a request waits
//!   `delay` before it is sent, and is sent only if no newer one was made.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How the suggester's `claude` is run. The shell says (28-suggest); none
/// of it is the agent's profile.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    /// The program, or the `claude` the agent would find.
    pub bin: Option<PathBuf>,
    pub model: String,
    /// Arguments after the fixed ones: `--thinking disabled`, which is what
    /// makes the model answer in time.
    pub args: Vec<String>,
    /// The whole system prompt, REPLACING Claude Code's.
    pub system: String,
    /// The pause before a request is sent, in ms.
    pub delay: u64,
    /// How many lines of an answer are read before it is stopped; 0 for
    /// all of it. A model asked for five lines sometimes writes
    /// twenty-five, and the wait is as long as the answer.
    pub stop: usize,
}

impl Profile {
    /// From the flat `KEY VALUE …` list the shell hands over, as the
    /// agent's is: `bin`, `model`, `system`, `delay`, and `arg` once for
    /// each further argument. An unknown key is an error.
    pub fn from_pairs(pairs: &[String]) -> Result<Profile, String> {
        if !pairs.len().is_multiple_of(2) {
            return Err("a suggest profile is KEY VALUE pairs: one key has no value".into());
        }
        let mut p = Profile::default();
        for kv in pairs.chunks(2) {
            let value = kv[1].clone();
            match kv[0].trim_start_matches(':') {
                "bin" => p.bin = Some(value.into()),
                "model" => p.model = value,
                "system" => p.system = value,
                "delay" => p.delay = value.parse::<f64>().map_err(|_| format!("suggest: delay is not a number: {value}"))?.max(0.0) as u64,
                "stop" => p.stop = value.parse::<f64>().map_err(|_| format!("suggest: stop is not a number: {value}"))?.max(0.0) as usize,
                "arg" => p.args.push(value),
                key => return Err(format!("unknown suggest profile key: {key}")),
            }
        }
        Ok(p)
    }

    /// What a process is started with — and so what makes a spare started
    /// for one profile no use to another.
    fn argv(&self) -> Result<Vec<String>, String> {
        // By file, as the agent's is. Named by what it says: a process reads
        // it once, at its start, so a changed prompt must be a changed
        // argument or a spare started with the old one would pass as current.
        let said = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.system.hash(&mut h);
            h.finish()
        };
        let system = std::env::temp_dir().join(format!("edit-suggest-system-{}-{said:016x}.md", std::process::id()));
        std::fs::write(&system, &self.system).map_err(|e| format!("writing the suggest prompt to {}: {e}", system.display()))?;
        // The answer as it is written (`--include-partial-messages`), so one
        // that runs on can be stopped.
        let mut a: Vec<String> =
            ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages", "--model"].map(String::from).into();
        a.push(self.model.clone());
        // No settings, so no hook or plugin runs; no MCP server, no tool, no
        // skill; nothing kept of the conversation.
        a.extend(["--setting-sources", "", "--strict-mcp-config", "--tools", "", "--disable-slash-commands", "--no-session-persistence", "--system-prompt-file"].map(String::from));
        a.push(system.to_string_lossy().into_owned());
        a.extend(self.args.iter().cloned());
        Ok(a)
    }
}

/// What came of a request, by the id [`request`] gave it.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// The text to insert. `ms` is from the request being sent to its
    /// answer being whole; `thinking` the tokens the model thought with,
    /// which is what a slow answer is made of. `stopped`: it ran past the
    /// profile's `stop` lines and was ended there — the text is those
    /// lines, and nothing is known of its thinking.
    Text { id: u64, text: String, ms: u64, thinking: u64, stopped: bool },
    /// It could not be asked, or the CLI refused: no `claude`, a model the
    /// login does not offer, a process that died.
    Error { id: u64, text: String },
}

struct Proc {
    child: Arc<Mutex<Child>>,
    stdin: ChildStdin,
    stdout: ChildStdout,
    stderr: Arc<Mutex<String>>,
    /// What it was started with.
    argv: Vec<String>,
    bin: PathBuf,
}

#[derive(Default)]
struct State {
    /// The id of the request made last: an older one is out of date.
    latest: u64,
    /// A process started and not yet asked anything.
    spare: Option<Proc>,
    /// The request being answered, and its process.
    answering: Option<(u64, Arc<Mutex<Child>>)>,
    answers: Vec<Answer>,
}

thread_local! {
    /// One suggester for each thread that asks — the UI thread, in a host;
    /// in the tests, each test's own.
    static SHARED: Arc<Mutex<State>> = Arc::new(Mutex::new(State::default()));
}

fn shared() -> Arc<Mutex<State>> {
    SHARED.with(Arc::clone)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn end(child: &Arc<Mutex<Child>>) {
    let mut c = lock(child);
    let _ = c.kill();
    let _ = c.wait();
}

fn start(profile: &Profile) -> Result<Proc, String> {
    let bin = crate::agent::claude_bin(&crate::agent::Profile { bin: profile.bin.clone(), ..Default::default() })
        .ok_or("no `claude` on PATH — install Claude Code and log in; suggestions run on your subscription")?;
    let argv = profile.argv()?;
    // A directory of its own, so no project's CLAUDE.md is read.
    let cwd = std::env::temp_dir().join("edit-suggest");
    std::fs::create_dir_all(&cwd).map_err(|e| format!("making {}: {e}", cwd.display()))?;
    let mut cmd = Command::new(&bin);
    cmd.args(&argv).current_dir(&cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    crate::agent::subscription_only(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("starting {}: {e}", bin.display()))?;
    let (stdin, stdout) = (child.stdin.take().expect("piped"), child.stdout.take().expect("piped"));
    // Drained, or a process that says much on stderr stops when the pipe is
    // full; kept, for what to say when it dies.
    let stderr = Arc::new(Mutex::new(String::new()));
    let (err, kept) = (child.stderr.take().expect("piped"), stderr.clone());
    std::thread::spawn(move || {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            let mut k = lock(&kept);
            if k.len() < 2000 {
                k.push_str(&line);
                k.push('\n');
            }
        }
    });
    Ok(Proc { child: Arc::new(Mutex::new(child)), stdin, stdout, stderr, argv, bin })
}

/// A spare for PROFILE: the one waiting if it was started for the same
/// thing, else a new one in its place.
fn spare_for(state: &mut State, profile: &Profile) -> Result<(), String> {
    let wanted = profile.argv()?;
    let bin = crate::agent::claude_bin(&crate::agent::Profile { bin: profile.bin.clone(), ..Default::default() });
    if state.spare.as_ref().is_some_and(|p| p.argv == wanted && Some(&p.bin) == bin.as_ref()) {
        return Ok(());
    }
    if let Some(old) = state.spare.take() {
        end(&old.child);
    }
    state.spare = Some(start(profile)?);
    Ok(())
}

/// Ask what comes next: PROMPT, to the `claude` PROFILE describes, once
/// `profile.delay` has passed with no newer request. Returns at once — the
/// caller is the UI thread — with the request's id; its answer arrives
/// through [`poll`], and the host is woken for it. A request already
/// waiting or being answered is out of date from now and will not answer.
/// Fails when no process can be started.
pub fn request(prompt: String, profile: Profile) -> Result<u64, String> {
    let shared = shared();
    let id = {
        let mut s = lock(&shared);
        s.latest += 1;
        if let Some((_, child)) = s.answering.take() {
            end(&child);
        }
        // Started now, so its start-up overlaps the pause.
        spare_for(&mut s, &profile)?;
        s.latest
    };
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(profile.delay));
        let answer = ask(&shared, id, &prompt, &profile);
        let mut s = lock(&shared);
        if s.answering.as_ref().is_some_and(|(of, _)| *of == id) {
            s.answering = None;
        }
        if let (Some(a), true) = (answer, s.latest == id) {
            s.answers.push(a);
            drop(s);
            crate::wake::wake();
        }
    });
    Ok(id)
}

/// Send request ID and read its answer. None when it was out of date
/// before it was sent.
fn ask(shared: &Arc<Mutex<State>>, id: u64, prompt: &str, profile: &Profile) -> Option<Answer> {
    let error = |text: String| Some(Answer::Error { id, text });
    let mut proc = {
        let mut s = lock(shared);
        if s.latest != id {
            return None;
        }
        if let Err(e) = spare_for(&mut s, profile) {
            return error(e);
        }
        let proc = s.spare.take().expect("just made");
        s.answering = Some((id, proc.child.clone()));
        // The next request's process, started while this one answers.
        let _ = spare_for(&mut s, profile);
        proc
    };
    let began = Instant::now();
    let line = serde_json::json!({"type": "user", "message": {"role": "user", "content": prompt}}).to_string();
    let sent = writeln!(proc.stdin, "{line}").and_then(|_| proc.stdin.flush());
    let mut answer = None;
    if sent.is_ok() {
        let mut written = String::new();
        for line in BufReader::new(&mut proc.stdout).lines().map_while(Result::ok) {
            let Ok(ev) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
            // A piece of the answer: once it has run to the lines it may,
            // it is ended there, and the process with it (below).
            if ev["type"].as_str() == Some("stream_event") {
                if let Some(piece) = ev["event"]["delta"]["text"].as_str().filter(|_| ev["event"]["delta"]["type"].as_str() == Some("text_delta")) {
                    written.push_str(piece);
                    if let Some(cut) = stop_at(&written, profile.stop) {
                        written.truncate(cut);
                        answer = Some(Answer::Text { id, text: written, ms: began.elapsed().as_millis() as u64, thinking: 0, stopped: true });
                        break;
                    }
                }
                continue;
            }
            if ev["type"].as_str() != Some("result") {
                continue;
            }
            let text = ev["result"].as_str().unwrap_or_default().to_string();
            // The CLI says a model it cannot run in a result like any other.
            answer = if ev["is_error"].as_bool() == Some(true) || text.contains("It may not exist or you may not have access to it") {
                error(if text.is_empty() { "claude ended the request with an error".into() } else { text })
            } else {
                Some(Answer::Text {
                    id,
                    text,
                    ms: began.elapsed().as_millis() as u64,
                    thinking: ev["usage"]["output_tokens_details"]["thinking_tokens"].as_u64().unwrap_or(0),
                    stopped: false,
                })
            };
            break;
        }
    }
    // One request each: it is done with, answered or not.
    drop(proc.stdin);
    end(&proc.child);
    if answer.is_none() && lock(shared).latest == id {
        let said = lock(&proc.stderr).trim().to_string();
        return error(if said.is_empty() { "claude ended without an answer".into() } else { said });
    }
    answer
}

/// Where to end WRITTEN, an answer so far, because it has run to STOP
/// lines: the end of its STOP-th line, once the next has begun. Blank lines
/// it starts with are not counted — an answer at a line's end starts with
/// the newline — nor is a fence's first line. None while it has not, or
/// with no stop set.
fn stop_at(written: &str, stop: usize) -> Option<usize> {
    if stop == 0 {
        return None;
    }
    let mut from = written.len() - written.trim_start().len();
    if written[from..].starts_with("```") {
        from += written[from..].find('\n')? + 1;
    }
    written[from..].match_indices('\n').nth(stop - 1).map(|(i, _)| from + i)
}

/// The request last made is out of date: it will not be sent, or its
/// process is ended. True when there was one waiting or being answered.
pub fn cancel() -> bool {
    let shared = shared();
    let mut s = lock(&shared);
    s.latest += 1;
    match s.answering.take() {
        Some((_, child)) => {
            end(&child);
            true
        }
        None => false,
    }
}

/// Stop: nothing waits, nothing answers, and no process is kept. What the
/// mode going off asks, and a host on its way out.
pub fn stop() {
    cancel();
    let shared = shared();
    let spare = lock(&shared).spare.take();
    if let Some(p) = spare {
        end(&p.child);
    }
}

/// Every answer since the last call, oldest first.
pub fn poll() -> Vec<Answer> {
    lock(&shared()).answers.drain(..).collect()
}

/// How many processes are held: a spare, and one answering.
pub fn processes() -> usize {
    let shared = shared();
    let s = lock(&shared);
    s.spare.is_some() as usize + s.answering.is_some() as usize
}

// ── Shaping an answer (G4) ──────────────────────────────────────────────────
// A model's answer is text for a chat, and what goes into the buffer has to
// be code that fits where the cursor is. [`shape`] is everything done to
// one between the two: nothing is added that the model did not write but
// one blank, and what cannot be made to fit is not shown.

/// What of TEXT is bracket structure: each bracket outside strings,
/// comments and characters (and, in Common Lisp, `|…|` symbols), with its
/// offset — and where a string, a block comment or such a symbol starts
/// that never ends.
struct Brackets {
    found: Vec<(usize, char)>,
    unended: Option<usize>,
}

fn brackets(text: &str, lisp: bool) -> Brackets {
    let b = text.as_bytes();
    let (mut found, mut unended, mut i) = (Vec::new(), None, 0);
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' | b')' | b']' | b'}' => found.push((i, b[i] as char)),
            b';' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                if i >= b.len() {
                    unended = Some(start);
                }
            }
            // A block comment, which nests.
            b'#' if b.get(i + 1) == Some(&b'|') => {
                let (start, mut deep) = (i, 1);
                i += 2;
                while i < b.len() && deep > 0 {
                    match (b[i], b.get(i + 1)) {
                        (b'#', Some(b'|')) => (deep, i) = (deep + 1, i + 2),
                        (b'|', Some(b'#')) => (deep, i) = (deep - 1, i + 2),
                        _ => i += 1,
                    }
                }
                if deep > 0 {
                    unended = Some(start);
                }
                continue;
            }
            // Common Lisp's `|a (b|` is one symbol, brackets and all.
            b'|' if lisp => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'|' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                if i >= b.len() {
                    unended = Some(start);
                }
            }
            // `#\(` is a character, and so is `#\space`: the one after the
            // backslash is never a bracket.
            b'#' if b.get(i + 1) == Some(&b'\\') => i += 2,
            _ => {}
        }
        i += 1;
    }
    Brackets { found, unended }
}

/// How many brackets TEXT leaves open.
fn left_open(text: &str, lisp: bool) -> usize {
    let mut depth = 0usize;
    for (_, c) in brackets(text, lisp).found {
        match c {
            '(' | '[' | '{' => depth += 1,
            _ => depth = depth.saturating_sub(1),
        }
    }
    depth
}

/// The top-level form the cursor is in, as far as the text either side of
/// the cursor shows it: BEFORE from the last bracket in column 0, and AFTER
/// up to the next one.
pub fn around<'a>(before: &'a str, after: &'a str) -> (&'a str, &'a str) {
    let top = |c: u8| matches!(c, b'(' | b'[');
    let b = before.as_bytes();
    let start = (0..b.len()).rev().find(|&i| top(b[i]) && (i == 0 || b[i - 1] == b'\n')).unwrap_or(0);
    let a = after.as_bytes();
    let end = (1..a.len()).find(|&i| top(a[i]) && a[i - 1] == b'\n').unwrap_or(a.len());
    (&before[start..], &after[..end])
}

/// TEXT without what a chat model wraps code in: a fence's lines, and a
/// backtick at each end — no code both starts and ends with one, and three
/// answers in four to Kevin's first request came so (2026-12-02), which the
/// reader takes for a quasiquote.
fn unwrapped(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').filter(|l| !l.trim().starts_with("```")).collect();
    let bare = lines.join("\n");
    match bare.strip_prefix('`').and_then(|t| t.strip_suffix('`')) {
        Some(inner) => inner.to_string(),
        None => bare,
    }
}

/// What to show of TEXT, a model's answer to be inserted between BEFORE
/// and AFTER in a buffer of language LANG — or "" for nothing.
///
/// In any language, its wrapping goes ([`unwrapped`]). Rust's rules are
/// [`shape_rust`]'s. In a Lisp:
///
/// - **It closes no bracket the buffer already closes.** It may close what
///   the form at the cursor leaves open, less the closers that follow the
///   cursor; at the first closer past that, it ends — and at the one that
///   closes the top-level form, if it wrote that.
/// - **It leaves nothing of its own open.** An answer cut short — a
///   bracket it opened and never closed, a string never ended — is cut
///   back to before that, so what shows is whole forms. Nothing is closed
///   FOR it: a closer the model did not write is code nobody wrote.
/// - **A blank is put before it** where its first character would run on
///   from a closing bracket or a string, or an opening one from a symbol
///   — and, in the Schemes, a keyword from a symbol; in Common Lisp
///   `pkg:name` is one symbol. (A symbol after a symbol is left: it may be
///   the rest of the word.)
/// - **Its lines are indented as the editor indents**, not as the model
///   did ([`indented`]).
pub fn shape(lang: &'static dyn crate::language::Language, before: &str, text: &str, after: &str) -> String {
    let mut text = unwrapped(text);
    match lang.name() {
        "scheme" | "guile" | "lisp" => {}
        "rust" => return shape_rust(lang, before, text, after),
        _ => return if text.trim().is_empty() { String::new() } else { text },
    }
    let lisp = lang.name() == "lisp";
    let (form_before, _) = around(before, after);
    let following = after.chars().take_while(|c| matches!(c, ')' | ']' | '}' | ' ' | '\t')).filter(|c| !c.is_whitespace()).count();
    let may_close = left_open(form_before, lisp).saturating_sub(following);
    // The first closer it has no business with ends it, and so does the
    // closer that ends the form.
    let (mut own, mut closed) = (0usize, 0usize);
    for (at, c) in brackets(&text, lisp).found {
        match c {
            '(' | '[' | '{' => own += 1,
            _ if own > 0 => own -= 1,
            _ if closed < may_close => {
                closed += 1;
                // The top-level form is closed, by the answer itself: what
                // it wrote after that is another form, which nobody asked for.
                if closed == may_close && following == 0 {
                    text.truncate(at + 1);
                    break;
                }
            }
            _ => {
                text.truncate(at);
                break;
            }
        }
    }
    // What it opened and did not close, it does not get to start.
    let scanned = brackets(&text, lisp);
    let mut opened: Vec<usize> = Vec::new();
    for (at, c) in &scanned.found {
        match c {
            '(' | '[' | '{' => opened.push(*at),
            _ => {
                opened.pop();
            }
        }
    }
    if let Some(cut) = opened.first().copied().into_iter().chain(scanned.unended).min() {
        text.truncate(cut);
    }
    let kept = text.trim_end_matches([' ', '\t', '\n']).len();
    text.truncate(kept);
    if text.trim().is_empty() {
        return String::new();
    }
    // A blank where two tokens would otherwise be one, or touch.
    if let (Some(last), Some(first)) = (before.chars().next_back(), text.chars().next()) {
        let after_closed = matches!(last, ')' | ']' | '}' | '"') && !first.is_whitespace() && !matches!(first, ')' | ']' | '}');
        let opens_on_symbol = matches!(first, '(' | '[' | '{' | '"') && !last.is_whitespace() && !matches!(last, '(' | '[' | '{' | '\'' | '`' | ',' | '@' | '#');
        // `add-cuboid:size` reads as one symbol in Scheme; nobody means it.
        // In Common Lisp it is a symbol of a package, and `alexandria` may
        // well be followed by `:when-let` -- which only the running Lisp
        // can tell from `add-ball` followed by `:at`, so the shell decides
        // that before it shapes (27-lisp, lisp-keyword-spacing).
        let keyword_on_symbol = !lisp && first == ':' && !last.is_whitespace() && !matches!(last, '(' | '[' | '{' | ':' | '\'' | '#');
        if after_closed || opens_on_symbol || keyword_on_symbol {
            text.insert(0, ' ');
        }
    }
    indented(lang, before, &text, after)
}

/// What to show of TEXT, an answer unwrapped, in a Rust buffer (G6). The
/// rules are the Lisps' in what they are for and not in what they count,
/// because a Rust buffer is not one form at a time:
///
/// - **It closes no bracket the buffer already closes** — and the buffer's
///   closer is a `}` LINES below the cursor, not beside it, so what is
///   counted is the whole text either side: what is open at the cursor,
///   less the closers below that close it. At the first closer past that
///   it ends; and where it closes everything that was open — the item is
///   done — it ends with that line.
/// - **It leaves nothing of its own open.** One cut short is cut back to
///   the last LINE that ends a statement (a `;`, a `,`, a block's `}`)
///   with every bracket it opened closed: cut at the bracket, as a Lisp
///   is, it would end `if x`. Nothing is closed for it.
/// - **A blank is put before a `{`** that would touch a name, a `)` or a
///   `>`. Nothing else is owed one: `x` and `.len()` are meant to touch.
/// - **Its lines are indented as the editor indents** ([`indented`]).
///
/// Nothing reads the result: the compiler is not in the editor.
fn shape_rust(lang: &'static dyn crate::language::Language, before: &str, mut text: String, after: &str) -> String {
    use crate::language::rust::{Piece, pieces};
    let at = before.len();
    // The answer's pieces, read where it would go: after a `//` its first
    // line is a comment's, and no bracket in it is one.
    let read = |text: &str| {
        let (found, unended) = pieces(&format!("{before}{text}"));
        let from = found.partition_point(|f| f.1 <= at);
        let open = found[..from].iter().fold(0usize, |open, f| match f.2 {
            Piece::Open => open + 1,
            Piece::Close => open.saturating_sub(1),
            _ => open,
        });
        (found[from..].to_vec(), unended, open)
    };
    // The closers after the cursor that close what is open before it.
    let closes_after = {
        let mut deep = 0usize;
        pieces(after).0.iter().filter(|f| match f.2 {
            Piece::Open => { deep += 1; false }
            Piece::Close if deep > 0 => { deep -= 1; false }
            Piece::Close => true,
            _ => false,
        }).count()
    };
    let (found, _, open) = read(&text);
    let may_close = open.saturating_sub(closes_after);
    let (mut own, mut closed) = (0usize, 0usize);
    for &(start, _, piece) in found.iter().filter(|f| f.0 >= at) {
        match piece {
            Piece::Open => own += 1,
            Piece::Close if own > 0 => own -= 1,
            Piece::Close if closed < may_close => {
                closed += 1;
                // Everything that was open is closed, by the answer itself:
                // the item is done, and with the rest of its line (`];`)
                // so is the answer.
                if closed == open {
                    let line = text[start - at..].find('\n').map_or(text.len(), |n| start - at + n);
                    text.truncate(line);
                    break;
                }
            }
            Piece::Close => {
                text.truncate(start - at);
                break;
            }
            _ => {}
        }
    }
    // What it opened and did not close, it does not get to start — nor to
    // leave open a string or a comment, its own or the buffer's.
    let (found, unended, _) = read(&text);
    let mut opened: Vec<usize> = Vec::new();
    for &(start, _, piece) in found.iter().filter(|f| f.0 >= at) {
        match piece {
            Piece::Open => opened.push(start - at),
            Piece::Close => {
                opened.pop();
            }
            _ => {}
        }
    }
    if let Some(cut) = opened.first().copied().into_iter().chain(unended.map(|u| u.saturating_sub(at))).min() {
        // Back to the last line before that which ends a statement, outside
        // every bracket and string of the answer's.
        let whole = text[..cut].rmatch_indices('\n').map(|(n, _)| n).find(|&n| {
            let (mut deep, mut last) = (0usize, None);
            for &(start, end, piece) in found.iter().take_while(|f| f.0 < at + n) {
                if end > at + n {
                    return false;
                }
                match piece {
                    Piece::Open if start >= at => deep += 1,
                    Piece::Close if start >= at => deep = deep.saturating_sub(1),
                    _ => {}
                }
                if piece != Piece::Comment && start >= at {
                    last = Some((start - at, piece));
                }
            }
            deep == 0 && last.is_some_and(|(start, piece)| piece == Piece::End || (piece == Piece::Close && text.as_bytes()[start] == b'}'))
        });
        text.truncate(whole.unwrap_or(0));
    }
    let kept = text.trim_end_matches([' ', '\t', '\n']).len();
    text.truncate(kept);
    if text.trim().is_empty() {
        return String::new();
    }
    // (In a string or a comment the cursor is in, a `{` is text.)
    let in_code = found.first().is_none_or(|f| f.0 >= at || !matches!(f.2, Piece::Str | Piece::Comment));
    if let (Some(last), true) = (before.chars().next_back(), in_code && text.starts_with('{'))
        && (last.is_alphanumeric() || matches!(last, '_' | ')' | '>'))
    {
        text.insert(0, ' ');
    }
    indented(lang, before, &text, after)
}

/// TEXT with each line after its first indented as LANG's indenter would
/// indent it in place — what Enter and `indent-defun` use — so the ghost is
/// what the buffer would hold after one. A line that starts inside a
/// string or a block comment keeps the blanks it came with: they are the
/// text's, not the code's.
fn indented(lang: &'static dyn crate::language::Language, before: &str, text: &str, after: &str) -> String {
    let first = before.matches('\n').count();
    let more = text.matches('\n').count();
    if more == 0 {
        return text.to_string();
    }
    let whole = format!("{before}{text}{after}");
    // (Rust's indenter says of itself which lines are a string's.)
    let in_text = match lang.name() {
        "lisp" => crate::sexp::Sexps::with_tokens(&whole, crate::language::lisp::tokens(&whole)).lines_in_text(),
        "rust" => Vec::new(),
        _ => crate::sexp::Sexps::new(&whole).lines_in_text(),
    };
    let mut lines: Vec<String> = whole.split('\n').map(str::to_string).collect();
    for l in first + 1..=first + more {
        if in_text.contains(&l) || lines[l].trim().is_empty() {
            continue;
        }
        let target = {
            let view: Vec<&str> = lines.iter().map(String::as_str).collect();
            lang.indent(&view, l, 0)
        };
        let body = lines[l].trim_start_matches([' ', '\t']).to_string();
        lines[l] = format!("{}{body}", " ".repeat(target));
    }
    // BEFORE is as it was — only lines after its last were touched — and
    // AFTER is the tail of the last line and everything below it.
    let whole = lines.join("\n");
    whole[before.len()..whole.len() - after.len()].to_string()
}

/// A stand-in `claude` for the suggester's tests, here and in the binding:
/// each request line is kept in `$D/stdin` and answered with ANSWER as the
/// result — after two seconds if the request has "slow" in it, as a model
/// the login does not offer if it has "refuse", and, if it has "ramble",
/// written a line every 50 ms for forty lines before any result.
#[cfg(test)]
pub(crate) fn fake_suggester(name: &str, answer: &str) -> PathBuf {
    crate::agent::fake_claude(
        name,
        &format!(
            r#"while IFS= read -r line; do
  printf '%s\n' "$line" >> "$D/stdin"
  case "$line" in *slow*) sleep 2;; esac
  case "$line" in
    *refuse*) echo '{{"type":"result","subtype":"success","is_error":false,"result":"There is an issue with the selected model (m). It may not exist or you may not have access to it."}}';;
    *ramble*)
      i=0
      while [ $i -lt 40 ]; do
        printf '{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"(line %s)\\n"}}}}}}\n' "$i"
        i=$((i + 1)); sleep 0.05
      done
      echo '{{"type":"result","subtype":"success","is_error":false,"result":"all forty"}}';;
    *) echo '{{"type":"system","subtype":"init"}}'
       echo '{{"type":"result","subtype":"success","is_error":false,"result":"{answer}","usage":{{"output_tokens_details":{{"thinking_tokens":7}}}}}}';;
  esac
done"#
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::Language;

    fn lines(dir: &std::path::Path, file: &str) -> Vec<String> {
        std::fs::read_to_string(dir.join(file)).unwrap_or_default().lines().map(str::to_string).collect()
    }

    fn wait(until: impl Fn(&[Answer]) -> bool) -> Vec<Answer> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut got = Vec::new();
        loop {
            got.extend(poll());
            if until(&got) {
                return got;
            }
            assert!(Instant::now() < deadline, "never came: {got:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn profile(bin: &std::path::Path, delay: u64) -> Profile {
        Profile { bin: Some(bin.into()), model: "m".into(), args: vec!["--thinking".into(), "disabled".into()], system: "continue the code".into(), delay, stop: 0 }
    }

    #[test]
    fn a_profile_is_pairs_and_its_process_has_no_tools_and_keeps_nothing() {
        let p = Profile::from_pairs(&["model", "claude-sonnet-4-6", "delay", "300", "arg", "--thinking", "arg", "disabled", "system", "s"].map(String::from)).unwrap();
        assert_eq!((p.model.as_str(), p.delay, p.args.len()), ("claude-sonnet-4-6", 300, 2));
        assert!(Profile::from_pairs(&["tools".into(), "x".into()]).is_err(), "an unknown key is said");
        let a = p.argv().unwrap();
        let after = |flag: &str| a.iter().position(|x| x == flag).map(|i| a[i + 1].as_str());
        assert_eq!(after("--model"), Some("claude-sonnet-4-6"));
        assert_eq!(after("--tools"), Some(""), "no tool");
        assert_eq!(after("--setting-sources"), Some(""), "no settings, so no hook");
        assert!(a.contains(&"--strict-mcp-config".to_string()) && a.contains(&"--no-session-persistence".to_string()));
        assert_eq!(std::fs::read_to_string(after("--system-prompt-file").unwrap()).unwrap(), "s", "the prompt replaces Claude Code's");
        assert_eq!(&a[a.len() - 2..], ["--thinking", "disabled"]);
    }

    /// Ten keys 50 ms apart are ONE request: each waits out the pause, and
    /// only the last finds itself still the latest.
    #[test]
    fn typing_makes_one_request_once_it_pauses() {
        let bin = fake_suggester("pause", "(answer)");
        let dir = bin.parent().unwrap().to_path_buf();
        let mut last = 0;
        for i in 0..10 {
            last = request(format!("prefix {i}"), profile(&bin, 200)).unwrap();
            std::thread::sleep(Duration::from_millis(50));
        }
        let got = wait(|a| !a.is_empty());
        assert!(matches!(&got[..], [Answer::Text { id, text, thinking: 7, .. }] if *id == last && text == "(answer)"), "{got:?}");
        let sent = lines(&dir, "stdin");
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].contains("prefix 9"), "the last one typed: {sent:?}");
        // A process each for the request and the spare started behind it —
        // not one for each key.
        assert!(lines(&dir, "starts").len() <= 3, "{:?}", lines(&dir, "starts"));
        assert_eq!(processes(), 1, "the spare for the next request, and nothing answering");
        stop();
        assert_eq!(processes(), 0, "stopped, nothing is kept");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A request being answered when a newer one is made does not answer:
    /// its process is ended, and the newer one's answer is the only one.
    #[test]
    fn a_request_out_of_date_is_ended_and_never_answers() {
        let bin = fake_suggester("stale", "(answer)");
        let dir = bin.parent().unwrap().to_path_buf();
        request("a slow one".into(), profile(&bin, 0)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while lines(&dir, "stdin").is_empty() {
            assert!(Instant::now() < deadline, "the first was never sent");
            std::thread::sleep(Duration::from_millis(5));
        }
        let began = Instant::now();
        let second = request("the next".into(), profile(&bin, 0)).unwrap();
        let got = wait(|a| !a.is_empty());
        assert!(began.elapsed() < Duration::from_millis(1500), "it did not wait for the slow one: {:?}", began.elapsed());
        assert!(matches!(&got[..], [Answer::Text { id, .. }] if *id == second), "{got:?}");
        // …and cancelled outright: nothing arrives at all.
        request("another slow one".into(), profile(&bin, 0)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(cancel());
        std::thread::sleep(Duration::from_millis(2300));
        assert_eq!(poll(), [], "a cancelled request says nothing");
        stop();
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An answer that runs on is ended at the lines it may have, and shown
    /// then — not when the model has finished with it.
    #[test]
    fn an_answer_that_runs_on_is_stopped_at_its_lines() {
        let bin = fake_suggester("ramble", "(answer)");
        let began = Instant::now();
        let id = request("ramble on".into(), Profile { stop: 5, ..profile(&bin, 0) }).unwrap();
        let got = wait(|a| !a.is_empty());
        let took = began.elapsed();
        assert!(
            matches!(&got[..], [Answer::Text { id: of, text, stopped: true, .. }] if *of == id && text == "(line 0)\n(line 1)\n(line 2)\n(line 3)\n(line 4)"),
            "{got:?}"
        );
        assert!(took < Duration::from_millis(1500), "five lines' worth of waiting, not forty's: {took:?}");
        // One within its lines is read to its end, as ever.
        request("short".into(), Profile { stop: 5, ..profile(&bin, 0) }).unwrap();
        assert!(matches!(&wait(|a| !a.is_empty())[..], [Answer::Text { text, stopped: false, thinking: 7, .. }] if text == "(answer)"));
        // With no stop set, all of it.
        request("ramble on".into(), profile(&bin, 0)).unwrap();
        assert!(matches!(&wait(|a| !a.is_empty())[..], [Answer::Text { text, stopped: false, .. }] if text == "all forty"));
        stop();
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());

        // Where it is cut: the newline an answer starts with is not a line
        // of it, nor is a fence's.
        assert_eq!(stop_at("a\nb\nc", 2), Some(3));
        assert_eq!(stop_at("a\nb", 2), None, "the second line may not be done");
        assert_eq!(stop_at("\n  a\n  b\n  c", 2), Some(8));
        assert_eq!(stop_at("```scheme\na\nb\nc", 2), Some(13));
        assert_eq!(stop_at("a\nb\nc\n", 0), None);
    }

    /// What cannot be asked is said, not left as silence: a model the login
    /// does not offer, and no `claude` at all.
    #[test]
    fn a_refused_model_and_a_missing_claude_are_errors() {
        let bin = fake_suggester("refused", "(answer)");
        let id = request("refuse this".into(), profile(&bin, 0)).unwrap();
        let got = wait(|a| !a.is_empty());
        assert!(matches!(&got[..], [Answer::Error { id: of, text }] if *of == id && text.contains("may not exist")), "{got:?}");
        stop();
        let missing = profile(std::path::Path::new("/no/such/claude"), 0);
        let said = request("x".into(), missing).unwrap_err();
        assert!(said.contains("no `claude`"), "{said}");
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }

    fn shaped(before: &str, text: &str, after: &str) -> String {
        shape(&crate::language::SCHEME, before, text, after)
    }

    /// The answer Kevin's first request got, three times in four: between
    /// backticks, and closing the two brackets the buffer already closed.
    #[test]
    fn an_answer_loses_its_wrapping_and_the_closers_already_there() {
        let fib = "(define (fib n)\n  (let";
        assert_eq!(
            shaped(fib, "` loop ((i 0) (a 0))\n    (if (= i n) a (loop (+ i 1) b))))`", "))\n"),
            " loop ((i 0) (a 0))\n    (if (= i n) a (loop (+ i 1) b))"
        );
        // With no closers after the cursor it may close the form, and no more.
        assert_eq!(shaped(fib, " loop ((i 0))\n    i)))))", "\n"), " loop ((i 0))\n    i))");
        assert_eq!(shaped("(define (sq x)\n  ", "(* x x))", ""), "(* x x))", "one that is right is left alone");
        assert_eq!(shaped("(define (sq x)\n  ", "```scheme\n(* x x))\n```", ""), "(* x x))", "a fence");
        // The first closer past what it may close ends it, whatever follows.
        assert_eq!(shaped("(f x", " y)\n(g z)", ""), " y)");
        // A quasiquote that is code keeps its backtick; a bracket in a
        // string, a comment or a character is not a bracket.
        assert_eq!(shaped("(define x\n  ", "`(a ,b))", ""), "`(a ,b))");
        assert_eq!(shaped("(define x\n  ", "\")))\" #\\) ; )))\n  y)", ""), "\")))\" #\\) ; )))\n  y)");
        // Nothing left is nothing shown.
        assert_eq!(shaped("(f", "``", ")"), "");
        assert_eq!(shaped("(f x", ")", ")"), "");
        // Another language: the wrapping goes, and nothing else is judged.
        assert_eq!(shape(&crate::language::RUST, "fn f() {", "`\n    1 }`", ""), "\n    1 }");
    }

    /// An answer cut short shows only its whole forms, and nothing is
    /// closed for it.
    #[test]
    fn an_answer_cut_short_is_cut_back_to_whole_forms() {
        let before = "(define (bench x z)\n  (add-cuboid";
        // As the real one came: two whole lines and a third that stops inside
        // a call.
        let text = " :size [1 2 3] :name (kw \"seat\"))\n  (add-cuboid :size [4 5 6])\n  (add-cuboid :name (kw (number->string x";
        assert_eq!(shaped(before, text, ")"), " :size [1 2 3] :name (kw \"seat\"))\n  (add-cuboid :size [4 5 6])");
        // A string never ended is cut the same way.
        assert_eq!(shaped("(define (f)\n  ", "(g 1)\n  (h \"never ends", ")"), "(g 1)");
        // All of it inside one bracket it never closes: nothing to show.
        assert_eq!(shaped("(define (f)\n  ", "(let ((a 1))\n    (g a", ")"), "");
        // Open only as the form at the cursor is open — the buffer has no
        // closers and the answer writes none — is not cut short at all.
        assert_eq!(shaped("(define (f x)", "\n  (g x)\n  (h x)", ""), "\n  (g x)\n  (h x)");
    }

    /// Where the answer would run on from what is before the cursor, a
    /// blank goes between; inside a symbol, none does.
    #[test]
    fn a_blank_is_put_where_two_tokens_would_touch() {
        assert_eq!(shaped("(add-cuboid :at [0 2.7 -1.4]", ":material timber)", ""), " :material timber)", "after a closing bracket");
        assert_eq!(shaped("(echo \"a\"", "\"b\")", ""), " \"b\")", "after a string");
        assert_eq!(shaped("(list", "(f 1))", ""), " (f 1))", "an opening bracket on a symbol");
        assert_eq!(shaped("(add-cuboid", ":size [1 2 3])", ""), " :size [1 2 3])", "a keyword on a symbol");
        assert_eq!(shaped("(add-cuboid ", ":size [1 2 3])", ""), ":size [1 2 3])");
        assert_eq!(shaped("(str", "ing-append a b)", ""), "ing-append a b)", "the rest of a symbol");
        assert_eq!(shaped("(f '", "(a b))", ""), "(a b))", "a quote takes its datum");
        assert_eq!(shaped("(f #", "(1 2))", ""), "(1 2))");
        assert_eq!(shaped("(f x)", ")", ""), "", "a closer wants no blank — and here is one too many");
        assert_eq!(shaped("(f (g)", ")", ""), ")");
    }

    /// Common Lisp (G6): its own indenter, its own symbols, and a colon
    /// that is a package's and not a keyword's.
    #[test]
    fn common_lisp_is_shaped_as_common_lisp() {
        let lisp = |before: &str, text: &str, after: &str| shape(&crate::language::LISP, before, text, after);
        // The body of a defun two in, a let's bindings under the first, an
        // if's branches under its test — whatever the model gave them.
        let shown = lisp("(defun fib (n)", "\n(let ((a 0)\n(b 1))\n        (if (zerop n)\n  a\n  (fib (1- n)))))", "");
        assert_eq!(shown, "\n  (let ((a 0)\n        (b 1))\n    (if (zerop n)\n        a\n        (fib (1- n)))))");
        // It is what an indenter run over the result would leave.
        let taken = format!("(defun fib (n){shown}");
        let lines: Vec<&str> = taken.split('\n').collect();
        for (l, line) in lines.iter().enumerate().skip(1) {
            assert_eq!(crate::language::LISP.indent(&lines, l, 0), line.len() - line.trim_start().len(), "line {l}: {line:?}");
        }
        // A package's symbol is one symbol; a keyword argument after a
        // closing bracket still wants its blank.
        assert_eq!(lisp("(alexandria", ":when-let ((x (f))) x)", ""), ":when-let ((x (f))) x)");
        assert_eq!(lisp("(make-instance 'point", " :x 1 :y 2)", ""), " :x 1 :y 2)");
        assert_eq!(lisp("(sort (copy-seq xs)", "#'< :key #'car)", ""), " #'< :key #'car)", "after a closing bracket, whatever comes");
        assert_eq!(lisp("(f (g)", ":key 1)", ""), " :key 1)");
        // Brackets in a |symbol|, a character and a nested block comment
        // are not brackets; the buffer's closers are still cut.
        assert_eq!(lisp("(defun f ()\n  (list", " '|a (b| #\\( #| a #| ) |# ) |# 1)))", "))"), " '|a (b| #\\( #| a #| ) |# ) |# 1");
        // Cut short inside a string, a symbol or a form: whole forms only.
        assert_eq!(lisp("(defun f ()\n  ", "(g 1)\n  (format t \"never ends", ")"), "(g 1)");
        assert_eq!(lisp("(defun f ()\n  ", "(g 1)\n  (h '|never ends", ")"), "(g 1)");
        // The wrapping goes, as anywhere.
        assert_eq!(lisp("(defun sq (x)\n  ", "```lisp\n(* x x))\n```", ""), "(* x x))");
    }

    /// Rust (G6): the closers counted are the whole buffer's, one cut
    /// short goes back to a statement's end, and the indentation is
    /// rustfmt's block style.
    #[test]
    fn rust_is_shaped_as_rust() {
        let rust = |before: &str, text: &str, after: &str| shape(&crate::language::RUST, before, text, after);
        // The body's closer is a line below the cursor — bracket pairing
        // put it there — and the answer's own is one too many.
        assert_eq!(rust("fn area(w: f64, h: f64) -> f64 {\n    ", "w * h\n}", "\n}\n"), "w * h");
        assert_eq!(rust("fn f() {\n    if a {\n        ", "b();\n    } else {\n        c();\n    }\n}", "\n    }\n}\n"), "b();");
        // With nothing closing it below, it may close it — and what it
        // wrote after is another item nobody asked for. A later item's own
        // brackets are not this one's closers.
        assert_eq!(rust("fn sq(x: i32) -> i32 {", "\n    x * x\n}\n\nfn cube(x: i32) -> i32 {\n    x * x * x\n}", "\n\nfn main() {\n    sq(2);\n}\n"), "\n    x * x\n}");
        assert_eq!(rust("const N: [u8; 3] = [", "1, 2, 3];\nconst M: u8 = 1;", ""), "1, 2, 3];", "the rest of the closing line is the item's");
        assert_eq!(rust("fn f() {\n    g(", "a, b);\n    h();\n}", ")\n}\n"), "a, b", "closers beside the cursor count as ever");
        // Cut short: back to the last line that ends a statement, and
        // nothing where there is none.
        let body = "fn f(v: &[i32]) {\n    ";
        assert_eq!(rust(body, "let n = v.len();\n    for x in v {\n        g(x);\n        h(", "\n}\n"), "let n = v.len();");
        assert_eq!(rust(body, "let n = v.len();\n    let s = v\n        .iter()\n        .map(|x| {", "\n}\n"), "let n = v.len();", "not in the middle of a chain");
        assert_eq!(rust(body, "let a = 1;\n    if a > 0 {\n        g(a);\n    }\n    let s = \"never ends", "\n}\n"), "let a = 1;\n    if a > 0 {\n        g(a);\n    }");
        assert_eq!(rust(body, "for x in v {\n        g(x);", "\n}\n"), "", "all of it inside a block it never closes");
        assert_eq!(rust("fn f() {\n    let s = \"", "never ends", "\n}\n"), "", "a string of the buffer's left open");
        // Brackets in a string, a character, a lifetime's line and a comment
        // are not brackets — a comment the cursor is in among them.
        assert_eq!(rust(body, "let s = \"}}\"; let c = '}'; // }\n    g::<'_>(s, c);", "\n}\n"), "let s = \"}}\"; let c = '}'; // }\n    g::<'_>(s, c);");
        assert_eq!(rust("fn f() {\n    // the first (", "of two)\n    g();", "\n}\n"), "of two)\n    g();");
        // Indented as the editor indents, whatever the model gave.
        let shown = rust("fn f(v: &[i32]) -> i32 {", "\nlet mut n = 0;\n  for x in v {\n  n += x;\n            }\nn\n}", "");
        assert_eq!(shown, "\n    let mut n = 0;\n    for x in v {\n        n += x;\n    }\n    n\n}");
        assert_eq!(rust(body, "let s = \"one\n  two\";\n  g(s);", "\n}\n"), "let s = \"one\n  two\";\n    g(s);", "a string's own lines are the text's");
        // A blank before a block's brace, and nowhere else.
        assert_eq!(rust("impl Shape for Square", "{\n    fn sides(&self) -> u8 {\n        4\n    }\n}", ""), " {\n    fn sides(&self) -> u8 {\n        4\n    }\n}");
        assert_eq!(rust("fn f() -> Vec<u8>", "{ Vec::new() }", ""), " { Vec::new() }");
        assert_eq!(rust("use std::collections::", "{HashMap, HashSet};", ""), "{HashMap, HashSet};");
        assert_eq!(rust("fn f() {\n    let n = v", ".len();", "\n}\n"), ".len();");
        assert_eq!(rust("fn f() {\n    println!(\"n", "{}\", n);", "\n}\n"), "{}\", n);", "in a string a brace is text");
        // The wrapping goes, as anywhere.
        assert_eq!(rust("fn sq(x: i32) -> i32 {\n    ", "```rust\nx * x\n```", "\n}\n"), "x * x");
    }

    /// The ghost's lines are indented as the editor would indent them,
    /// whatever blanks the model gave them — but not inside a string.
    #[test]
    fn its_lines_are_indented_as_the_editor_indents() {
        // As the real one came: four blanks where the form wants two, and
        // the body further out again.
        let before = "(define (fib n)\n  (let";
        let text = " loop ((i 0) (a 0) (b 1))\n      (if (= i n)\n          a\n          (loop (+ i 1) b (+ a b)))";
        let shown = shaped(before, text, "))\n");
        assert_eq!(shown, " loop ((i 0) (a 0) (b 1))\n    (if (= i n)\n      a\n      (loop (+ i 1) b (+ a b)))");
        // It is what the buffer holds once taken, and an indenter run over
        // that changes nothing.
        let taken = format!("{before}{shown}))\n");
        let lines: Vec<&str> = taken.split('\n').collect();
        for (l, line) in lines.iter().enumerate().skip(2).take(3) {
            assert_eq!(crate::language::SCHEME.indent(&lines, l, 0), line.len() - line.trim_start().len(), "line {l}: {line:?}");
        }
        // No blanks at all from the model, and too many.
        assert_eq!(shaped("(define (f x)", "\n(g x)\n            (h x))", ""), "\n  (g x)\n  (h x))");
        // A string's own lines are the text's.
        assert_eq!(shaped("(define (f x)", "\n\"One.\n      Two.\"\nx)", ""), "\n  \"One.\n      Two.\"\n  x)");
    }

    /// The agent's turn and a suggestion do not touch each other: each has
    /// its own process, and ending one leaves the other answering.
    #[test]
    fn the_agent_and_the_suggester_leave_each_other_alone() {
        use crate::agent;
        let claude = agent::fake_claude("beside-agent", &agent::fake_conversation("echo '{\"type\":\"result\",\"is_error\":false,\"result\":\"done\",\"session_id\":\"s-1\"}'"));
        let bin = fake_suggester("beside-suggest", "(answer)");
        agent::send("a long job".into(), agent::Profile { bin: Some(claude.clone()), ..Default::default() }).expect("sent");
        agent::wait_for(&|e| e.contains(&agent::Event::Text("working".into())));
        // A suggestion asked and answered while the agent's turn runs…
        request("quick".into(), profile(&bin, 0)).unwrap();
        assert!(matches!(&wait(|a| !a.is_empty())[..], [Answer::Text { .. }]));
        assert!(agent::busy(), "…and the turn is still being answered");
        // …and the agent stopped while a suggestion is being answered.
        let id = request("a slow one".into(), profile(&bin, 0)).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        agent::stop();
        assert!(!agent::busy());
        let got = wait(|a| !a.is_empty());
        assert!(matches!(&got[..], [Answer::Text { id: of, .. }] if *of == id), "{got:?}");
        stop();
        let _ = std::fs::remove_dir_all(claude.parent().unwrap());
        let _ = std::fs::remove_dir_all(bin.parent().unwrap());
    }
}
