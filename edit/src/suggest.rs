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
        let mut a: Vec<String> = ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--model"].map(String::from).into();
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
    /// which is what a slow answer is made of.
    Text { id: u64, text: String, ms: u64, thinking: u64 },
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
        for line in BufReader::new(&mut proc.stdout).lines().map_while(Result::ok) {
            let Ok(ev) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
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

/// A stand-in `claude` for the suggester's tests, here and in the binding:
/// each request line is kept in `$D/stdin` and answered with ANSWER as the
/// result — after two seconds if the request has "slow" in it, and as a
/// model the login does not offer if it has "refuse".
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
        Profile { bin: Some(bin.into()), model: "m".into(), args: vec!["--thinking".into(), "disabled".into()], system: "continue the code".into(), delay }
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
