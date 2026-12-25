//! The list of chats, and the way to the other screens.

use api::ConversationSummary;
use leptos::prelude::*;

use crate::app::{Model, Screen};
use crate::dialog::Dialog;
use crate::icons::{self, Icon};
use crate::page::flip;
use crate::text::{count, time_or_day};

#[component]
pub fn Drawer() -> impl IntoView {
    let model = expect_context::<Model>();
    let search = RwSignal::new(String::new());
    // The chosen chats, while choosing some to export.
    let selected = RwSignal::new(None::<Vec<String>>);
    let renaming = RwSignal::new(None::<ConversationSummary>);
    let deleting = RwSignal::new(None::<ConversationSummary>);
    let close = move || model.drawer.set(false);
    let found = move || {
        let wanted = search.get().trim().to_lowercase();
        let mut chats = model.conversations.get();
        chats.retain(|c| c.title.to_lowercase().contains(&wanted));
        chats
    };
    let nothing = move || match model.conversations.with(Vec::is_empty) {
        true => Some("Your chats will be here."),
        false => found().is_empty().then_some("No chat has this in its title."),
    };
    let choosing = move || selected.with(Option::is_some);
    let export = move |_| {
        model.exporting.set(selected.get_untracked());
        close();
    };
    let place = move |screen, icon, name: &'static str| {
        view! {
            <button on:click=move |_| model.go(screen)>
                <Icon path=icon />
                {name}
            </button>
        }
    };
    view! {
        <button class="scrim" aria-label="Close" on:click=move |_| close()></button>
        <nav class="drawer" aria-label="Conversations">
            <button
                class="primary large"
                on:click=move |_| {
                    model.open_conversation(None);
                    close();
                }
            >
                <Icon path=icons::PLUS size=20 />
                "New chat"
            </button>
            <label class="search">
                <Icon path=icons::SEARCH size=20 />
                <input type="search" aria-label="Search chats by title" placeholder="Search titles"
                    autocomplete="off" enterkeyhint="search" bind:value=search />
            </label>
            <div class="row heading">
                <h2>"Chats"</h2>
                <Show when=move || model.conversations.with(|c| !c.is_empty())>
                    <button
                        class="link"
                        on:click=move |_| selected.update(|s| *s = if s.is_some() { None } else { Some(Vec::new()) })
                    >
                        {move || if choosing() { "Cancel" } else { "Select" }}
                    </button>
                </Show>
            </div>
            <div class="scroll list">
                <p class="quiet none">{nothing}</p>
                <For each=found key=|c| (c.id.clone(), c.updated_at, c.title.clone()) let:chat>
                    <Row chat selected renaming deleting />
                </For>
            </div>
            <Show
                when=choosing
                fallback=move || {
                    view! {
                        <div class="places">
                            {place(Screen::Skills, icons::SKILL, "Skills")}
                            {place(Screen::Agents, icons::AGENT, "Agents")}
                            {place(Screen::Models, icons::MODELS, "Models")}
                            {place(Screen::Settings, icons::SETTINGS, "Settings")}
                        </div>
                    }
                }
            >
                <button
                    class="primary large"
                    disabled=move || selected.with(|s| s.as_ref().is_none_or(Vec::is_empty))
                    on:click=export
                >
                    {move || match selected.with(|s| s.as_ref().map_or(0, Vec::len)) {
                        0 => "Choose chats to export".to_owned(),
                        n => format!("Export {}", count(n, "chat")),
                    }}
                </button>
            </Show>
        </nav>
        {move || renaming.get().map(|chat| view! { <Rename chat close=move || renaming.set(None) /> })}
        {move || deleting.get().map(|chat| view! { <Delete chat close=move || deleting.set(None) /> })}
    }
}

/// A chat. Swiping it aside shows what else you can do with it.
#[component]
fn Row(
    chat: ConversationSummary,
    selected: RwSignal<Option<Vec<String>>>,
    renaming: RwSignal<Option<ConversationSummary>>,
    deleting: RwSignal<Option<ConversationSummary>>,
) -> impl IntoView {
    let model = expect_context::<Model>();
    let icon = {
        let id = chat.agent_id.clone();
        move || {
            let id = id.as_ref()?;
            model.agents.with(|a| Some(format!("{} ", a.iter().find(|a| a.id == *id)?.fields.icon)))
        }
    };
    let (title, last, when) = (chat.title.clone(), chat.last_message.clone(), time_or_day(chat.updated_at));
    let chat = StoredValue::new(chat);
    let is = move |other: &String| chat.with_value(|c| c.id == *other);
    let current = model.open.with_untracked(|o| o.as_ref().is_some_and(is));
    let choosing = move || selected.with(Option::is_some);
    let on = move || selected.with(|s| s.iter().flatten().any(is));
    let tap = move |_| {
        let id = chat.with_value(|c| c.id.clone());
        if choosing() {
            selected.update(|s| s.iter_mut().for_each(|s| flip(s, &id)));
        } else {
            model.open_conversation(Some(id));
            model.drawer.set(false);
        }
    };
    view! {
        <div class="swipe" class:still=choosing>
            <button
                class="chat"
                class:current=current
                aria-pressed=move || choosing().then(|| on().to_string())
                on:click=tap
            >
                <span class="row">
                    <span class="name">{icon} {title}</span>
                    <span class="detail">{when}</span>
                </span>
                <span class="last">{last}</span>
            </button>
            <Show
                when=choosing
                fallback=move || {
                    view! {
                        <button class="side" on:click=move |_| renaming.set(Some(chat.get_value()))>
                            <Icon path=icons::PEN size=20 />
                            "Rename"
                        </button>
                        <button class="side delete" on:click=move |_| deleting.set(Some(chat.get_value()))>
                            <Icon path=icons::TRASH size=20 />
                            "Delete"
                        </button>
                    }
                }
            >
                <i class="box" class:on=on>
                    <Icon path=icons::CHECK size=18 />
                </i>
            </Show>
        </div>
    }
}

#[component]
fn Rename(chat: ConversationSummary, close: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let model = expect_context::<Model>();
    let title = RwSignal::new(chat.title);
    let id = StoredValue::new(chat.id);
    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        model.rename_conversation(id.get_value(), title.get_untracked());
        close();
    };
    view! {
        <Dialog title="Rename this chat" close>
            <form on:submit=save>
                <input class="field" type="text" aria-label="Title" maxlength="80" autocomplete="off" bind:value=title />
                <button class="primary large" disabled=move || title.with(|t| t.trim().is_empty())>"Save"</button>
                <button class="plain" type="button" on:click=move |_| close()>"Cancel"</button>
            </form>
        </Dialog>
    }
}

#[component]
fn Delete(chat: ConversationSummary, close: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let model = expect_context::<Model>();
    let id = StoredValue::new(chat.id);
    view! {
        <Dialog title="Delete this chat?" close>
            <p class="quiet">{format!("“{}” will be gone from this phone. This can’t be undone.", chat.title)}</p>
            <button
                class="plain danger"
                on:click=move |_| {
                    model.delete_conversation(id.get_value());
                    close();
                }
            >
                "Delete chat"
            </button>
            <button class="plain" on:click=move |_| close()>"Keep it"</button>
        </Dialog>
    }
}
