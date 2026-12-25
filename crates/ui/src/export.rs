use api::ExportFormat;
use leptos::prelude::*;

use crate::app::Model;
use crate::dialog::Dialog;
use crate::icons::{self, Icon};

/// Shown over any screen while there are chats to export.
#[component]
pub fn ExportSheet() -> impl IntoView {
    let model = expect_context::<Model>();
    let close = move || model.exporting.set(None);
    let iphone = window().navigator().user_agent().is_ok_and(|a| a.contains("iPhone") || a.contains("iPad"));
    let place = if iphone {
        "Saved to this app’s folder in Files, then you can share it."
    } else {
        "You choose where to save it."
    };
    move || {
        let ids = StoredValue::new(model.exporting.get()?);
        let title = match ids.with_value(Vec::len) {
            1 => "Export this chat".to_owned(),
            n => format!("Export {n} chats"),
        };
        let row = move |format, icon, name: &'static str, about: &'static str| {
            view! {
                <button
                    class="pick"
                    on:click=move |_| {
                        model.export(ids.get_value(), format);
                        close();
                    }
                >
                    <Icon path=icon />
                    <span class="grow">
                        <span class="name">{name}</span>
                        <span class="detail">{about}</span>
                    </span>
                    <Icon path=icons::RIGHT size=20 />
                </button>
            }
        };
        Some(view! {
            <Dialog title close sheet=true>
                <p class="quiet">{place}</p>
                {row(ExportFormat::Markdown, icons::FILE, "Markdown", "Plain text you can edit anywhere")}
                {row(ExportFormat::Pdf, icons::PRINT, "PDF", "Laid out pages, ready to print")}
                {row(ExportFormat::Excel, icons::TABLE, "Excel", "One row for each message")}
                <button class="plain" on:click=move |_| close()>"Cancel"</button>
            </Dialog>
        })
    }
}
