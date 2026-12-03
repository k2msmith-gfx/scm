//! The suggester's prims (docs/suggest-plan.md, G3): one call each into
//! `crate::suggest`. A profile crosses as a flat list, as the agent's does.

use scm::Val;

use super::{val_text, val_textv};
use crate::suggest::{self, Answer, Profile};

pub(super) fn install(interp: &mut scm::Interp) -> Result<Vec<&'static str>, scm::EmbedError> {
    // `(%suggest-request prompt profile)` — ask what comes next, once the
    // profile's delay has passed with no newer request. Returns the
    // request's id at once; the answer arrives through %suggest-poll.
    // Raises with the reason when no `claude` can be started.
    interp.define_fn("%suggest-request", |args: &[Val]| {
        let prompt = val_text(args, 0).ok_or("expected a prompt")?;
        Ok(Val::Int(suggest::request(prompt, Profile::from_pairs(&val_textv(args, 1))?)? as i64))
    })?;
    // `(%suggest-poll)` — every answer since the last call, oldest first:
    // ("text" ID TEXT MS THINKING STOPPED) or ("error" ID WHY). STOPPED:
    // it ran past the profile's `stop` lines and was ended there.
    interp.define_fn("%suggest-poll", |_args: &[Val]| {
        Ok(Val::List(
            suggest::poll()
                .into_iter()
                .map(|a| {
                    Val::List(match a {
                        Answer::Text { id, text, ms, thinking, stopped } => {
                            vec![Val::Str("text".into()), Val::Int(id as i64), Val::Str(text), Val::Int(ms as i64), Val::Int(thinking as i64), Val::Bool(stopped)]
                        }
                        Answer::Error { id, text } => vec![Val::Str("error".into()), Val::Int(id as i64), Val::Str(text)],
                    })
                })
                .collect(),
        ))
    })?;
    // `(%suggest-cancel)` — the request last made is out of date.
    interp.define_fn("%suggest-cancel", |_args: &[Val]| Ok(Val::Bool(suggest::cancel())))?;
    // `(%suggest-stop)` — nothing waits, and no process is kept.
    interp.define_fn("%suggest-stop", |_args: &[Val]| {
        suggest::stop();
        Ok(Val::Bool(false))
    })?;
    // `(%suggest-shape language text before after)` — what to show of TEXT,
    // a model's answer to go between BEFORE and AFTER: unwrapped, cut to
    // what fits the brackets there, a blank put before it if one is owed,
    // and indented as the editor indents (`suggest::shape`). In scm's
    // Scheme it is also READ where it would go, by the reader a send will
    // meet, and one that makes the form unreadable is not shown. "" for
    // nothing to show.
    interp.define_fn("%suggest-shape", |args: &[Val]| {
        let text = |i| val_text(args, i).unwrap_or_default();
        let (name, answer, before, after) = (text(0), text(1), text(2), text(3));
        let Some(lang) = crate::language::by_name(&name) else { return Ok(Val::Str(answer)) };
        let shown = suggest::shape(lang, &before, &answer, &after);
        if lang.name() == "scheme" && !shown.is_empty() {
            let (form_before, form_after) = suggest::around(&before, &after);
            if matches!(super::read_check(&format!("{form_before}{shown}{form_after}")), crate::language::scheme::ReadCheck::Invalid { .. }) {
                return Ok(Val::Str(String::new()));
            }
        }
        Ok(Val::Str(shown))
    })?;
    // `(%suggest-log path line)` — add LINE, with the time, to the file at
    // PATH: what was shown and what was taken, for a day's tally.
    interp.define_fn("%suggest-log", |args: &[Val]| {
        use std::io::Write;
        let (Some(path), Some(line)) = (val_text(args, 0), val_text(args, 1)) else { return Ok(Val::Bool(false)) };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let wrote = std::fs::OpenOptions::new().create(true).append(true).open(&path).and_then(|mut f| writeln!(f, "{now} {line}"));
        Ok(Val::Bool(wrote.is_ok()))
    })?;
    Ok(vec!["%suggest-request", "%suggest-poll", "%suggest-cancel", "%suggest-stop", "%suggest-shape", "%suggest-log"])
}
