use api::{INSTRUCTION_CHARS, MAX_TEMPERATURE, Settings, Theme};
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::app::{APP_NAME, Model, Screen};
use crate::icons::{self, Icon};
use crate::ipc;
use crate::models::storage_used;
use crate::page::Page;
use crate::setup::WifiOnly;
use crate::text::{gigabytes, license, thousands};

#[component]
pub fn SettingsScreen() -> impl IntoView {
    let model = expect_context::<Model>();
    let get = move |read: fn(&Settings) -> String| {
        move || model.settings.with(|s| s.as_ref().map(read).unwrap_or_default())
    };
    let theme = move |theme: Theme, name: &'static str| {
        let on = move || model.settings.with(|s| s.as_ref().is_some_and(|s| s.theme == theme));
        view! {
            <button role="radio" aria-checked=move || on().to_string()
                on:click=move |_| model.change_settings(|s| s.theme = theme)>
                {name}
            </button>
        }
    };
    view! {
        <Page title="Settings" class="settings">
            <h2 class="label">"Replies"</h2>
            <section class="card">
                <label>
                    <span class="label">"Instructions for every chat"</span>
                    <textarea class="field" rows="3" maxlength=INSTRUCTION_CHARS
                        placeholder="Such as: Keep answers short and use plain words."
                        prop:value=get(|s| s.system_prompt.clone())
                        on:input:target=move |ev| {
                            model.change_settings(|s| s.system_prompt = ev.target().value());
                        }
                    ></textarea>
                </label>
                <label>
                    <span class="label row">
                        "Temperature" <strong>{get(|s| format!("{:.1}", s.temperature))}</strong>
                    </span>
                    <input type="range" min="0" max=MAX_TEMPERATURE step="0.1"
                        prop:value=get(|s| s.temperature.to_string())
                        on:input:target=move |ev| {
                            if let Ok(new) = ev.target().value().parse() {
                                model.change_settings(|s| s.temperature = new);
                            }
                        }
                    />
                    <span class="detail">"Lower is steadier. Higher is more varied."</span>
                </label>
                <label>
                    <span class="label row">
                        "Longest reply" <strong>{get(|s| format!("{} tokens", thousands(s.max_tokens as usize)))}</strong>
                    </span>
                    <input type="range" min="128" max="2048" step="128"
                        prop:value=get(|s| s.max_tokens.to_string())
                        on:input:target=move |ev| {
                            if let Ok(new) = ev.target().value().parse() {
                                model.change_settings(|s| s.max_tokens = new);
                            }
                        }
                    />
                    <span class="detail">{get(|s| format!("About {} words in English.", words(s.max_tokens)))}</span>
                </label>
            </section>
            <h2 class="label">"Downloads"</h2>
            <WifiOnly label="Wi-Fi only" />
            <h2 class="label">"Theme"</h2>
            <div class="card segments" role="radiogroup" aria-label="Theme">
                {theme(Theme::System, "System")}
                {theme(Theme::Light, "Light")}
                {theme(Theme::Dark, "Dark")}
            </div>
            <h2 class="label">"This phone"</h2>
            <section class="card lines">
                <button class="line" on:click=move |_| model.go(Screen::Models)>
                    <span class="grow name">"Models"</span>
                    <span class="quiet">{move || format!("{} used", gigabytes(storage_used(model)))}</span>
                    <Icon path=icons::RIGHT size=20 />
                </button>
                <button class="line" on:click=move |_| model.go(Screen::About)>
                    <span class="grow name">"About and licenses"</span>
                    <Icon path=icons::RIGHT size=20 />
                </button>
            </section>
        </Page>
    }
}

/// English takes about four tokens for three words.
fn words(tokens: u32) -> String {
    thousands((tokens * 3 / 4 / 50 * 50) as usize)
}

#[component]
pub fn About() -> impl IntoView {
    let model = expect_context::<Model>();
    let row = |name: String, license: &'static str| {
        view! {
            <div class="line">
                <span class="grow name">{name}</span>
                <span class="quiet">{license}</span>
            </div>
        }
    };
    let software = [
        ("llama.cpp", "MIT"),
        ("Tauri", "MIT, Apache 2.0"),
        ("Leptos", "MIT"),
        ("Atkinson Hyperlegible, Noto", "OFL 1.1"),
        ("Lucide icons", "ISC"),
    ];
    view! {
        <Page title="About" class="settings">
            <h2 class="big">{APP_NAME}</h2>
            <p class="quiet">"Version " {env!("CARGO_PKG_VERSION")}</p>
            <p>
                "Your chats, notes and skills stay on this phone. The app goes online only to get models from Hugging Face and to refresh the model list."
            </p>
            <Show when=move || !model.installed_models().is_empty()>
                <h2 class="label">"Models on this phone"</h2>
                <section class="card lines">
                    {move || {
                        model.installed_models().into_iter().map(|m| row(m.name, license(&m.license))).collect_view()
                    }}
                </section>
            </Show>
            <h2 class="label">"Open-source software"</h2>
            <section class="card lines">
                {software.map(|(name, license)| row(name.into(), license)).collect_view()}
                <button class="line" on:click=move |_| model.go(Screen::Licenses)>
                    <span class="grow name">"All software licenses"</span>
                    <Icon path=icons::RIGHT size=20 />
                </button>
            </section>
        </Page>
    }
}

#[component]
pub fn Licenses() -> impl IntoView {
    let text = RwSignal::new(String::new());
    spawn_local(async move {
        // The screen may be gone by the time it is read.
        text.try_set(ipc::asset("licenses.txt").await.unwrap_or_else(|| "The list can’t be opened.".into()));
    });
    view! {
        <Page title="Software licenses">
            <pre class="licenses">{text}</pre>
        </Page>
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tokens_are_told_in_words() {
        assert_eq!(super::words(1024), "750");
        assert_eq!(super::words(2048), "1,500");
    }
}
