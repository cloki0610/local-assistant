//! Calls to the Rust core, and events from it.

use api::{AppError, ErrorCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = invoke, catch)]
    async fn tauri_invoke(command: &str, args: JsValue) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "event"], js_name = listen, catch)]
    async fn tauri_listen(event: &str, handler: &Closure<dyn FnMut(JsValue)>) -> Result<JsValue, JsValue>;
}

/// Tauri expects argument names in camelCase.
pub async fn call<T: DeserializeOwned>(command: &str, args: &impl Serialize) -> Result<T, AppError> {
    let args = serde_wasm_bindgen::to_value(args).map_err(internal)?;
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

fn internal(e: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorCode::Internal, e.to_string())
}
