//! Moving through the window by keyboard.
//!
//! The page moves the focus on Tab itself. The webview on macOS skips
//! buttons and menus unless the reader has turned on a system setting, and
//! none of them keeps the focus inside a window drawn over the page.

use wasm_bindgen::JsCast;
use web_sys::{Document, Element, HtmlElement, HtmlInputElement, KeyboardEvent};

/// Marks a window drawn over the page. The last one in the page is on top,
/// and Tab stays in it.
pub const OVER: &str = "over";

fn document() -> Option<Document> {
    web_sys::window()?.document()
}

/// Puts the focus on the element that `selector` finds, if there is one.
pub fn focus(selector: &str) {
    let found = document().and_then(|d| d.query_selector(selector).ok()?);
    if let Some(element) = found.and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
        let _ = element.focus();
    }
}

/// Presses the button that `selector` finds, if it can be pressed.
pub fn press(selector: &str) {
    let found = document().and_then(|d| d.query_selector(selector).ok()?);
    if let Some(button) = found.and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
        button.click();
    }
}

/// Selects what `node` says and puts it on the clipboard. Returns whether
/// it is there; if not, it is still selected, for the reader to copy.
///
/// This is the old way to copy, which the browser allows in answer to any
/// click or key. The new one needs a permission some webviews never give.
pub fn copy(node: &web_sys::Node) -> bool {
    let selection = web_sys::window().and_then(|w| w.get_selection().ok()?);
    let selected = selection.is_some_and(|s| s.select_all_children(node).is_ok());
    let page = document().and_then(|d| d.dyn_into::<web_sys::HtmlDocument>().ok());
    selected && page.is_some_and(|page| page.exec_command("copy").unwrap_or(false))
}

/// The element that has the focus.
pub fn focused() -> Option<HtmlElement> {
    document()?.active_element()?.dyn_into().ok()
}

/// Moves the focus on Tab, and back on Shift+Tab, through the window on
/// top, from its end to its start again.
pub fn on_tab(event: &KeyboardEvent) {
    if event.key() != "Tab" || event.ctrl_key() || event.alt_key() || event.meta_key() {
        return;
    }
    event.prevent_default();
    let stops = stops();
    let focused = focused();
    let at = stops.iter().position(|stop| Some(stop) == focused.as_ref());
    if let Some(next) = step(at, stops.len(), event.shift_key()) {
        let _ = stops[next].focus();
        // As a browser does when Tab brings it to a field of one line.
        if let Some(input) = stops[next].dyn_ref::<HtmlInputElement>() {
            input.select();
        }
    }
}

/// Which of `count` stops comes after the one `at` now, or before it if
/// `back`, wrapping around.
fn step(at: Option<usize>, count: usize, back: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match (at, back) {
        (None, false) => 0,
        (None | Some(0), true) => last,
        (Some(at), true) => at - 1,
        (Some(at), false) if at == last => 0,
        (Some(at), false) => at + 1,
    })
}

/// Everything in the window on top that Tab stops at, in order.
fn stops() -> Vec<HtmlElement> {
    let Some(document) = document() else {
        return Vec::new();
    };
    let windows = all(&document.query_selector_all(&format!(".{OVER}")));
    let found = match windows.last() {
        Some(window) => window.query_selector_all(STOPS),
        None => document.query_selector_all(STOPS),
    };
    all(&found)
        .into_iter()
        .filter_map(|element| element.dyn_into::<HtmlElement>().ok())
        // What is not drawn has no parent to be placed in.
        .filter(|element| element.tab_index() >= 0 && element.offset_parent().is_some())
        .collect()
}

const STOPS: &str =
    "a[href], button:enabled, select:enabled, input:enabled, textarea:enabled, [tabindex]";

fn all(found: &Result<web_sys::NodeList, wasm_bindgen::JsValue>) -> Vec<Element> {
    let Ok(found) = found else { return Vec::new() };
    (0..found.length())
        .filter_map(|i| found.item(i)?.dyn_into().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn steps_wrap_around_and_start_at_an_end() {
        let steps = |back| [None, Some(0), Some(1), Some(2)].map(|at| step(at, 3, back));
        assert_eq!(steps(false), [Some(0), Some(1), Some(2), Some(0)]);
        assert_eq!(steps(true), [Some(2), Some(2), Some(0), Some(1)]);
        assert_eq!(step(None, 0, false), None);
        assert_eq!(step(Some(0), 1, true), Some(0));
    }
}
