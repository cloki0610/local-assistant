mod agents;
mod app;
mod chat;
mod dialog;
mod download;
mod drawer;
mod export;
mod icons;
#[cfg(not(test))]
mod ipc;
#[cfg(test)]
#[path = "testing.rs"]
mod ipc;
mod markdown;
mod models;
mod page;
mod settings;
mod setup;
mod skills;
mod text;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(app::App);
}
