//! Parts that most screens share.

use api::{AppError, ErrorCode, Role};
use leptos::prelude::*;

use crate::app::{Model, Screen};
use crate::icons::{self, Icon};

/// A screen with a title and a way back.
#[component]
pub fn Page(
    title: &'static str,
    /// A button at the end of the title bar.
    #[prop(optional, into)]
    action: ViewFn,
    #[prop(optional)] class: &'static str,
    children: Children,
) -> impl IntoView {
    let model = expect_context::<Model>();
    view! {
        <div class="screen">
            <header class="bar">
                <button class="icon" aria-label="Back" on:click=move |_| model.back()>
                    <Icon path=icons::BACK />
                </button>
                <h1>{title}</h1>
                <span class="end">{move || action.run()}</span>
            </header>
            <main class=format!("scroll page {class}")>
                {move || model.error.get().map(|error| view! { <Problem error /> })}
                {children()}
            </main>
        </div>
    }
}

/// What went wrong, and a way out of it.
#[component]
pub fn Problem(error: AppError) -> impl IntoView {
    let model = expect_context::<Model>();
    let (icon, title) = match error.code {
        ErrorCode::OutOfMemory => (icons::WARNING, "Not enough memory"),
        ErrorCode::Load => (icons::MODELS, "This model file can’t be opened"),
        ErrorCode::Context => (icons::WARNING, "Message too long"),
        ErrorCode::Export => (icons::FILE, "Couldn’t save the file"),
        ErrorCode::Network => (icons::WIFI, "No connection"),
        ErrorCode::Storage => (icons::STORAGE, "Not enough space"),
        ErrorCode::NoModel | ErrorCode::Busy | ErrorCode::Internal => (icons::WARNING, ""),
    };
    let text = match error.code {
        ErrorCode::OutOfMemory => "Your chat is safe. Try a smaller model.".to_owned(),
        ErrorCode::Load => "Deleting it and downloading it again usually fixes this.".to_owned(),
        ErrorCode::Export => "Your chat hasn’t changed.".to_owned(),
        _ => error.message,
    };
    let edit = move || {
        let last = model
            .messages
            .with_untracked(|m| m.iter().rev().find(|m| m.role == Role::User).map(|m| m.content.clone()));
        model.error.set(None);
        model.write(last.unwrap_or_default());
    };
    let way_out = match error.code {
        ErrorCode::OutOfMemory | ErrorCode::NoModel => Some(
            view! {
                <button class="primary" on:click=move |_| model.go(Screen::Picker)>"Choose a model"</button>
            }
            .into_any(),
        ),
        ErrorCode::Load => Some(
            view! {
                <button class="plain" on:click=move |_| model.replace_model()>"Delete and download again"</button>
            }
            .into_any(),
        ),
        ErrorCode::Context => {
            Some(view! { <button class="plain" on:click=move |_| edit()>"Edit message"</button> }.into_any())
        }
        ErrorCode::Export => Some(
            view! { <button class="plain" on:click=move |_| model.try_export_again()>"Try again"</button> }
                .into_any(),
        ),
        _ => None,
    };
    view! {
        <section class="card problem" role="alert">
            <Icon path=icon size=24 />
            <div class="grow">
                {(!title.is_empty()).then(|| view! { <h2>{title}</h2> })}
                <p>{text}</p>
                {way_out}
            </div>
        </section>
    }
}

#[component]
pub fn Switch(
    #[prop(into)] label: String,
    #[prop(into)] on: Signal<bool>,
    toggle: impl Fn() + 'static,
) -> impl IntoView {
    view! {
        <button class="switch" role="switch" aria-label=label aria-checked=move || on.get().to_string()
            on:click=move |_| toggle()>
            <i></i>
        </button>
    }
}

/// Adds an entry to a list, or takes it out.
pub fn flip(list: &mut Vec<String>, id: &str) {
    match list.iter().position(|x| x == id) {
        Some(at) => drop(list.remove(at)),
        None => list.push(id.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::flip;

    #[test]
    fn a_second_tap_undoes_the_first() {
        let mut list = vec!["a".to_owned()];
        flip(&mut list, "b");
        assert_eq!(list, ["a", "b"]);
        flip(&mut list, "a");
        assert_eq!(list, ["b"]);
    }
}
