use leptos::html;
use leptos::prelude::*;

use crate::app::Model;

/// A question over the page, or a sheet from the bottom of it. The browser's
/// own dialog keeps the focus inside and tells screen readers about it.
#[component]
pub fn Dialog(
    #[prop(into)] title: String,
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
    // Lets the phone's back button close it.
    let model = expect_context::<Model>();
    let callback = Callback::new(move |()| close());
    model.dialogs.update(|d| d.push(callback));
    on_cleanup(move || {
        model.dialogs.update(|d| {
            d.pop();
        });
    });
    let label = title.clone();
    // A tap on the dialog itself, not on something in it, is a tap outside: it has no padding.
    let outside = move |ev: leptos::ev::MouseEvent| {
        if ev.target() == ev.current_target() {
            close();
        }
    };
    view! {
        <dialog
            node_ref=dialog
            class:sheet=sheet
            aria-label=label
            on:click=outside
            on:cancel=move |ev: leptos::ev::Event| {
                ev.prevent_default();
                close();
            }
        >
            <div class="inside">
                <h2>{title}</h2>
                {children()}
            </div>
        </dialog>
    }
}
