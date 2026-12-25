//! Stands in for `ipc` in tests, with a core and a browser that do as they are told.
//!
//! Every answer is there at once, so when a method of `Model` returns, all it started is done.

use std::cell::RefCell;
use std::collections::HashMap;
use std::task::{Context, Waker};
use std::time::Duration;

use any_spawner::{CustomExecutor, Executor, PinnedFuture, PinnedLocalFuture};
use api::AppError;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

type Answer = Box<dyn FnMut(&Value) -> Result<Value, AppError>>;

#[derive(Default)]
struct Core {
    answers: HashMap<String, Answer>,
    asked: Vec<(String, Value)>,
    listeners: HashMap<String, Box<dyn FnMut(Value)>>,
    on_back: Option<Box<dyn FnMut()>>,
    on_visible: Option<Box<dyn Fn(bool)>>,
    timers: Vec<Box<dyn FnOnce()>>,
}

thread_local! {
    static CORE: RefCell<Core> = RefCell::default();
}

fn core<T>(use_it: impl FnOnce(&mut Core) -> T) -> T {
    CORE.with_borrow_mut(use_it)
}

// What the app calls

pub async fn call<T: DeserializeOwned>(command: &str, args: Value) -> Result<T, AppError> {
    // Taken out while it runs, because it may cause other calls.
    let mut answer = core(|c| {
        c.asked.push((command.to_owned(), args.clone()));
        c.answers.remove(command).unwrap_or_else(|| panic!("the test has no answer to {command}"))
    });
    let result = answer(&args);
    // Unless it was given a new answer in the meantime.
    core(|c| {
        c.answers.entry(command.to_owned()).or_insert(answer);
    });
    result.map(|value| serde_json::from_value(value).expect("an answer of the right type"))
}

pub async fn listen<T: DeserializeOwned + 'static>(event: &str, mut handler: impl FnMut(T) + 'static) {
    let handler = move |payload| handler(serde_json::from_value(payload).expect("the event's type"));
    core(|c| drop(c.listeners.insert(event.to_owned(), Box::new(handler))));
}

pub fn on_android() -> bool {
    true
}

pub async fn on_back_button(handler: impl FnMut() + 'static) {
    core(|c| c.on_back = Some(Box::new(handler)));
}

pub fn on_visible(handler: impl Fn(bool) + 'static) {
    core(|c| c.on_visible = Some(Box::new(handler)));
}

pub fn later(_: Duration, then: impl FnOnce() + 'static) {
    core(|c| c.timers.push(Box::new(then)));
}

pub async fn asset(_: &str) -> Option<String> {
    None
}

// What a test does

/// Starts with a core that has no answers yet.
pub fn reset() {
    core(|c| *c = Core::default());
    // Fails if another test already did it, which is fine.
    let _ = Executor::init_custom_executor(AtOnce);
}

/// What the core answers to a command from now on.
pub fn answer(command: &str, value: impl Serialize) {
    let value = serde_json::to_value(value).unwrap();
    answer_with(command, move |_| Ok(value.clone()));
}

pub fn refuse(command: &str, error: AppError) {
    answer_with(command, move |_| Err(error.clone()));
}

/// The closure can also do what happens while the app waits for the answer.
pub fn answer_with(command: &str, answer: impl FnMut(&Value) -> Result<Value, AppError> + 'static) {
    core(|c| drop(c.answers.insert(command.to_owned(), Box::new(answer))));
}

/// What a command was called with, each time.
pub fn asked(command: &str) -> Vec<Value> {
    core(|c| c.asked.iter().filter(|(name, _)| name == command).map(|(_, args)| args.clone()).collect())
}

pub fn emit(event: &str, payload: impl Serialize) {
    let mut handler = core(|c| c.listeners.remove(event)).expect("the app listens to it");
    handler(serde_json::to_value(payload).unwrap());
    core(|c| drop(c.listeners.insert(event.to_owned(), handler)));
}

pub fn press_back() {
    let mut handler = core(|c| c.on_back.take()).expect("the app listens to it");
    handler();
    core(|c| c.on_back = Some(handler));
}

pub fn show(visible: bool) {
    let handler = core(|c| c.on_visible.take()).expect("the app listens to it");
    handler(visible);
    core(|c| c.on_visible = Some(handler));
}

/// Lets every timer run out that was set until now, in order.
pub fn let_time_pass() {
    for timer in core(|c| std::mem::take(&mut c.timers)) {
        timer();
    }
}

struct AtOnce;

impl CustomExecutor for AtOnce {
    fn spawn(&self, _: PinnedFuture<()>) {
        unreachable!("the page has one thread");
    }

    fn spawn_local(&self, mut task: PinnedLocalFuture<()>) {
        let done = task.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_ready();
        assert!(done, "a test waits for nothing");
    }

    fn poll_local(&self) {}
}
