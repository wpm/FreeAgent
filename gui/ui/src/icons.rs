//! The toolbar's icons, drawn in the text color.
//!
//! The shapes are from [Lucide](https://lucide.dev), Copyright (c) 2026
//! Lucide Icons and Contributors, used under the ISC license: "Permission
//! to use, copy, modify, and/or distribute this software for any purpose
//! with or without fee is hereby granted, provided that the above
//! copyright notice and this permission notice appear in all copies."

use leptos::prelude::*;

/// One icon: what goes inside its `svg` element, on a 24 by 24 grid.
#[derive(Clone, Copy)]
pub struct Icon(&'static str);

/// Load: an open folder.
pub const LOAD: Icon = Icon(
    r#"<path d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"/>"#,
);

/// Run: a triangle.
pub const RUN: Icon = Icon(
    r#"<path d="M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z"/>"#,
);

/// Stop: a square.
pub const STOP: Icon = Icon(r#"<rect width="18" height="18" x="3" y="3" rx="2"/>"#);

/// Settings: a gear.
pub const SETTINGS: Icon = Icon(
    r#"<path d="M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915"/><circle cx="12" cy="12" r="3"/>"#,
);

/// Copy: two sheets.
pub const COPY: Icon = Icon(
    r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#,
);

/// Copied: a check mark.
pub const COPIED: Icon = Icon(r#"<path d="M20 6 9 17l-5-5"/>"#);

/// A toolbar button that shows an icon. Its label names it for assistive
/// technology, and its tooltip can say more, such as why it is disabled.
#[component]
pub fn IconButton(
    /// The button's id in the page.
    id: &'static str,
    #[prop(into)] icon: Signal<Icon>,
    #[prop(into)] label: Signal<&'static str>,
    #[prop(into)] tooltip: Signal<&'static str>,
    #[prop(into, optional)] disabled: Signal<bool>,
    on_click: impl Fn() + 'static,
) -> impl IntoView {
    view! {
        <button
            id=id
            class="icon"
            title=tooltip
            aria-label=label
            disabled=disabled
            on:click=move |_| on_click()
        >
            <svg
                width="20"
                height="20"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
                inner_html=move || icon.get().0
            ></svg>
        </button>
    }
}
