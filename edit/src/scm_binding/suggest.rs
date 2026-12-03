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
    // ("text" ID TEXT MS THINKING) or ("error" ID WHY).
    interp.define_fn("%suggest-poll", |_args: &[Val]| {
        Ok(Val::List(
            suggest::poll()
                .into_iter()
                .map(|a| {
                    Val::List(match a {
                        Answer::Text { id, text, ms, thinking } => {
                            vec![Val::Str("text".into()), Val::Int(id as i64), Val::Str(text), Val::Int(ms as i64), Val::Int(thinking as i64)]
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
    Ok(vec!["%suggest-request", "%suggest-poll", "%suggest-cancel", "%suggest-stop"])
}
