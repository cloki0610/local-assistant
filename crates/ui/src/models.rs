//! The models on this phone, and looking for others.

use api::{AppError, CatalogItem, Fit, Repo, RepoFile, ToolCalling};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;

use crate::app::{Model, Screen};
use crate::dialog::Dialog;
use crate::download::percent;
use crate::icons::{self, Icon};
use crate::ipc;
use crate::page::{Page, Problem};
use crate::text::{gigabytes, license, thousands};

/// All the models on this phone together, in bytes.
pub fn storage_used(model: Model) -> u64 {
    model.installed_models().iter().map(|m| m.size_bytes).sum()
}

#[component]
pub fn Models() -> impl IntoView {
    let model = expect_context::<Model>();
    let deleting = RwSignal::new(None::<CatalogItem>);
    let coming = move || {
        let row = |d: api::Download| {
            let name = model.catalog_model(&d.model_id).map(|m| m.name);
            let done = percent(&d);
            view! {
                <button class="pick" on:click=move |_| model.show_download(d.model_id.clone())>
                    <span class="grow">
                        <span class="name">{name}</span>
                        <span class="detail">{format!("Downloading, {done}%")}</span>
                    </span>
                    <Icon path=icons::RIGHT size=20 />
                </button>
            }
        };
        model.downloads.get().into_iter().map(row).collect_view()
    };
    view! {
        <Page title="Models">
            {move || {
                model.installed_models().into_iter().map(|item| view! { <Installed item deleting /> }).collect_view()
            }}
            {coming}
            <p class="quiet fact">
                <Icon path=icons::STORAGE />
                {move || format!("Models use {} of this phone’s storage", gigabytes(storage_used(model)))}
            </p>
            <button class="pick push" on:click=move |_| model.go(Screen::Browse)>
                <Icon path=icons::SEARCH />
                <span class="grow">
                    <span class="name">"Browse Hugging Face"</span>
                    <span class="detail">"Find more open models"</span>
                </span>
                <Icon path=icons::RIGHT size=20 />
            </button>
            <button class="primary large" on:click=move |_| model.go(Screen::Picker)>
                <Icon path=icons::PLUS size=20 />
                "Add a model"
            </button>
        </Page>
        {move || {
            let close = move || deleting.set(None);
            deleting.get().map(|item| {
                let id = StoredValue::new(item.id);
                view! {
                    <Dialog title=format!("Delete {}?", item.name) close>
                        <p class="quiet">
                            {format!(
                                "This frees {}. Your chats stay as they are, and you can download it again.",
                                gigabytes(item.size_bytes),
                            )}
                        </p>
                        <button
                            class="plain danger"
                            on:click=move |_| {
                                model.delete_model(id.get_value());
                                close();
                            }
                        >
                            "Delete model"
                        </button>
                        <button class="plain" on:click=move |_| close()>"Keep it"</button>
                    </Dialog>
                }
            })
        }}
    }
}

#[component]
fn Installed(item: CatalogItem, deleting: RwSignal<Option<CatalogItem>>) -> impl IntoView {
    let model = expect_context::<Model>();
    let tools = match item.tool_calling {
        ToolCalling::Native => "tools",
        ToolCalling::Basic => "simple tools",
        ToolCalling::None => "no tools",
    };
    let active = item.active;
    let item = StoredValue::new(item);
    let loading =
        move || model.switching.with(|s| s.as_ref().is_some_and(|s| item.with_value(|i| i.id == *s)));
    let name = item.with_value(|i| i.name.clone());
    view! {
        <section class="card">
            <div class="row">
                <h2>{name.clone()}</h2>
                {active
                    .then(|| {
                        view! {
                            <span class="badge best">
                                <Icon path=icons::CHECK size=14 />
                                "Active"
                            </span>
                        }
                    })}
            </div>
            <p class="detail">{item.with_value(|i| gigabytes(i.size_bytes))} " · " {tools}</p>
            <div class="buttons">
                {(!active)
                    .then(|| {
                        view! {
                            <button
                                class="primary"
                                aria-label=format!("Use {name}")
                                disabled=move || model.switching.with(Option::is_some)
                                on:click=move |_| model.use_model(item.with_value(|i| i.id.clone()))
                            >
                                {move || if loading() { "Loading" } else { "Use this model" }}
                            </button>
                        }
                    })}
                <button
                    class="plain danger"
                    aria-label=format!("Delete {name}")
                    on:click=move |_| deleting.set(Some(item.get_value()))
                >
                    <Icon path=icons::TRASH size=20 />
                    "Delete"
                </button>
            </div>
        </section>
    }
}

/// Shown over any screen when a model arrives while another one is in use:
/// first whether to switch, then whether to delete the old one.
#[component]
pub fn NewModel() -> impl IntoView {
    let model = expect_context::<Model>();
    let old = RwSignal::new(None::<CatalogItem>);
    let ask_switch = move || {
        let close = move || model.arrived.set(None);
        let new = model.catalog_model(&model.arrived.get()?)?;
        let active = untrack(move || model.active_model())?;
        let (keep, before) = (format!("Keep {}", active.name), StoredValue::new(active));
        let id = StoredValue::new(new.id);
        Some(view! {
            <Dialog title="Switch to the new model?" close>
                <p class="quiet">
                    {format!("{} is downloaded and checked. Your chats stay as they are.", new.name)}
                </p>
                <button
                    class="primary large"
                    on:click=move |_| {
                        model.use_model(id.get_value());
                        close();
                        old.set(Some(before.get_value()));
                    }
                >
                    {format!("Switch to {}", new.name)}
                </button>
                <button class="plain" on:click=move |_| close()>{keep}</button>
            </Dialog>
        })
    };
    let ask_delete = move || {
        // Only once the new model works.
        let item = old.get().filter(|_| model.switching.with(Option::is_none))?;
        if model.active_model()?.id == item.id {
            return None;
        }
        let close = move || old.set(None);
        let id = StoredValue::new(item.id);
        Some(view! {
            <Dialog title=format!("Delete {} to free {}?", item.name, gigabytes(item.size_bytes)) close>
                <p class="quiet">"You can keep both and switch between them any time."</p>
                <button
                    class="plain danger"
                    on:click=move |_| {
                        model.delete_model(id.get_value());
                        close();
                    }
                >
                    {format!("Delete {}", item.name)}
                </button>
                <button class="plain" on:click=move |_| close()>"Keep both"</button>
            </Dialog>
        })
    };
    view! {
        {ask_switch}
        {ask_delete}
    }
}

#[derive(Clone)]
enum Found<T> {
    Nothing,
    Looking,
    Here(Vec<T>),
}

#[component]
pub fn Browse() -> impl IntoView {
    let model = expect_context::<Model>();
    let words = RwSignal::new(String::new());
    let repos = RwSignal::new(Found::<Repo>::Nothing);
    let chosen = RwSignal::new(None::<String>);
    let search = move || {
        if words.with_untracked(|w| w.trim().is_empty()) {
            return;
        }
        model.error.set(None);
        repos.set(Found::Looking);
        spawn_local(async move {
            let result: Result<Vec<Repo>, AppError> =
                ipc::call("hf_search", json!({ "query": words.get_untracked() })).await;
            // The user may have left the screen.
            match result {
                Ok(found) => drop(repos.try_set(Found::Here(found))),
                Err(e) => {
                    if repos.try_set(Found::Nothing).is_none() {
                        model.error.set(Some(e));
                    }
                }
            }
        });
    };
    let row = move |repo: Repo| {
        let (author, name) = repo.id.split_once('/').unwrap_or(("", &repo.id));
        let about =
            format!("{author} · {} · {} downloads", license(&repo.license), thousands_of(repo.downloads));
        let name = name.to_owned();
        view! {
            <button class="pick" on:click=move |_| chosen.set(Some(repo.id.clone()))>
                <span class="grow">
                    <span class="name">{name}</span>
                    <span class="detail">{about}</span>
                </span>
                <Icon path=icons::RIGHT size=20 />
            </button>
        }
    };
    let results = move || match repos.get() {
        Found::Nothing => ().into_any(),
        Found::Looking => view! { <p class="quiet" role="status">"Looking"</p> }.into_any(),
        Found::Here(list) if list.is_empty() => {
            view! { <p class="quiet">"No open model with this name fits this phone."</p> }.into_any()
        }
        Found::Here(list) => list.into_iter().map(row).collect_view().into_any(),
    };
    view! {
        <Page title="Browse Hugging Face">
            <p class="quiet">
                "Models with an open license that fit this phone. We haven’t tried them, so some may not work well."
            </p>
            <form
                class="search"
                on:submit=move |ev| {
                    ev.prevent_default();
                    search();
                }
            >
                <Icon path=icons::SEARCH size=20 />
                <input type="search" aria-label="Search models" placeholder="Search models, such as Qwen"
                    autocomplete="off" enterkeyhint="search" bind:value=words />
            </form>
            {results}
        </Page>
        {move || chosen.get().map(|repo| view! { <Files repo close=move || chosen.set(None) /> })}
    }
}

/// The versions of a model, from small and rough to large and exact.
#[component]
fn Files(repo: String, close: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let model = expect_context::<Model>();
    let files = RwSignal::new(Found::<RepoFile>::Looking);
    let problem = RwSignal::new(None::<AppError>);
    let title = repo.split('/').next_back().unwrap_or_default().to_owned();
    let repo = StoredValue::new(repo);
    spawn_local(async move {
        let result = ipc::call("hf_files", json!({ "repo": repo.get_value() })).await;
        match result {
            Ok(found) => drop(files.try_set(Found::Here(found))),
            Err(e) => {
                files.try_set(Found::Nothing);
                problem.try_set(Some(e));
            }
        }
    });
    let row = move |f: RepoFile| {
        let about = match f.fit {
            Fit::Recommended => "Recommended",
            Fit::Ok => "OK",
            Fit::TooLarge => "Too large",
        };
        let file = StoredValue::new(f.file);
        view! {
            <button
                class="pick"
                disabled=f.fit == Fit::TooLarge
                on:click=move |_| {
                    close();
                    spawn_local(model.download_found(repo.get_value(), file.get_value()));
                }
            >
                <span class="grow">
                    <span class="name">{f.quant}</span>
                    <span class="detail">{gigabytes(f.size_bytes)} " · " {about}</span>
                </span>
                "Download"
            </button>
        }
    };
    view! {
        <Dialog title close sheet=true>
            {move || problem.get().map(|error| view! { <Problem error /> })}
            {move || match files.get() {
                Found::Nothing => ().into_any(),
                Found::Looking => view! { <p class="quiet" role="status">"Looking"</p> }.into_any(),
                Found::Here(list) if list.is_empty() => {
                    view! { <p class="quiet">"It has no file this app can use."</p> }.into_any()
                }
                Found::Here(list) => {
                    view! {
                        <p class="quiet">"The same model in several sizes. Larger files answer a little better."</p>
                        {list.into_iter().map(row).collect_view()}
                    }
                        .into_any()
                }
            }}
            <button class="plain" on:click=move |_| close()>"Cancel"</button>
        </Dialog>
    }
}

fn thousands_of(n: u64) -> String {
    match n {
        0..1_000_000 => thousands(n as usize),
        _ => format!("{:.1} million", n as f64 / 1e6),
    }
}
