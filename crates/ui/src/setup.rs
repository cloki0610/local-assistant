//! Welcome and model picker.

use api::{CatalogItem, DownloadState, Fit};
use leptos::prelude::*;

use crate::app::{APP_NAME, Model, Screen};
use crate::chat::Problem;
use crate::download::percent;
use crate::icons::{self, Icon};

pub const DISCLAIMER: &str = "AI answers can be wrong. Check important ones.";

#[component]
pub fn Welcome() -> impl IntoView {
    let model = expect_context::<Model>();
    view! {
        <main class="screen welcome">
            <p class="app-name">{APP_NAME}</p>
            <div class="picture" aria-hidden="true">
                <div class="phone">
                    <i class="mine"></i>
                    <i></i>
                    <i></i>
                    <i class="writing"></i>
                    <i class="field"></i>
                </div>
            </div>
            <h1>"An assistant that lives on your phone"</h1>
            <p class="lead">"It runs on your phone. Nothing you type leaves it."</p>
            <button class="primary large" on:click=move |_| model.screen.set(Screen::Picker)>
                "Get started"
            </button>
            <p class="hint centered">{DISCLAIMER}</p>
        </main>
    }
}

#[component]
pub fn Picker() -> impl IntoView {
    let model = expect_context::<Model>();
    let back = move |_| {
        model.screen.set(if model.active_model().is_some() { Screen::Chat } else { Screen::Welcome });
    };
    let of_fit = move |too_large: bool| {
        model.catalog.with(|c| {
            c.iter()
                .flat_map(|c| &c.models)
                .filter(|m| (m.fit == Fit::TooLarge) == too_large)
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    let ram = move || model.catalog.with(|c| c.as_ref().map_or(0, |c| c.ram_bytes / 1_000_000_000));
    view! {
        <div class="screen">
            <header class="bar">
                <button class="icon" aria-label="Back" on:click=back>
                    <Icon path=icons::BACK />
                </button>
                <h1>"Choose a model"</h1>
                <span class="icon"></span>
            </header>
            <main class="scroll picker">
                <p class="quiet">
                    "Your phone has " {ram}
                    " GB of memory. The bar shows how much of it each model fills. Up to the first mark is best, past the second is too much."
                </p>
                <p class="notice">
                    "For now, downloads use any connection, including mobile data, and need the app open."
                </p>
                {move || model.error.get().map(|error| view! { <Problem error /> })}
                {move || of_fit(false).into_iter().map(|m| view! { <ModelCard item=m /> }).collect_view()}
                {move || of_fit(true).into_iter().map(|m| view! { <TooLarge item=m /> }).collect_view()}
            </main>
        </div>
    }
}

#[component]
fn ModelCard(item: CatalogItem) -> impl IntoView {
    let recommended = item.fit == Fit::Recommended;
    let percent = item.ram_percent;
    view! {
        <section class="card">
            <div class="row">
                <h2>{item.name.clone()}</h2>
                <span class="badge" class:best=recommended>
                    {recommended.then(|| view! { <Icon path=icons::CHECK size=14 /> })}
                    {if recommended { "Recommended" } else { "OK" }}
                </span>
            </div>
            <p>{item.description}</p>
            <div class="meter" role="img" aria-label=format!("Uses {percent:.0}% of this phone's memory")>
                <i style=format!("width: {percent:.1}%")></i>
            </div>
            <div class="row">
                <p class="detail">
                    {gigabytes(item.size_bytes)} " · needs " {item.min_ram_gb} " GB RAM" <br />
                    {license(&item.license)} " license"
                </p>
                {if item.active {
                    view! { <span class="badge">"In use"</span> }.into_any()
                } else {
                    view! { <CardButton id=item.id name=item.name installed=item.installed /> }.into_any()
                }}
            </div>
        </section>
    }
}

#[component]
fn CardButton(id: String, name: String, installed: bool) -> impl IntoView {
    let model = expect_context::<Model>();
    let key = StoredValue::new(id);
    let download = Memo::new(move |_| key.with_value(|id| model.download(id)));
    let label = move || match download.get() {
        _ if installed => "Use".to_owned(),
        None => "Download".to_owned(),
        Some(d) if d.state == DownloadState::Failed => "See problem".to_owned(),
        Some(d) => format!("{}%", percent(&d)),
    };
    let tap = move |_| match download.get_untracked() {
        _ if installed => model.use_model(key.get_value()),
        None => model.start_download(key.get_value()),
        Some(_) => model.show_download(key.get_value()),
    };
    view! {
        <button class="primary" aria-label=move || format!("{}, {name}", label()) on:click=tap>
            {label}
        </button>
    }
}

#[component]
fn TooLarge(item: CatalogItem) -> impl IntoView {
    view! {
        <section class="row too-large">
            <div>
                <h2>{item.name}</h2>
                <p class="detail">
                    {gigabytes(item.size_bytes)} " · needs " {item.min_ram_gb} " GB RAM · " {license(&item.license)}
                </p>
            </div>
            <span class="badge">"Too large"</span>
        </section>
    }
}

pub fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

fn license(id: &str) -> &'static str {
    match id {
        "apache-2.0" => "Apache 2.0",
        "mit" => "MIT",
        _ => "Unknown",
    }
}
