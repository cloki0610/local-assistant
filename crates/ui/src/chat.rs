use api::{Agent, ConfirmEvent, EngineStatus, Message, Role, Skill, ToolUse};
use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

use crate::app::{Model, Reply, Screen};
use crate::dialog::Dialog;
use crate::drawer::Drawer;
use crate::icons::{self, Icon};
use crate::markdown;
use crate::page::Problem;
use crate::setup::DISCLAIMER;

/// Keep following the reply while the end is at most this far below the screen.
const FOLLOW_PX: i32 = 120;
const MESSAGE_BOX: &str = "message-box";

#[component]
pub fn Chat() -> impl IntoView {
    let model = expect_context::<Model>();
    let choosing = RwSignal::new(false);
    let model_name = move || model.answering_model().map_or_else(|| "No model".to_owned(), |m| m.name);
    let name = move || {
        model
            .open_agent()
            .map_or_else(model_name, |a| format!("{} {}", a.fields.icon, a.fields.name).trim().to_owned())
    };
    let tap_name = move |_| match model.open_agent() {
        Some(agent) => model.edit(Some(agent)),
        None if model.installed_models().is_empty() => model.go(Screen::Picker),
        None => choosing.set(true),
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
            EngineStatus::Ready | EngineStatus::Unloaded => "On this phone".to_owned(),
            EngineStatus::Error => "Not loaded".to_owned(),
        }
    };
    let export = move |_| model.exporting.set(model.open.get_untracked().map(|id| vec![id]));
    view! {
        <div class="screen">
            <header class="bar">
                <button class="icon" aria-label="Open conversations" on:click=move |_| model.drawer.set(true)>
                    <Icon path=icons::MENU />
                </button>
                <button class="title" on:click=tap_name>
                    <span class="name">
                        {name}
                        <Show when=move || model.agent.with(Option::is_none)>
                            <Icon path=icons::DOWN size=18 />
                        </Show>
                    </span>
                    <span class="status" role="status">{status}</span>
                </button>
                <button
                    class="icon"
                    aria-label="Export this chat"
                    disabled=move || model.open.with(Option::is_none) || model.reply.with(Option::is_some)
                    on:click=export
                >
                    <Icon path=icons::SHARE />
                </button>
            </header>
            {move || {
                model
                    .open_skill()
                    .map(|s| {
                        let label = format!("Skill: {}. Change skill", s.fields.name);
                        view! {
                            <button class="chip" aria-label=label on:click=move |_| choosing.set(true)>
                                <Icon path=icons::of_skill(&s.fields) size=16 />
                                {s.fields.name}
                                <Icon path=icons::DOWN size=16 />
                            </button>
                        }
                    })
            }}
            <Messages />
            <Composer />
        </div>
        <Show when=move || model.drawer.get()>
            <Drawer />
        </Show>
        <Show when=move || choosing.get()>
            <ModelAndSkill close=move || choosing.set(false) />
        </Show>
    }
}

/// Which model answers, and which skill it follows.
#[component]
fn ModelAndSkill(close: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let model = expect_context::<Model>();
    let current = model.skill.get_untracked();
    let skill = move |id: Option<String>, name: String, about: String| {
        let chosen = id == current;
        let choose = move |_| {
            model.choose_skill(id.clone());
            close();
        };
        view! { <Choice name about chosen choose /> }
    };
    let skills = move || {
        let none = skill.clone()(None, "No skill".into(), "Plain chat".into());
        let rest = model
            .skills
            .get()
            .into_iter()
            .map(|s| skill.clone()(Some(s.id), s.fields.name, s.fields.description));
        view! {
            {none}
            {rest.collect_view()}
        }
    };
    let models = move || {
        let row = |m: api::CatalogItem| {
            let choose = move |_| {
                if !m.active {
                    model.use_model(m.id.clone());
                }
                close();
            };
            view! { <Choice name=m.name about=m.description chosen=m.active choose /> }
        };
        model.installed_models().into_iter().map(row).collect_view()
    };
    let other = move || {
        model.open_skill().and_then(|_| {
            let answering = model.answering_model()?;
            (!answering.active)
                .then(|| view! { <p class="detail">{format!("This skill prefers {}.", answering.name)}</p> })
        })
    };
    view! {
        <Dialog title="Model and skill" close sheet=true>
            <h3 class="label">"Model"</h3>
            {models}
            {other}
            <button
                class="link"
                on:click=move |_| {
                    close();
                    model.go(Screen::Models);
                }
            >
                "Manage models"
            </button>
            <h3 class="label">"Skill"</h3>
            {skills}
        </Dialog>
    }
}

#[component]
fn Choice(
    name: String,
    about: String,
    chosen: bool,
    choose: impl Fn(leptos::ev::MouseEvent) + 'static,
) -> impl IntoView {
    view! {
        <button class="pick" class:chosen=chosen aria-pressed=chosen.to_string() on:click=choose>
            <span class="grow">
                <span class="name">{name}</span>
                <span class="detail">{about}</span>
            </span>
            {chosen.then(|| view! { <Icon path=icons::CHECK size=20 /> })}
        </button>
    }
}

#[component]
fn Messages() -> impl IntoView {
    let model = expect_context::<Model>();
    let list = NodeRef::<html::Main>::new();
    // The reply whose sheet with more actions is open.
    let more = RwSignal::new(None::<Message>);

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
                <NewChat />
            </Show>
            <For each=saved key=|m| m.id.clone() let:message>
                <Bubble message more />
            </For>
            {move || reply.get().map(|reply| view! { <Writing reply /> })}
            {move || model.error.get().map(|error| view! { <Problem error /> })}
            {move || {
                model.engine.get().error.filter(|_| model.error.with(Option::is_none))
                    .map(|error| view! { <Problem error /> })
            }}
        </main>
        {move || more.get().map(|message| view! { <ReplyActions message close=move || more.set(None) /> })}
    }
}

#[component]
pub fn Writing(reply: Reply) -> impl IntoView {
    let working = !reply.done && reply.question.is_none();
    view! {
        {reply.tools.into_iter().map(|tool| view! { <ToolCard tool /> }).collect_view()}
        {reply.question.map(|question| view! { <Question question /> })}
        <article class="reply writing" aria-label="Reply being written">
            <div class="markdown" inner_html=markdown::to_html(&reply.text)></div>
            {working.then(|| view! { <i class="cursor" aria-hidden="true"></i> })}
        </article>
    }
}

#[component]
fn Bubble(message: Message, more: RwSignal<Option<Message>>) -> impl IntoView {
    let model = expect_context::<Model>();
    if let Some(tool) = message.tool {
        return view! { <ToolCard tool /> }.into_any();
    }
    let text = StoredValue::new(message.content.clone());
    let copy = move |_| model.copy(text.get_value());
    if message.role == Role::User {
        return view! {
            <div class="my-row">
                <button class="icon small" aria-label="Copy message" on:click=copy>
                    <Icon path=icons::COPY size=18 />
                </button>
                <article class="mine" aria-label="You">{message.content}</article>
            </div>
        }
        .into_any();
    }
    let id = message.id.clone();
    let last = move || {
        model.reply.with(Option::is_none) && model.messages.with(|m| m.last().is_some_and(|m| m.id == id))
    };
    let html = markdown::to_html(&message.content);
    let stopped = message.stopped;
    let message = StoredValue::new(message);
    let open_more = move || more.set(Some(message.get_value()));
    view! {
        <article
            class="reply"
            aria-label="Reply"
            on:contextmenu=move |ev| {
                // Holding a reply does this on Android.
                ev.prevent_default();
                open_more();
            }
        >
            <div class="markdown" inner_html=html></div>
            {stopped.then(|| view! { <span class="badge">"Stopped"</span> })}
            <div class="actions">
                <button class="icon small" aria-label="Copy reply" on:click=copy>
                    <Icon path=icons::COPY size=20 />
                </button>
                <Show when=last>
                    <button class="icon small" aria-label="Regenerate reply" on:click=move |_| model.regenerate()>
                        <Icon path=icons::AGAIN size=20 />
                    </button>
                </Show>
                <button class="icon small" aria-label="More for this reply" on:click=move |_| open_more()>
                    <Icon path=icons::MORE size=20 />
                </button>
            </div>
        </article>
    }
    .into_any()
}

#[component]
fn ReplyActions(message: Message, close: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let model = expect_context::<Model>();
    let last = model.reply.with_untracked(Option::is_none)
        && model.messages.with_untracked(|m| m.last().is_some_and(|m| m.id == message.id));
    let text = StoredValue::new(message.content);
    let act = move |action: fn(Model, String)| {
        close();
        action(model, text.get_value());
    };
    view! {
        <Dialog title="This reply" close sheet=true>
            <button class="action" on:click=move |_| act(Model::copy)>
                <Icon path=icons::COPY />
                "Copy"
            </button>
            {last
                .then(|| {
                    view! {
                        <button class="action" on:click=move |_| act(|model, _| model.regenerate())>
                            <Icon path=icons::AGAIN />
                            "Regenerate"
                        </button>
                    }
                })}
            <button class="action" on:click=move |_| act(Model::report)>
                <Icon path=icons::WARNING />
                <span class="grow">
                    <span class="name">"Report"</span>
                    <span class="detail">
                        "Opens an email to the developer with this reply in it. Nothing is sent unless you press Send."
                    </span>
                </span>
            </button>
        </Dialog>
    }
}

#[component]
fn NewChat() -> impl IntoView {
    let model = expect_context::<Model>();
    let starters = move || {
        let starter = |text: String| {
            view! {
                <button class="pick" on:click={
                    let text = text.clone();
                    move |_| model.write(text.clone())
                }>
                    <span class="grow">{text.clone()}</span>
                </button>
            }
        };
        model.open_skill().map(|s| s.fields.starters.into_iter().map(starter).collect_view())
    };
    let skill = move |Skill { id, fields }: Skill| {
        view! {
            <button class="pick" on:click=move |_| model.choose_skill(Some(id.clone()))>
                <Icon path=icons::of_skill(&fields) />
                <span class="grow">
                    <span class="name">{fields.name}</span>
                    <span class="detail">{fields.description}</span>
                </span>
                <Icon path=icons::RIGHT size=20 />
            </button>
        }
    };
    view! {
        <div class="empty">
            <h1>"What do you need?"</h1>
            <p class="lead">"Ask anything below. It works in airplane mode too."</p>
            {starters}
            <Show when=move || model.agent.with(Option::is_none) && model.skill.with(Option::is_none)>
                <Show when=move || model.skills.with(|s| !s.is_empty())>
                    <h2 class="label">"Or start with a skill"</h2>
                    {move || model.skills.get().into_iter().map(skill).collect_view()}
                </Show>
                <YourAgents />
            </Show>
        </div>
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
fn Composer() -> impl IntoView {
    let model = expect_context::<Model>();
    let text = model.draft;
    let writing = move || model.reply.with(Option::is_some);
    let placeholder = move || {
        model
            .open_agent()
            .map_or_else(|| "Message, or / for a skill".to_owned(), |a| format!("Message {}", a.fields.name))
    };
    // What follows a "/" at the start looks for a skill by its name.
    let wanted = move || {
        if model.agent.with(Option::is_some) {
            return None;
        }
        text.with(|t| t.strip_prefix('/').map(str::to_lowercase))
    };
    let matches = move || {
        wanted().map(|wanted| {
            let mut skills = model.skills.get();
            skills.retain(|s| s.fields.name.to_lowercase().contains(&wanted));
            skills
        })
    };
    let choose = move |id: String| {
        model.choose_skill(Some(id));
        model.write(String::new());
    };
    let can_send = move || {
        model.engine.with(|e| e.status) != EngineStatus::Loading
            && !model.installed_models().is_empty()
            && !writing()
            && text.with(|t| !t.trim().is_empty())
    };
    let send = move || {
        if let Some(first) = matches().and_then(|m| m.into_iter().next()) {
            choose(first.id);
        } else if can_send() {
            let message = text.get_untracked().trim().to_owned();
            text.set(String::new());
            model.send(message);
        }
    };
    // The box grows with the text.
    let field = NodeRef::<html::Textarea>::new();
    Effect::new(move |_| {
        text.track();
        if let Some(el) = field.get() {
            let el: &web_sys::HtmlElement = &el;
            let _ = el.set_attribute("style", "height: 0");
            let _ = el.set_attribute("style", &format!("height: {}px", el.scroll_height()));
        }
    });
    let on_key = move |ev: leptos::ev::KeyboardEvent| {
        // While a keyboard composes a word, Enter belongs to it.
        if ev.key() == "Enter" && !ev.shift_key() && !ev.is_composing() {
            ev.prevent_default();
            send();
        }
    };
    let row = move |Skill { id, fields }: Skill| {
        view! {
            <button class="pick" type="button" on:click=move |_| choose(id.clone())>
                <Icon path=icons::of_skill(&fields) />
                <span class="grow name">{fields.name}</span>
            </button>
        }
    };
    view! {
        <footer>
            {move || {
                matches()
                    .filter(|m| !m.is_empty())
                    .map(|m| view! { <div class="suggestions">{m.into_iter().map(row).collect_view()}</div> })
            }}
            <form
                class="composer"
                on:submit=move |ev| {
                    ev.prevent_default();
                    send();
                }
            >
                <textarea id=MESSAGE_BOX rows="1" aria-label="Message" placeholder=placeholder enterkeyhint="send"
                    autocomplete="off" node_ref=field prop:value=text on:keydown=on_key
                    on:input:target=move |ev| text.set(ev.target().value())></textarea>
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

/// Puts the cursor at the end of the message box.
pub fn focus_message_box() {
    let field = document().get_element_by_id(MESSAGE_BOX);
    if let Some(field) = field.and_then(|el| el.dyn_into::<web_sys::HtmlTextAreaElement>().ok()) {
        let _ = field.focus();
        let end = field.value().encode_utf16().count() as u32;
        let _ = field.set_selection_range(end, end);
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
