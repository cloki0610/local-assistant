//! The list of skills, the page to edit one, and the notes the assistant saved.

use api::{
    DESCRIPTION_CHARS, Fit, INSTRUCTION_CHARS, MAX_STARTERS, NAME_CHARS, Note, Skill, SkillFields, Tool,
    ToolCalling,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::agents::tools_note;
use crate::app::{Model, Screen};
use crate::chat::Writing;
use crate::dialog::Dialog;
use crate::icons::{self, Icon};
use crate::page::{Page, Problem, Switch, flip};
use crate::text::{day_of, thousands};

#[component]
pub fn Skills() -> impl IntoView {
    let model = expect_context::<Model>();
    let more = RwSignal::new(None::<Skill>);
    let deleting = RwSignal::new(None::<Skill>);
    model.load_notes();
    view! {
        <Page
            title="Skills"
            action=move || {
                view! {
                    <button class="icon" aria-label="Import a skill file" on:click=move |_| model.import_skill()>
                        <Icon path=icons::IMPORT />
                    </button>
                }
            }
        >
            <p class="quiet">
                "A skill gives the assistant standing instructions and, if you like, tools to use."
            </p>
            {move || model.skills.get().into_iter().map(|skill| view! { <Row skill more /> }).collect_view()}
            <button class="pick push" on:click=move |_| model.go(Screen::Notes)>
                <Icon path=icons::of_tool("notes") />
                <span class="grow name">"Saved notes"</span>
                <span class="quiet">{move || model.notes.with(Vec::len)}</span>
                <Icon path=icons::RIGHT size=20 />
            </button>
            <button class="primary large" on:click=move |_| model.edit_skill(None, SkillFields::default())>
                <Icon path=icons::PLUS size=20 />
                "New skill"
            </button>
        </Page>
        {move || more.get().map(|skill| view! { <More skill deleting close=move || more.set(None) /> })}
        {move || deleting.get().map(|skill| view! { <Delete skill close=move || deleting.set(None) /> })}
    }
}

#[component]
fn Row(skill: Skill, more: RwSignal<Option<Skill>>) -> impl IntoView {
    let model = expect_context::<Model>();
    let SkillFields { name, description, tools, .. } = skill.fields.clone();
    let uses = tool_names(&tools, &model.tools.get());
    let icon = icons::of_skill(&skill.fields);
    let skill = StoredValue::new(skill);
    let edit = move |_| skill.with_value(|s| model.edit_skill(Some(s.id.clone()), s.fields.clone()));
    view! {
        <section class="card row agent">
            <button class="open" aria-label=format!("Edit {name}") on:click=edit>
                <Icon path=icon size=24 />
                <span class="grow">
                    <span class="name">{name.clone()}</span>
                    <span>{description}</span>
                    <span class="detail">{uses}</span>
                </span>
            </button>
            <button
                class="icon"
                aria-label=format!("More for {name}")
                on:click=move |_| more.set(Some(skill.get_value()))
            >
                <Icon path=icons::MORE />
            </button>
        </section>
    }
}

/// `Calculator, unit converter`
fn tool_names(ids: &[String], tools: &[Tool]) -> String {
    let names = tools.iter().filter(|t| ids.contains(&t.id)).map(|t| t.name.as_str());
    let mut names = names.collect::<Vec<_>>().join(", ").to_lowercase();
    match names.get_mut(..1) {
        Some(first) => first.make_ascii_uppercase(),
        None => names.push_str("No tools"),
    }
    names
}

#[component]
fn More(
    skill: Skill,
    deleting: RwSignal<Option<Skill>>,
    close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let model = expect_context::<Model>();
    let title = skill.fields.name.clone();
    let skill = StoredValue::new(skill);
    let act = move |action: fn(Model, Skill)| {
        close();
        action(model, skill.get_value());
    };
    let duplicate = |model: Model, skill: Skill| {
        let mut fields = skill.fields;
        fields.name = format!("{} copy", fields.name).chars().take(NAME_CHARS).collect();
        model.edit_skill(None, fields);
    };
    view! {
        <Dialog title close sheet=true>
            <button class="action" on:click=move |_| act(|model, s| model.edit_skill(Some(s.id), s.fields))>
                <Icon path=icons::PEN />
                "Edit"
            </button>
            <button class="action" on:click=move |_| act(duplicate)>
                <Icon path=icons::COPY />
                "Duplicate"
            </button>
            <button class="action" on:click=move |_| act(|model, s| model.export_skill(s.id))>
                <Icon path=icons::SHARE />
                "Export as a file"
            </button>
            <button
                class="action danger"
                on:click=move |_| {
                    close();
                    deleting.set(Some(skill.get_value()));
                }
            >
                <Icon path=icons::TRASH />
                "Delete"
            </button>
        </Dialog>
    }
}

#[component]
fn Delete(skill: Skill, close: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let model = expect_context::<Model>();
    let users = model.agents.with_untracked(|agents| {
        let users = agents.iter().filter(|a| a.fields.skills.contains(&skill.id));
        users.map(|a| a.fields.name.clone()).collect::<Vec<_>>()
    });
    let effect = if users.is_empty() {
        "Chats that use it become plain chats. This can’t be undone.".to_owned()
    } else {
        format!(
            "These agents use it and will lose it: {}. Chats that use it become plain chats. This can’t be undone.",
            users.join(", ")
        )
    };
    let id = StoredValue::new(skill.id);
    view! {
        <Dialog title=format!("Delete {}?", skill.fields.name) close>
            <p class="quiet">{effect}</p>
            <button
                class="plain danger"
                on:click=move |_| {
                    model.delete_skill(id.get_value());
                    close();
                }
            >
                "Delete skill"
            </button>
            <button class="plain" on:click=move |_| close()>"Keep it"</button>
        </Dialog>
    }
}

#[component]
pub fn SkillEditor() -> impl IntoView {
    let model = expect_context::<Model>();
    let Some(editing) = model.editing_skill.get_untracked() else { return ().into_any() };
    let id = StoredValue::new(editing.id);
    let is_new = id.with_value(Option::is_none);
    let fields = RwSignal::new(editing.fields);
    let trying = RwSignal::new(false);
    let saving = RwSignal::new(false);

    let runs_on = move || {
        let preferred = fields.with(|f| f.preferred_model.clone()).and_then(|id| model.catalog_model(&id));
        preferred.or_else(|| model.active_model())
    };
    let can_call = move || runs_on().is_some_and(|m| m.tool_calling != ToolCalling::None);
    let can_save = move || !saving.get() && fields.with(|f| !f.name.trim().is_empty());
    let save = move |_| {
        saving.set(true);
        spawn_local(async move {
            model.save_skill(id.get_value(), fields.get_untracked()).await;
            // The page is gone if it was saved.
            saving.try_set(false);
        });
    };
    let choices = move || {
        let chosen = fields.with_untracked(|f| f.preferred_model.clone());
        let models = model.catalog.get().map(|c| c.models).unwrap_or_default();
        models
            .into_iter()
            .filter(|m| m.fit != Fit::TooLarge || Some(&m.id) == chosen.as_ref())
            .map(|m| {
                let selected = Some(&m.id) == chosen.as_ref();
                let label = if m.installed { m.name } else { format!("{} (not downloaded)", m.name) };
                view! { <option value=m.id selected=selected>{label}</option> }
            })
            .collect_view()
    };
    let tool_row = move |tool: Tool| {
        let id = StoredValue::new(tool.id);
        let on = Signal::derive(move || id.with_value(|id| fields.with(|f| f.tools.contains(id))));
        let toggle = move || id.with_value(|id| fields.update(|f| flip(&mut f.tools, id)));
        view! {
            <div class="line" class:off=move || !can_call()>
                <Icon path=id.with_value(|id| icons::of_tool(id)) />
                <span class="grow">
                    <span class="name">{tool.name.clone()}</span>
                    <span class="detail">{tool.about}</span>
                </span>
                <Switch label=tool.name on toggle />
            </div>
        }
    };
    let starter_row = move |at: usize| {
        let text = move || fields.with(|f| f.starters.get(at).cloned().unwrap_or_default());
        view! {
            <div class="row">
                <input
                    class="field"
                    type="text"
                    autocomplete="off"
                    aria-label=format!("Starter prompt {}", at + 1)
                    prop:value=text
                    on:input:target=move |ev| {
                        let typed = ev.target().value();
                        fields.update(|f| f.starters.get_mut(at).into_iter().for_each(|s| *s = typed.clone()));
                    }
                />
                <button
                    class="icon quiet"
                    aria-label=format!("Remove starter prompt {}", at + 1)
                    on:click=move |_| fields.update(|f| drop(f.starters.remove(at)))
                >
                    <Icon path=icons::CLOSE size=20 />
                </button>
            </div>
        }
    };
    let starters = Memo::new(move |_| fields.with(|f| f.starters.len()));

    view! {
        <Page
            title=if is_new { "New skill" } else { "Edit skill" }
            class="editor"
            action=move || view! { <button class="link" disabled=move || !can_save() on:click=save>"Save"</button> }
        >
            <label>
                <span class="label row">
                    "Name"
                    <span class="detail">
                        {move || fields.with(|f| f.name.chars().count())} " of " {NAME_CHARS}
                    </span>
                </span>
                <input
                    class="field"
                    type="text"
                    autocomplete="off"
                    maxlength=NAME_CHARS
                    prop:value=move || fields.with(|f| f.name.clone())
                    on:input:target=move |ev| fields.update(|f| f.name = ev.target().value())
                />
            </label>
            <label>
                <span class="label">"Short description"</span>
                <input
                    class="field"
                    type="text"
                    autocomplete="off"
                    maxlength=DESCRIPTION_CHARS
                    prop:value=move || fields.with(|f| f.description.clone())
                    on:input:target=move |ev| fields.update(|f| f.description = ev.target().value())
                />
            </label>
            <label>
                <span class="label row">
                    "Instructions"
                    <span class="detail">
                        {move || thousands(fields.with(|f| f.instructions.chars().count()))} " of "
                        {thousands(INSTRUCTION_CHARS)}
                    </span>
                </span>
                <textarea
                    class="field"
                    rows="5"
                    maxlength=INSTRUCTION_CHARS
                    placeholder="What should the assistant do, and how?"
                    prop:value=move || fields.with(|f| f.instructions.clone())
                    on:input:target=move |ev| fields.update(|f| f.instructions = ev.target().value())
                ></textarea>
            </label>
            <section>
                <h2 class="label row">"Tools" <span class="detail">"Optional"</span></h2>
                {move || runs_on().and_then(tools_note)}
                <div class="card lines">
                    {move || model.tools.get().into_iter().map(tool_row).collect_view()}
                </div>
            </section>
            <label>
                <span class="label row">"Preferred model" <span class="detail">"Optional"</span></span>
                <span class="select">
                    <select
                        class="field"
                        on:change:target=move |ev| {
                            let id = ev.target().value();
                            fields.update(|f| f.preferred_model = Some(id).filter(|id| !id.is_empty()));
                        }
                    >
                        <option value="" selected=fields.with_untracked(|f| f.preferred_model.is_none())>
                            "Use the active model"
                        </option>
                        {choices}
                    </select>
                    <Icon path=icons::DOWN size=20 />
                </span>
            </label>
            <section>
                <h2 class="label row">
                    "Starter prompts" <span class="detail">{starters} " of " {MAX_STARTERS}</span>
                </h2>
                {move || (0..starters.get()).map(starter_row).collect_view()}
                <Show when=move || starters.get() < MAX_STARTERS>
                    <button class="plain" on:click=move |_| fields.update(|f| f.starters.push(String::new()))>
                        <Icon path=icons::PLUS size=20 />
                        "Add a prompt"
                    </button>
                </Show>
            </section>
            <button
                class="plain"
                disabled=move || model.active_model().is_none()
                on:click=move |_| trying.set(true)
            >
                <Icon path=icons::PLAY size=18 />
                "Try it out"
            </button>
        </Page>
        <Show when=move || trying.get()>
            <TryOut fields close=move || trying.set(false) />
        </Show>
    }
    .into_any()
}

/// One message to the skill as it is now. Nothing of it is saved.
#[component]
fn TryOut(fields: RwSignal<SkillFields>, close: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let model = expect_context::<Model>();
    let first = fields.with_untracked(|f| f.starters.first().cloned().unwrap_or_default());
    let text = RwSignal::new(first);
    let working = move || model.tryout.with(|r| r.as_ref().is_some_and(|r| !r.done));
    model.tryout.set(None);
    let close = move || {
        if working() {
            model.stop();
        }
        model.tryout.set(None);
        close();
    };
    let send = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        model.try_skill(fields.get_untracked(), text.get_untracked());
    };
    view! {
        <Dialog title="Try it out" close sheet=true>
            <p class="quiet">"This isn’t kept in your chats. Notes the skill saves are kept."</p>
            <form on:submit=send>
                <textarea class="field" rows="2" aria-label="Message" placeholder="Message"
                    prop:value=text on:input:target=move |ev| text.set(ev.target().value())></textarea>
                <Show
                    when=working
                    fallback=move || {
                        view! {
                            <button
                                class="primary large"
                                disabled=move || text.with(|t| t.trim().is_empty())
                                    || model.reply.with(Option::is_some)
                            >
                                "Send"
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
            {move || model.error.get().map(|error| view! { <Problem error /> })}
            {move || model.tryout.get().map(|reply| view! { <Writing reply /> })}
            <button class="plain" on:click=move |_| close()>"Done"</button>
        </Dialog>
    }
}

#[component]
pub fn Notes() -> impl IntoView {
    let model = expect_context::<Model>();
    let deleting = RwSignal::new(None::<Note>);
    model.load_notes();
    let row = move |note: Note| {
        let (title, when) = (note.title.clone(), day_of(note.created_at));
        // Short notes often have a title that says it all.
        let body = Some(note.body.clone()).filter(|b| *b != title);
        let delete = move |_| deleting.set(Some(note.clone()));
        view! {
            <section class="card">
                <div class="row">
                    <h2>{title.clone()}</h2>
                    <span class="detail">{when}</span>
                </div>
                <div class="row">
                    <p class="quiet body">{body}</p>
                    <button class="icon small" aria-label=format!("Delete {title}") on:click=delete>
                        <Icon path=icons::TRASH size=20 />
                    </button>
                </div>
            </section>
        }
    };
    view! {
        <Page title="Saved notes">
            <p class="quiet">"Notes the assistant saved for you. They stay on this phone."</p>
            {move || model.notes.get().into_iter().map(row).collect_view()}
            <Show when=move || model.notes.with(Vec::is_empty)>
                <p class="quiet">"There are none yet. Start a chat with the Notes skill and ask it to save one."</p>
            </Show>
        </Page>
        {move || {
            let close = move || deleting.set(None);
            deleting.get().map(|note| {
                let id = StoredValue::new(note.id);
                view! {
                    <Dialog title="Delete this note?" close>
                        <p class="quiet">
                            {format!("“{}” will be gone from this phone. This can’t be undone.", note.title)}
                        </p>
                        <button
                            class="plain danger"
                            on:click=move |_| {
                                model.delete_note(id.get_value());
                                close();
                            }
                        >
                            "Delete note"
                        </button>
                        <button class="plain" on:click=move |_| close()>"Keep it"</button>
                    </Dialog>
                }
            })
        }}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_names_its_tools() {
        let tool = |id: &str, name: &str| Tool { id: id.into(), name: name.into(), about: String::new() };
        let tools = [tool("a", "Calculator"), tool("b", "Unit converter")];
        assert_eq!(tool_names(&["b".into(), "a".into()], &tools), "Calculator, unit converter");
        assert_eq!(tool_names(&[], &tools), "No tools");
    }
}
