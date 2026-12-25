use api::{Agent, AppError, ConfirmEvent, EngineStatus, ErrorCode, Message, Role, ToolUse};
use leptos::html;
use leptos::prelude::*;

use crate::app::{Model, Screen};
use crate::icons::{self, Icon};
use crate::markdown;
use crate::setup::DISCLAIMER;

/// Keep following the reply while the end is at most this far below the screen.
const FOLLOW_PX: i32 = 120;

#[component]
pub fn Chat() -> impl IntoView {
    let model = expect_context::<Model>();
    let drawer = RwSignal::new(false);
    let model_name = move || model.answering_model().map_or_else(|| "No model".to_owned(), |m| m.name);
    let name = move || {
        model
            .open_agent()
            .map_or_else(model_name, |a| format!("{} {}", a.fields.icon, a.fields.name).trim().to_owned())
    };
    let tap_name = move |_| match model.open_agent() {
        Some(agent) => model.edit(Some(agent)),
        None => model.screen.set(Screen::Picker),
    };
    let status = move || {
        if let Some(asking) = model.reply.with(|r| r.as_ref().map(|r| r.question.is_some())) {
            if asking {
                return "Waiting for you".to_owned();
            }
            if model.engine.with(|e| e.status) != EngineStatus::Loading {
                return "Writing a reply".to_owned();
            }
        }
        if model.active_model().is_none() && model.downloads.with(|d| !d.is_empty()) {
            return "Getting your model".to_owned();
        }
        match model.engine.with(|e| e.status) {
            EngineStatus::Loading => "Loading".to_owned(),
            _ if model.open_agent().is_some() => model_name(),
            EngineStatus::Ready => "On this phone".to_owned(),
            EngineStatus::Unloaded | EngineStatus::Error => "Not loaded".to_owned(),
        }
    };
    view! {
        <div class="screen">
            <header class="bar">
                <button class="icon" aria-label="Open conversations" on:click=move |_| drawer.set(true)>
                    <Icon path=icons::MENU />
                </button>
                <button class="title" on:click=tap_name>
                    <span class="name">{name}</span>
                    <span class="status" role="status">{status}</span>
                </button>
                <span class="icon"></span>
            </header>
            <Messages />
            <Composer />
        </div>
        <Show when=move || drawer.get()>
            <Drawer close=move || drawer.set(false) />
        </Show>
    }
}

#[component]
fn Messages() -> impl IntoView {
    let model = expect_context::<Model>();
    let list = NodeRef::<html::Main>::new();

    // The reply being written, if it belongs to the open chat.
    let reply = Memo::new(move |_| {
        let open = model.open.get();
        model.reply.get().filter(|r| r.conversation_id == open)
    });
    let saved = move || {
        let writing = reply.with(|r| r.as_ref().and_then(|r| r.message_id.clone()));
        let mut messages = model.messages.get();
        // The reply being written shows its own text and tools.
        if let Some(at) = messages.iter().position(|m| Some(&m.id) == writing.as_ref()) {
            let tools = messages[..at].iter().rev().take_while(|m| m.role == Role::Tool).count();
            messages.drain(at - tools..=at);
        }
        messages
    };
    let empty = move || model.messages.with(Vec::is_empty) && reply.with(Option::is_none);

    // Jump to the end when a chat opens or a message is sent.
    let count = Memo::new(move |_| model.messages.with(Vec::len));
    Effect::new(move |_| {
        count.track();
        scroll_to_end(list, false);
    });
    Effect::new(move |_| {
        reply.track();
        model.error.track();
        scroll_to_end(list, true);
    });

    view! {
        <main class="scroll messages" node_ref=list>
            <Show when=empty>
                <div class="empty">
                    <h1>"What do you need?"</h1>
                    <p class="lead">"Ask anything below. It works in airplane mode too."</p>
                    <Show when=move || model.agent.with(Option::is_none)>
                        <YourAgents />
                    </Show>
                </div>
            </Show>
            <For each=saved key=|m| m.id.clone() let:message>
                <Bubble message />
            </For>
            {move || {
                reply
                    .get()
                    .map(|r| {
                        let asking = r.question.is_some();
                        view! {
                            {r.tools.into_iter().map(|tool| view! { <ToolCard tool /> }).collect_view()}
                            {r.question.map(|question| view! { <Question question /> })}
                            <article class="reply writing" aria-label="Reply being written">
                                <div class="markdown" inner_html=markdown::to_html(&r.text)></div>
                                {(!asking).then(|| view! { <i class="cursor" aria-hidden="true"></i> })}
                            </article>
                        }
                    })
            }}
            {move || model.error.get().map(|error| view! { <Problem error /> })}
            {move || {
                model.engine.get().error.filter(|_| model.error.with(Option::is_none))
                    .map(|error| view! { <Problem error /> })
            }}
        </main>
    }
}

#[component]
fn Bubble(message: Message) -> impl IntoView {
    if let Some(tool) = message.tool {
        return view! { <ToolCard tool /> }.into_any();
    }
    match message.role {
        Role::User => view! { <article class="mine" aria-label="You">{message.content}</article> }.into_any(),
        Role::Assistant | Role::Tool => view! {
            <article class="reply" aria-label="Reply">
                <div class="markdown" inner_html=markdown::to_html(&message.content)></div>
                {message.stopped.then(|| view! { <span class="badge">"Stopped"</span> })}
            </article>
        }
        .into_any(),
    }
}

/// New chat's shortcut to the agents.
#[component]
fn YourAgents() -> impl IntoView {
    let model = expect_context::<Model>();
    let row = move |agent: Agent| {
        let on_model =
            agent.fields.model_id.as_deref().and_then(|id| model.catalog_model(id)).map(|m| m.name);
        let (icon, name) = (agent.fields.icon.clone(), agent.fields.name.clone());
        view! {
            <button class="pick" on:click=move |_| model.chat_with(agent.clone())>
                <span class="emoji" aria-hidden="true">{icon}</span>
                <span class="grow">
                    <span class="name">{name}</span>
                    <span class="detail">{on_model}</span>
                </span>
                <Icon path=icons::RIGHT size=20 />
            </button>
        }
    };
    view! {
        <Show when=move || model.agents.with(|a| !a.is_empty())>
            <h2 class="label">"Your agents"</h2>
            {move || model.agents.get().into_iter().map(row).collect_view()}
        </Show>
    }
}

#[component]
fn ToolCard(tool: ToolUse) -> impl IntoView {
    let mark = match (&tool.result, tool.failed) {
        (None, _) => None,
        (Some(_), true) => Some(view! { <Icon path=icons::CLOSE size=20 /> }.into_any()),
        (Some(_), false) => {
            Some(view! { <span class="ok"><Icon path=icons::DONE size=20 /></span> }.into_any())
        }
    };
    view! {
        <details class="tool">
            <summary>
                <Icon path=icons::of_tool(&tool.tool) size=20 />
                <span class="grow">{tool.name}</span>
                {mark}
                <Icon path=icons::DOWN size=18 />
            </summary>
            <dl>
                <dt>"Input"</dt>
                <dd>{tool.input}</dd>
                <dt>"Result"</dt>
                <dd>{tool.result.unwrap_or_else(|| "Working".into())}</dd>
            </dl>
        </details>
    }
}

#[component]
fn Question(question: ConfirmEvent) -> impl IntoView {
    let model = expect_context::<Model>();
    let id = StoredValue::new(question.call_id);
    let title = question.title.clone();
    let answer = move |allow| model.answer_question(id.get_value(), allow);
    view! {
        <section class="card question" role="alertdialog" aria-label=title>
            <h2>{question.title}</h2>
            <div class="note">
                <strong>{question.heading}</strong>
                {(!question.body.is_empty()).then(|| view! { <p>{question.body}</p> })}
            </div>
            <p class="detail">"Nothing changes until you choose."</p>
            <div class="row">
                <button class="plain" on:click=move |_| answer(false)>{question.no}</button>
                <button class="primary grow" on:click=move |_| answer(true)>{question.yes}</button>
            </div>
        </section>
    }
}

#[component]
pub fn Problem(error: AppError) -> impl IntoView {
    let model = expect_context::<Model>();
    let another_model_helps =
        matches!(error.code, ErrorCode::OutOfMemory | ErrorCode::Load | ErrorCode::NoModel);
    view! {
        <section class="card" role="alert">
            <p>{error.message}</p>
            {another_model_helps
                .then(|| {
                    view! {
                        <button class="primary" on:click=move |_| model.screen.set(Screen::Picker)>
                            "Choose a model"
                        </button>
                    }
                })}
        </section>
    }
}

#[component]
fn Composer() -> impl IntoView {
    let model = expect_context::<Model>();
    let text = RwSignal::new(String::new());
    let writing = move || model.reply.with(Option::is_some);
    let ready = move || match model.engine.with(|e| e.status) {
        EngineStatus::Ready => true,
        EngineStatus::Loading => false,
        // An agent's own model may load even if the active one didn't.
        EngineStatus::Unloaded | EngineStatus::Error => model.open_agent().is_some(),
    };
    let placeholder = move || {
        model.open_agent().map_or_else(|| "Message".to_owned(), |a| format!("Message {}", a.fields.name))
    };
    let can_send = move || ready() && !writing() && text.with(|t| !t.trim().is_empty());
    let send = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if can_send() {
            model.send(text.get_untracked().trim().to_owned());
            text.set(String::new());
        }
    };
    view! {
        <footer>
            <form class="composer" on:submit=send>
                <input type="text" aria-label="Message" placeholder=placeholder enterkeyhint="send" autocomplete="off"
                    bind:value=text />
                <Show
                    when=writing
                    fallback=move || {
                        view! {
                            <button class="icon send" type="submit" aria-label="Send" disabled=move || !can_send()>
                                <Icon path=icons::SEND />
                            </button>
                        }
                    }
                >
                    <button class="stop" type="button" on:click=move |_| model.stop()>
                        <Icon path=icons::STOP size=18 />
                        "Stop"
                    </button>
                </Show>
            </form>
            <p class="hint centered">{DISCLAIMER}</p>
        </footer>
    }
}

#[component]
fn Drawer(close: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let model = expect_context::<Model>();
    let open = move |id: Option<String>| {
        model.open_conversation(id);
        close();
    };
    view! {
        <button class="scrim" aria-label="Close" on:click=move |_| close()></button>
        <nav class="drawer" aria-label="Conversations">
            <button class="primary large" on:click=move |_| open(None)>
                <Icon path=icons::PLUS size=20 />
                "New chat"
            </button>
            <h2>"Chats"</h2>
            <div class="scroll list">
                <For each=move || model.conversations.get() key=|c| (c.id.clone(), c.updated_at) let:chat>
                    {
                        let id = chat.id.clone();
                        let icon = move || {
                            let id = chat.agent_id.as_ref()?;
                            model.agents.with(|a| Some(format!("{} ", a.iter().find(|a| a.id == *id)?.fields.icon)))
                        };
                        let current = model.open.with_untracked(|o| o.as_ref() == Some(&chat.id));
                        view! {
                            <button class="chat" class:current=current on:click=move |_| open(Some(id.clone()))>
                                <span class="name">{icon} {chat.title}</span>
                                <span class="last">{chat.last_message}</span>
                            </button>
                        }
                    }
                </For>
            </div>
            <div class="places">
                <button on:click=move |_| model.screen.set(Screen::Agents)>
                    <Icon path=icons::AGENT />
                    "Agents"
                </button>
                <button on:click=move |_| model.screen.set(Screen::Picker)>
                    <Icon path=icons::MODELS />
                    "Models"
                </button>
            </div>
        </nav>
    }
}

fn scroll_to_end(list: NodeRef<html::Main>, only_if_near: bool) {
    // Read before the new text is laid out, so "near" means near the old end.
    let Some(el) = list.get_untracked() else { return };
    let below = el.scroll_height() - el.scroll_top() - el.client_height();
    if only_if_near && below > FOLLOW_PX {
        return;
    }
    // WebKit may draw a frame before the new messages are in the page, so wait for the next one.
    request_animation_frame(move || {
        request_animation_frame(move || el.set_scroll_top(el.scroll_height()));
    });
}
