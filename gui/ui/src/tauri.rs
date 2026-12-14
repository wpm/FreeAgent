//! The desktop app's side of the conversation: its commands and events,
//! through the `window.__TAURI__` object Tauri puts in the page
//! (`withGlobalTauri` in gui/tauri.conf.json).

use js_sys::{Object, Reflect};
use serde::Serialize;
use serde::de::DeserializeOwned;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = invoke, catch)]
    async fn invoke_js(command: &str, args: JsValue) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "event"], js_name = listen, catch)]
    async fn listen_js(
        event: &str,
        handler: &Closure<dyn FnMut(JsValue)>,
    ) -> Result<JsValue, JsValue>;
}

/// Whether the page is inside the desktop app, not a plain browser.
pub fn available() -> bool {
    Reflect::get(&js_sys::global(), &"__TAURI__".into()).is_ok_and(|tauri| !tauri.is_undefined())
}

/// Calls a command of the desktop app, which takes no arguments. A failure
/// is the app's own message.
pub async fn invoke<T: DeserializeOwned>(command: &str) -> Result<T, String> {
    call(command, Object::new().into()).await
}

/// Calls a command of the desktop app with `args`, an object whose fields
/// are the command's arguments. A failure is the app's own message.
pub async fn invoke_with<T: DeserializeOwned>(
    command: &str,
    args: &impl Serialize,
) -> Result<T, String> {
    // Plain objects, not JavaScript maps, as Tauri sends the arguments as
    // JSON.
    let args = args
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|e| e.to_string())?;
    call(command, args).await
}

async fn call<T: DeserializeOwned>(command: &str, args: JsValue) -> Result<T, String> {
    let value = invoke_js(command, args)
        .await
        .map_err(|e| e.as_string().unwrap_or_else(|| format!("{e:?}")))?;
    serde_wasm_bindgen::from_value(value).map_err(|e| e.to_string())
}

/// Calls `handler` with the payload of every `event` the desktop app emits,
/// for as long as the page lives.
pub async fn listen<T: DeserializeOwned + 'static>(
    event: &'static str,
    handler: impl Fn(T) + 'static,
) {
    let closure = Closure::<dyn FnMut(JsValue)>::new(move |raw: JsValue| {
        let payload = Reflect::get(&raw, &"payload".into()).unwrap_or(JsValue::UNDEFINED);
        match serde_wasm_bindgen::from_value(payload) {
            Ok(payload) => handler(payload),
            Err(e) => leptos::logging::error!("bad {event} payload: {e}"),
        }
    });
    if let Err(e) = listen_js(event, &closure).await {
        leptos::logging::error!("could not listen for {event}: {e:?}");
    }
    // The page listens until it closes.
    closure.forget();
}
