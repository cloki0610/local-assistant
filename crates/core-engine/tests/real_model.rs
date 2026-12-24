//! Runs against a real GGUF file: `TEST_MODEL=/path/to/qwen3-0.6b.gguf cargo test -p core-engine`.
//! Without `TEST_MODEL` these are skipped, and say so.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use core_engine::*;

/// Two models at once fight over the CPU and get about 100 times slower.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn engine() -> Option<(MutexGuard<'static, ()>, LlamaCppEngine)> {
    let Some(path) = std::env::var_os("TEST_MODEL").map(PathBuf::from) else {
        eprintln!("skipped: TEST_MODEL is not set");
        return None;
    };
    let guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let mut engine = LlamaCppEngine::default();
    engine.load(&path, LoadOptions { n_ctx: 2048, n_threads: 4, use_gpu: false }).unwrap();
    Some((guard, engine))
}

fn user(text: &str) -> ChatMessage {
    ChatMessage { role: Role::User, content: text.into() }
}

fn exact(max_tokens: u32) -> GenParams {
    GenParams { temperature: 0.0, max_tokens, ..GenParams::default() }
}

fn ask(e: &LlamaCppEngine, messages: &[ChatMessage], p: GenParams) -> (String, GenStats) {
    let mut out = String::new();
    let stats = e.generate(messages, p, CancelToken::default(), &mut |t| out.push_str(t)).unwrap();
    (out, stats)
}

#[test]
fn answers_without_thinking_and_remembers_the_conversation() {
    let Some((_guard, e)) = engine() else { return };
    let mut chat = vec![user("My name is Ada. What is the capital of France? Answer in one sentence.")];
    let (reply, first) = ask(&e, &chat, exact(60));
    eprintln!("{reply}\n{first:?}");
    assert!(reply.contains("Paris"), "{reply}");
    assert!(!reply.contains("<think>"), "{reply}");
    assert!(!first.stopped);

    chat.push(ChatMessage { role: Role::Assistant, content: reply });
    chat.push(user("What is my name?"));
    let (reply, second) = ask(&e, &chat, exact(60));
    eprintln!("{reply}\n{second:?}");
    assert!(reply.contains("Ada"), "{reply}");
    assert!(second.reused_tokens > 0, "the first turn was computed again");
}

#[test]
fn stop_keeps_the_partial_reply() {
    let Some((_guard, e)) = engine() else { return };
    let cancel = CancelToken::default();
    let mut pieces = 0;
    let stats = e
        .generate(&[user("Count from 1 to 500.")], exact(1000), cancel.clone(), &mut |_| {
            pieces += 1;
            if pieces == 5 {
                cancel.cancel();
            }
        })
        .unwrap();
    assert!(stats.stopped);
    assert!((5..50).contains(&stats.output_tokens), "{stats:?}");
}

#[test]
fn long_chats_are_trimmed_and_long_messages_refused() {
    let Some((_guard, e)) = engine() else { return };
    let filler = "The quick brown fox jumps over the lazy dog. ".repeat(60);
    let mut chat = Vec::new();
    for _ in 0..6 {
        chat.push(user(&filler));
        chat.push(ChatMessage { role: Role::Assistant, content: "OK.".into() });
    }
    chat.push(user("Say hello."));
    let (reply, stats) = ask(&e, &chat, exact(20));
    assert!(!reply.is_empty());
    assert!(stats.prompt_tokens <= 2048 - 20, "{stats:?}");

    let huge = [user(&filler.repeat(10))];
    let result = e.generate(&huge, exact(20), CancelToken::default(), &mut |_| {});
    assert_eq!(result, Err(EngineError::ContextOverflow));
}

#[test]
fn bad_files_are_reported() {
    let opts = LoadOptions { n_ctx: 512, n_threads: 1, use_gpu: false };
    let mut e = LlamaCppEngine::default();
    let missing = e.load("/no/such/model.gguf".as_ref(), opts).unwrap_err();
    assert_eq!(missing, EngineError::FileNotFound);

    let junk = std::env::temp_dir().join(format!("junk-{}.gguf", std::process::id()));
    std::fs::write(&junk, b"not a model").unwrap();
    let invalid = e.load(&junk, opts).unwrap_err();
    std::fs::remove_file(&junk).unwrap();
    assert_eq!(invalid, EngineError::InvalidModel);
    assert!(!e.is_loaded());
    let result = e.generate(&[user("hi")], exact(1), CancelToken::default(), &mut |_| {});
    assert_eq!(result, Err(EngineError::NotLoaded));
}
