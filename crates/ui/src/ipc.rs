//! Calls to the Rust core, and events from it and from the browser.
//! Tests use `testing` in its place, so a function added here is needed there too.

use std::time::Duration;

use api::{AppError, ErrorCode};
use leptos::prelude::{document, set_timeout, window_event_listener};
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = invoke, catch)]
    async fn tauri_invoke(command: &str, args: JsValue) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "event"], js_name = listen, catch)]
    async fn tauri_listen(event: &str, handler: &Closure<dyn FnMut(JsValue)>) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "app"], js_name = onBackButtonPress, catch)]
    async fn tauri_on_back_button(handler: &Closure<dyn FnMut()>) -> Result<JsValue, JsValue>;
}

/// Tauri expects argument names in camelCase.
pub async fn call<T: DeserializeOwned>(command: &str, args: serde_json::Value) -> Result<T, AppError> {
    let args = args.serialize(&serde_wasm_bindgen::Serializer::json_compatible()).map_err(internal)?;
    match tauri_invoke(command, args).await {
        Ok(value) => serde_wasm_bindgen::from_value(value).map_err(internal),
        // Our commands reject with an AppError; Tauri itself rejects with a string.
        Err(e) => Err(serde_wasm_bindgen::from_value(e.clone())
            .unwrap_or_else(|_| internal(e.as_string().unwrap_or_else(|| format!("{e:?}"))))),
    }
}

/// Listens for the rest of the app's life. Resolves once the listener is in place.
pub async fn listen<T: DeserializeOwned + 'static>(event: &str, mut handler: impl FnMut(T) + 'static) {
    let handler = Closure::new(move |event: JsValue| {
        let payload = js_sys::Reflect::get(&event, &"payload".into()).unwrap_or(JsValue::UNDEFINED);
        match serde_wasm_bindgen::from_value(payload) {
            Ok(value) => handler(value),
            Err(e) => leptos::logging::error!("bad event payload: {e}"),
        }
    });
    if let Err(e) = tauri_listen(event, &handler).await {
        leptos::logging::error!("can't listen to {event}: {e:?}");
    }
    handler.forget();
}

pub fn on_android() -> bool {
    let agent = web_sys::window().and_then(|w| w.navigator().user_agent().ok());
    agent.is_some_and(|a| a.contains("Android"))
}

/// Takes over the back button for the rest of the app's life. Only Android has one.
pub async fn on_back_button(handler: impl FnMut() + 'static) {
    if !on_android() {
        return;
    }
    let handler = Closure::new(handler);
    if let Err(e) = tauri_on_back_button(&handler).await {
        leptos::logging::error!("can't use the back button: {e:?}");
    }
    handler.forget();
}

/// Tells the handler each time the app comes into view or leaves it.
pub fn on_visible(handler: impl Fn(bool) + 'static) {
    let _ = window_event_listener(leptos::ev::visibilitychange, move |_| handler(!document().hidden()));
}

pub fn later(after: Duration, then: impl FnOnce() + 'static) {
    set_timeout(then, after);
}

/// Reads a text file that comes with the page.
pub async fn asset(name: &str) -> Option<String> {
    let window = web_sys::window()?;
    let response = JsFuture::from(window.fetch_with_str(name)).await.ok()?;
    let text = response.dyn_into::<web_sys::Response>().ok()?.text().ok()?;
    JsFuture::from(text).await.ok()?.as_string()
}

fn internal(e: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::Internal, e.to_string())
}
