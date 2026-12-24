use api::{AppError, EngineStatus, ErrorCode, Message, Role};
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
    let name = move || model.active_model().map_or_else(|| "No model".to_owned(), |m| m.name);
    let status = move || {
        if model.reply.with(Option::is_some) {
            return "Writing a reply";
        }
        if model.active_model().is_none() && model.downloads.with(|d| !d.is_empty()) {
            return "Getting your model";
        }
        match model.engine.with(|e| e.status) {
            EngineStatus::Loading => "Loading",
            EngineStatus::Ready => "On this phone",
            EngineStatus::Unloaded | EngineStatus::Error => "Not loaded",
        }
    };
    view! {
        <div class="screen">
            <header class="bar">
                <button class="icon" aria-label="Open conversations" on:click=move |_| drawer.set(true)>
                    <Icon path=icons::MENU />
                </button>
                <button class="title" on:click=move |_| model.screen.set(Screen::Picker)>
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
        messages.retain(|m| Some(&m.id) != writing.as_ref());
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
                </div>
            </Show>
            <For each=saved key=|m| m.id.clone() let:message>
                <Bubble message />
            </For>
            {move || {
                reply
                    .get()
                    .map(|r| {
                        view! {
                            <article class="reply writing" aria-label="Reply being written">
                                <div class="markdown" inner_html=markdown::to_html(&r.text)></div>
                                <i class="cursor" aria-hidden="true"></i>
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
    match message.role {
        Role::User => view! { <article class="mine" aria-label="You">{message.content}</article> }.into_any(),
        Role::Assistant => view! {
            <article class="reply" aria-label="Reply">
                <div class="markdown" inner_html=markdown::to_html(&message.content)></div>
                {message.stopped.then(|| view! { <span class="badge">"Stopped"</span> })}
            </article>
        }
        .into_any(),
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
    let ready = move || model.engine.with(|e| e.status == EngineStatus::Ready);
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
                <input type="text" aria-label="Message" placeholder="Message" enterkeyhint="send" autocomplete="off"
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
                        let current = model.open.with_untracked(|o| o.as_ref() == Some(&chat.id));
                        view! {
                            <button class="chat" class:current=current on:click=move |_| open(Some(id.clone()))>
                                <span class="name">{chat.title}</span>
                                <span class="last">{chat.last_message}</span>
                            </button>
                        }
                    }
                </For>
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
    request_animation_frame(move || el.set_scroll_top(el.scroll_height()));
}
