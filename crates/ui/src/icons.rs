//! Icons from Lucide (https://lucide.dev, ISC license).

use leptos::prelude::*;

pub const MENU: &str = "M4 5h16M4 12h16M4 19h16";
pub const BACK: &str = "m15 18-6-6 6-6";
pub const SEND: &str = "m5 12 7-7 7 7M12 19V5";
pub const PLUS: &str = "M5 12h14M12 5v14";
pub const CHECK: &str = "M20 6 9 17l-5-5";
pub const CLOSE: &str = "M18 6 6 18M6 6l12 12";
pub const PAUSE: &str = "M8 5v14M16 5v14";
pub const PLAY: &str = "M6 4v16l13-8z";
pub const STOP: &str = "M7 5h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z";

#[component]
pub fn Icon(path: &'static str, #[prop(default = 22)] size: u32) -> impl IntoView {
    view! {
        <svg aria-hidden="true" width=size height=size viewBox="0 0 24 24" fill="none" stroke="currentColor"
            stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <path d=path />
        </svg>
    }
}
