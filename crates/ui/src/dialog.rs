use leptos::html;
use leptos::prelude::*;

/// A question over the page, or a sheet from the bottom of it. The browser's
/// own dialog keeps the focus inside and tells screen readers about it.
#[component]
pub fn Dialog(
    title: String,
    /// Called when the user dismisses it without choosing.
    close: impl Fn() + Copy + Send + Sync + 'static,
    #[prop(optional)] sheet: bool,
    children: Children,
) -> impl IntoView {
    let dialog = NodeRef::<html::Dialog>::new();
    Effect::new(move |_| {
        if let Some(el) = dialog.get() {
            let _ = el.show_modal();
        }
    });
    let label = title.clone();
    view! {
        <dialog
            node_ref=dialog
            class:sheet=sheet
            aria-label=label
            on:cancel=move |ev: leptos::ev::Event| {
                ev.prevent_default();
                close();
            }
        >
            <h2>{title}</h2>
            {children()}
        </dialog>
    }
}
