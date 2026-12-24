mod app;
mod chat;
mod download;
mod icons;
mod ipc;
mod markdown;
mod setup;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(app::App);
}
