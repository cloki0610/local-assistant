use crate::{ChatMessage, EngineError, Role};

/// Below this there is no room for a useful reply.
const MIN_REPLY: u32 = 64;

#[derive(Debug, PartialEq)]
pub struct Fitted<T> {
    pub prompt: Vec<T>,
    pub max_tokens: u32,
}

/// Drops the oldest turns until the prompt plus the reply fits in `n_ctx`.
///
/// The system prompt always stays, and so does everything from the newest user
/// message on, which includes tool results for it. If those alone leave less than `max_tokens`, the reply is shortened instead.
pub fn fit<T>(
    messages: &[ChatMessage],
    n_ctx: u32,
    max_tokens: u32,
    mut tokenize: impl FnMut(&[ChatMessage]) -> Result<Vec<T>, EngineError>,
) -> Result<Fitted<T>, EngineError> {
    let system = messages.iter().take_while(|m| m.role == Role::System).count();
    let mut kept = messages.to_vec();
    loop {
        let prompt = tokenize(&kept)?;
        let free = n_ctx.saturating_sub(prompt.len() as u32);
        if free >= max_tokens {
            return Ok(Fitted { prompt, max_tokens });
        }
        let newest = kept.iter().rposition(|m| m.role == Role::User).unwrap_or(system);
        if newest <= system {
            return if free >= MIN_REPLY.min(max_tokens) {
                Ok(Fitted { prompt, max_tokens: free })
            } else {
                Err(EngineError::ContextOverflow)
            };
        }
        // Drop the oldest message and everything that answered it, so the
        // conversation still starts with the user.
        let answers = kept[system + 1..].iter().take_while(|m| m.role != Role::User).count();
        kept.drain(system..=system + answers);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: Role, content: &str) -> ChatMessage {
        ChatMessage { role, content: content.into() }
    }

    /// One token per character.
    fn chars(m: &[ChatMessage]) -> Result<Vec<char>, EngineError> {
        Ok(m.iter().flat_map(|m| m.content.chars()).collect())
    }

    fn text(f: &Fitted<char>) -> String {
        f.prompt.iter().collect()
    }

    #[test]
    fn keeps_everything_that_fits() {
        let m = [msg(Role::User, "aaaa"), msg(Role::Assistant, "bbbb"), msg(Role::User, "cccc")];
        let f = fit(&m, 112, 100, chars).unwrap();
        assert_eq!((text(&f).as_str(), f.max_tokens), ("aaaabbbbcccc", 100));
    }

    #[test]
    fn drops_oldest_pair_but_never_the_system_prompt() {
        let m = [
            msg(Role::System, "ss"),
            msg(Role::User, "aaaa"),
            msg(Role::Assistant, "bbbb"),
            msg(Role::User, "cccc"),
        ];
        let f = fit(&m, 110, 100, chars).unwrap();
        assert_eq!(text(&f), "sscccc");
    }

    #[test]
    fn tool_results_go_with_the_message_they_answer() {
        let m = [
            msg(Role::User, "aaaa"),
            msg(Role::ToolCall, "bb"),
            msg(Role::ToolResult, "cc"),
            msg(Role::Assistant, "dd"),
            msg(Role::User, "eeee"),
            msg(Role::ToolCall, "ff"),
            msg(Role::ToolResult, "gg"),
        ];
        assert_eq!(text(&fit(&m, 110, 100, chars).unwrap()), "eeeeffgg");
        // Never drops the question being answered.
        assert_eq!(fit(&m, 105, 100, chars).unwrap().max_tokens, 97);
    }

    #[test]
    fn shortens_the_reply_when_only_the_last_message_is_left() {
        let f = fit(&[msg(Role::User, "aaaa")], 100, 100, chars).unwrap();
        assert_eq!(f.max_tokens, 96);
    }

    #[test]
    fn a_message_longer_than_the_context_is_an_error() {
        let m = [msg(Role::User, &"a".repeat(200))];
        assert_eq!(fit(&m, 100, 50, chars), Err(EngineError::ContextOverflow));
    }
}
