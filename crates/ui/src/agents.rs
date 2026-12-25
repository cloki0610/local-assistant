//! The list of agents and the page to edit one.

use api::{
    Agent, AgentFields, CatalogItem, Fit, INSTRUCTION_CHARS, MAX_SKILLS, NAME_CHARS, Skill, Tool, ToolCalling,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use unicode_segmentation::UnicodeSegmentation;

use crate::app::{Model, Screen};
use crate::chat::Problem;
use crate::dialog::Dialog;
use crate::icons::{self, Icon};
use crate::setup::gigabytes;

const ABOUT: &str =
    "An agent is your own assistant. Give it instructions, a model and skills, then chat with it any time.";
/// Above this share of the model's memory, the editor warns before saving.
const LONG_PERCENT: u32 = 25;

#[component]
pub fn Agents() -> impl IntoView {
    let model = expect_context::<Model>();
    let any = move || model.agents.with(|a| !a.is_empty());
    view! {
        <div class="screen">
            <header class="bar">
                <button class="icon" aria-label="Back" on:click=move |_| model.screen.set(Screen::Chat)>
                    <Icon path=icons::BACK />
                </button>
                <h1>"Agents"</h1>
                <span class="icon"></span>
            </header>
            <main class="scroll agents">
                <Show
                    when=any
                    fallback=|| {
                        view! {
                            <div class="empty">
                                <Icon path=icons::AGENT size=44 />
                                <h2>"Make your first agent"</h2>
                                <p class="lead">{ABOUT}</p>
                            </div>
                        }
                    }
                >
                    <p class="quiet">{ABOUT}</p>
                    {move || model.agents.get().into_iter().map(|agent| view! { <Row agent /> }).collect_view()}
                    <p class="detail">"Tap an agent to change it."</p>
                </Show>
                {move || model.error.get().map(|error| view! { <Problem error /> })}
                <button class="primary large push" on:click=move |_| model.edit(None)>
                    <Icon path=icons::PLUS size=20 />
                    "New agent"
                </button>
            </main>
        </div>
    }
}

#[component]
fn Row(agent: Agent) -> impl IntoView {
    let model = expect_context::<Model>();
    let AgentFields { name, icon, model_id, .. } = agent.fields.clone();
    let on = model_id.and_then(|id| model.catalog_model(&id));
    let missing = on.as_ref().is_some_and(|m| !m.installed);
    let extras = summary(&agent.fields, &model.skills.get());
    let agent = StoredValue::new(agent);
    view! {
        <section class="card row agent">
            <button
                class="open"
                aria-label=format!("Edit {name}")
                on:click=move |_| model.edit(Some(agent.get_value()))
            >
                <span class="emoji" aria-hidden="true">{icon}</span>
                <span class="grow">
                    <span class="name">{name.clone()}</span>
                    <span class="detail">{on.map_or_else(|| "Active model".to_owned(), |m| m.name)}</span>
                    <span class="detail">{missing.then_some("Not downloaded · ")} {extras}</span>
                </span>
            </button>
            <button
                class="primary"
                aria-label=format!("Chat with {name}")
                on:click=move |_| model.chat_with(agent.get_value())
            >
                "Chat"
            </button>
        </section>
    }
}

fn summary(fields: &AgentFields, skills: &[Skill]) -> String {
    let from_skills = tools_of(&fields.skills, skills);
    let extra = fields.extra_tools.iter().filter(|t| !from_skills.contains(t)).count();
    let count = |n: usize, what: &str| match n {
        0 => None,
        1 => Some(format!("1 {what}")),
        n => Some(format!("{n} {what}s")),
    };
    let parts = [count(fields.skills.len(), "skill"), count(extra, "extra tool")];
    let parts = parts.into_iter().flatten().collect::<Vec<_>>();
    if parts.is_empty() { "Instructions only".into() } else { parts.join(", ") }
}

fn tools_of(chosen: &[String], skills: &[Skill]) -> Vec<String> {
    skills.iter().filter(|s| chosen.contains(&s.id)).flat_map(|s| s.tools.iter().cloned()).collect()
}

/// Shown over any screen when an agent's model isn't on this phone.
#[component]
pub fn NeedsModel() -> impl IntoView {
    let model = expect_context::<Model>();
    let close = move || model.needs_model.set(None);
    move || {
        let agent = model.needs_model.get()?;
        let name = agent.fields.name;
        let id = StoredValue::new(agent.id);
        let wanted = agent.fields.model_id.and_then(|id| model.catalog_model(&id));
        let active = model.active_model();
        let title = match &wanted {
            Some(_) if active.is_some() => format!("{name} needs another model"),
            _ => format!("{name} needs a model"),
        };
        let fits = wanted.filter(|m| m.fit != Fit::TooLarge);
        let text = match (&fits, &active) {
            (Some(m), Some(a)) => format!(
                "It uses {}, which isn’t on this phone. Download it ({}), or chat now with {}.",
                m.name,
                gigabytes(m.size_bytes),
                a.name
            ),
            (Some(m), None) => {
                format!(
                    "It uses {}, which isn’t on this phone. Download it ({}).",
                    m.name,
                    gigabytes(m.size_bytes)
                )
            }
            (None, Some(a)) => {
                format!("Its model can’t run on this phone. You can chat with {} instead.", a.name)
            }
            (None, None) => "Choose a model to download first.".to_owned(),
        };
        let choose = fits.is_none() && active.is_none();
        Some(view! {
            <Dialog title close>
                <p class="quiet">{text}</p>
                {fits
                    .map(|m| {
                        let model_id = m.id;
                        view! {
                            <button
                                class="primary large"
                                on:click=move |_| {
                                    close();
                                    // It may already be on its way.
                                    if model.download(&model_id).is_some() {
                                        model.show_download(model_id.clone());
                                    } else {
                                        model.start_download(model_id.clone());
                                    }
                                }
                            >
                                {format!("Download {}", m.name)}
                            </button>
                        }
                    })}
                {active
                    .map(|a| {
                        view! {
                            <button
                                class="plain"
                                on:click=move |_| {
                                    close();
                                    model.start_chat_with(id.get_value());
                                }
                            >
                                {format!("Use {}", a.name)}
                            </button>
                        }
                    })}
                {choose
                    .then(|| {
                        view! {
                            <button
                                class="primary large"
                                on:click=move |_| {
                                    close();
                                    model.screen.set(Screen::Picker);
                                }
                            >
                                "Choose a model"
                            </button>
                        }
                    })}
                <button class="link" on:click=move |_| close()>"Cancel"</button>
            </Dialog>
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Asking {
    Skills,
    Delete,
    /// The agent fills this much of the model's memory, in percent.
    Long(u32),
}

#[component]
pub fn AgentEditor() -> impl IntoView {
    let model = expect_context::<Model>();
    let Some(editing) = model.editing.get_untracked() else { return ().into_any() };
    let id = StoredValue::new(editing.id);
    let is_new = id.with_value(Option::is_none);
    let fields = RwSignal::new(editing.fields);
    let asking = RwSignal::new(None::<Asking>);
    let saving = RwSignal::new(false);

    let runs_on =
        Memo::new(move |_| fields.with(|f| f.model_id.clone()).and_then(|id| model.catalog_model(&id)));
    let can_call = move || {
        runs_on.get().or_else(|| model.active_model()).is_some_and(|m| m.tool_calling != ToolCalling::None)
    };
    let name_chars = move || fields.with(|f| f.name.chars().count());
    let instruction_chars = move || fields.with(|f| f.instructions.chars().count());
    let can_save = move || !saving.get() && fields.with(|f| !f.name.trim().is_empty());

    let write = move || async move {
        asking.set(None);
        model.save_agent(id.get_value(), fields.get_untracked()).await;
    };
    let save = move |_| {
        saving.set(true);
        spawn_local(async move {
            let percent = model.prompt_percent(&fields.get_untracked()).await;
            if percent > LONG_PERCENT {
                asking.set(Some(Asking::Long(percent)));
            } else {
                write().await;
            }
            // The page is gone if it was saved.
            saving.try_set(false);
        });
    };

    let choices = move || {
        let chosen = fields.with_untracked(|f| f.model_id.clone());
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
    let chosen_skills = move || {
        let all = model.skills.get();
        fields.with(|f| {
            f.skills.iter().filter_map(|id| all.iter().find(|s| s.id == *id).cloned()).collect::<Vec<_>>()
        })
    };
    let skill_row = move |skill: Skill| {
        let uses = model.tools.with(|all| {
            let names = all.iter().filter(|t| skill.tools.contains(&t.id)).map(|t| t.name.to_lowercase());
            names.collect::<Vec<_>>().join(", ")
        });
        let id = skill.id;
        view! {
            <div class="line">
                <Icon path=icons::PEN />
                <span class="grow">
                    <span class="name">{skill.name.clone()}</span>
                    <span class="detail">
                        {if uses.is_empty() { skill.description } else { format!("Uses {uses}") }}
                    </span>
                </span>
                <button
                    class="icon quiet"
                    aria-label=format!("Remove {}", skill.name)
                    on:click=move |_| fields.update(|f| f.skills.retain(|s| *s != id))
                >
                    <Icon path=icons::CLOSE size=20 />
                </button>
            </div>
        }
    };
    let tool_row = move |tool: Tool| {
        let id = StoredValue::new(tool.id);
        let on = move || id.with_value(|id| fields.with(|f| f.extra_tools.contains(id)));
        let from_skill = move || {
            id.with_value(|id| fields.with(|f| model.skills.with(|s| tools_of(&f.skills, s).contains(id))))
        };
        let toggle = move |_| {
            let id = id.get_value();
            fields.update(|f| match f.extra_tools.iter().position(|t| *t == id) {
                Some(at) => drop(f.extra_tools.remove(at)),
                None => f.extra_tools.push(id),
            });
        };
        let name = tool.name.clone();
        let state = move || {
            if !can_call() {
                view! { <span class="detail">"Off"</span> }.into_any()
            } else if from_skill() {
                view! { <span class="detail">"From a skill"</span> }.into_any()
            } else {
                view! {
                    <button
                        class="switch"
                        role="switch"
                        aria-label=name.clone()
                        aria-checked=move || on().to_string()
                        on:click=toggle
                    >
                        <i></i>
                    </button>
                }
                .into_any()
            }
        };
        view! {
            <div class="line" class:off=move || !can_call()>
                <Icon path=id.with_value(|id| icons::of_tool(id)) />
                <span class="grow name">{tool.name}</span>
                {state}
            </div>
        }
    };

    view! {
        <div class="screen">
            <header class="bar">
                <button class="icon" aria-label="Back" on:click=move |_| model.close_editor()>
                    <Icon path=icons::BACK />
                </button>
                <h1>{if is_new { "New agent" } else { "Edit agent" }}</h1>
                <button class="link" disabled=move || !can_save() on:click=save>"Save"</button>
            </header>
            <main class="scroll editor">
                {move || model.error.get().map(|error| view! { <Problem error /> })}
                <div class="row">
                    <label>
                        <span class="label">"Icon"</span>
                        <input
                            class="field emoji"
                            type="text"
                            autocomplete="off"
                            aria-label="Icon, one emoji"
                            prop:value=move || fields.with(|f| f.icon.clone())
                            on:input:target=move |ev| {
                                // The newest one replaces the old one.
                                let typed = ev.target().value();
                                let icon = typed.graphemes(true).next_back().unwrap_or_default().to_owned();
                                ev.target().set_value(&icon);
                                fields.update(|f| f.icon = icon);
                            }
                        />
                    </label>
                    <label class="grow">
                        <span class="label row">
                            "Name" <span class="detail">{name_chars} " of " {NAME_CHARS}</span>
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
                </div>
                <label>
                    <span class="label row">
                        "Instructions"
                        <span class="detail">{move || thousands(instruction_chars())} " of " {thousands(INSTRUCTION_CHARS)}</span>
                    </span>
                    <textarea
                        class="field"
                        rows="4"
                        maxlength=INSTRUCTION_CHARS
                        placeholder="What should it do, and how?"
                        prop:value=move || fields.with(|f| f.instructions.clone())
                        on:input:target=move |ev| fields.update(|f| f.instructions = ev.target().value())
                    ></textarea>
                </label>
                <label>
                    <span class="label">"Model"</span>
                    <span class="select">
                        <select
                            class="field"
                            on:change:target=move |ev| {
                                let id = ev.target().value();
                                fields.update(|f| f.model_id = Some(id).filter(|id| !id.is_empty()));
                            }
                        >
                            <option value="" selected=fields.with_untracked(|f| f.model_id.is_none())>
                                "Active model"
                            </option>
                            {choices}
                        </select>
                        <Icon path=icons::DOWN size=20 />
                    </span>
                </label>
                {move || runs_on.get().and_then(tools_note)}
                <section>
                    <h2 class="label row">
                        "Skills"
                        <span class="detail">
                            {move || fields.with(|f| f.skills.len())} " of " {MAX_SKILLS}
                        </span>
                    </h2>
                    <Show when=move || fields.with(|f| !f.skills.is_empty())>
                        <div class="card lines">
                            {move || chosen_skills().into_iter().map(skill_row).collect_view()}
                        </div>
                    </Show>
                    <button class="plain" on:click=move |_| asking.set(Some(Asking::Skills))>
                        <Icon path=icons::PLUS size=20 />
                        "Add a skill"
                    </button>
                </section>
                <section>
                    <h2 class="label row">"Extra tools" <span class="detail">"Optional"</span></h2>
                    <div class="card lines">
                        {move || model.tools.get().into_iter().map(tool_row).collect_view()}
                    </div>
                </section>
                {(!is_new)
                    .then(|| {
                        view! {
                            <button class="plain danger" on:click=move |_| asking.set(Some(Asking::Delete))>
                                <Icon path=icons::TRASH size=20 />
                                "Delete agent"
                            </button>
                        }
                    })}
            </main>
        </div>
        {move || {
            let close = move || asking.set(None);
            asking
                .get()
                .map(|what| match what {
                    Asking::Skills => view! { <ChooseSkills fields close /> }.into_any(),
                    Asking::Delete => {
                        let title = format!("Delete {}?", fields.with_untracked(|f| f.name.clone()));
                        view! {
                            <Dialog title close>
                                <p class="quiet">
                                    "Your chats with it stay on this phone as plain chats. Its skills stay too. This can’t be undone."
                                </p>
                                <button
                                    class="plain danger"
                                    on:click=move |_| {
                                        close();
                                        if let Some(id) = id.get_value() {
                                            spawn_local(model.delete_agent(id));
                                        }
                                    }
                                >
                                    "Delete agent"
                                </button>
                                <button class="plain" on:click=move |_| close()>"Keep it"</button>
                            </Dialog>
                        }
                            .into_any()
                    }
                    Asking::Long(percent) => {
                        view! {
                            <Dialog title="This agent has a lot to read".to_owned() close>
                                <p class="quiet">
                                    {format!(
                                        "Its instructions, skills and tools fill {percent}% of what the model can remember, so it will forget earlier messages sooner. Shorter instructions or fewer skills will help.",
                                    )}
                                </p>
                                <button class="primary large" on:click=move |_| close()>
                                    "Go back and shorten"
                                </button>
                                <button class="plain" on:click=move |_| spawn_local(write())>
                                    "Save anyway"
                                </button>
                            </Dialog>
                        }
                            .into_any()
                    }
                })
        }}
    }
    .into_any()
}

fn tools_note(m: CatalogItem) -> Option<impl IntoView> {
    let text = match m.tool_calling {
        ToolCalling::Native => return None,
        ToolCalling::Basic => {
            format!("{} manages one simple tool call at a time. Harder tasks may fail.", m.name)
        }
        ToolCalling::None => format!(
            "{} can’t use tools. This agent will follow its instructions only. To use tools, choose a larger model.",
            m.name
        ),
    };
    Some(view! {
        <p class="notice row">
            <Icon path=icons::INFO />
            <span class="grow">{text}</span>
        </p>
    })
}

#[component]
fn ChooseSkills(
    fields: RwSignal<AgentFields>,
    close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let model = expect_context::<Model>();
    let row = move |skill: Skill| {
        let id = StoredValue::new(skill.id);
        let on = move || id.with_value(|id| fields.with(|f| f.skills.contains(id)));
        let full = move || !on() && fields.with(|f| f.skills.len() >= MAX_SKILLS);
        let toggle = move |_| {
            let id = id.get_value();
            fields.update(|f| match f.skills.iter().position(|s| *s == id) {
                Some(at) => drop(f.skills.remove(at)),
                None => f.skills.push(id),
            });
        };
        view! {
            <button
                class="pick"
                role="checkbox"
                aria-checked=move || on().to_string()
                disabled=full
                on:click=toggle
            >
                <span class="grow">
                    <span class="name">{skill.name}</span>
                    <span class="detail">{skill.description}</span>
                </span>
                <i class="box">{move || on().then(|| view! { <Icon path=icons::CHECK size=18 /> })}</i>
            </button>
        }
    };
    view! {
        <Dialog title="Choose skills".to_owned() close sheet=true>
            <p class="quiet">"Up to 5. The agent follows them all, in the order you add them."</p>
            {move || model.skills.get().into_iter().map(row).collect_view()}
            <button class="primary large" on:click=move |_| close()>"Done"</button>
        </Dialog>
    }
}

fn thousands(n: usize) -> String {
    if n < 1000 { n.to_string() } else { format!("{},{:03}", n / 1000, n % 1000) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_counts_a_tool_only_if_no_skill_brings_it() {
        let skill = |id: &str, tools: &[&str]| Skill {
            id: id.into(),
            name: String::new(),
            description: String::new(),
            tools: tools.iter().map(|t| t.to_string()).collect(),
        };
        let skills = [skill("sums", &["calculator"]), skill("notes", &["notes"])];
        let list = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let agent = |s: &[&str], t: &[&str]| AgentFields {
            skills: list(s),
            extra_tools: list(t),
            ..Default::default()
        };
        assert_eq!(summary(&agent(&[], &[]), &skills), "Instructions only");
        assert_eq!(
            summary(&agent(&["sums", "notes"], &["calculator", "date_time"]), &skills),
            "2 skills, 1 extra tool"
        );
        assert_eq!(thousands(4000), "4,000");
    }
}
