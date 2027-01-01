//! Easier reading (GitHub issue 457):
//!
//! - The nav and the rail of an item page fold away, with a button and a
//!   key: `[` for the nav, `]` for the rail. The browser keeps the choice.
//! - The reading view of an item (`/items/{code}?view=read`) shows the title
//!   and the content only, over the whole window, with zoom. `Esc` closes it.
//! - A click on an image or a diagram of a text shows it large, with zoom
//!   and pan.

use aurora_dark::components::Button;
use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::hooks::use_navigate;
use wasm_bindgen::JsCast;

use super::item::markdown;

const NAV_KEY: &str = "kairos.navHidden";
const RAIL_KEY: &str = "kairos.railHidden";
const ZOOM_KEY: &str = "kairos.readingZoom";

/// The sizes of the text of the reading view, in percent.
const TEXT_ZOOM: [u32; 8] = [80, 100, 115, 130, 150, 175, 200, 250];
const TEXT_ZOOM_START: u32 = 115;

/// The bounds of the scale of an image.
const IMAGE_MIN: f64 = 0.5;
const IMAGE_MAX: f64 = 8.0;

/// The next size of the text, larger or smaller. Pure, host-tested.
fn step_zoom(now: u32, larger: bool) -> u32 {
    let next = if larger {
        TEXT_ZOOM.iter().find(|size| **size > now)
    } else {
        TEXT_ZOOM.iter().rev().find(|size| **size < now)
    };
    next.copied().unwrap_or(now)
}

/// The scale of an image after a zoom by `factor`. Pure, host-tested.
fn scale_by(now: f64, factor: f64) -> f64 {
    (now * factor).clamp(IMAGE_MIN, IMAGE_MAX)
}

/// A side of the page that folds away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Nav,
    Rail,
}

/// The side that a key folds. No key with a modifier, and none while the
/// person types. Pure, host-tested.
fn side_of_key(key: &str, modified: bool, typing: bool) -> Option<Side> {
    if modified || typing {
        return None;
    }
    match key {
        "[" => Some(Side::Nav),
        "]" => Some(Side::Rail),
        _ => None,
    }
}

/// Which sides are folded away.
#[derive(Clone, Copy)]
pub struct Layout {
    nav_hidden: RwSignal<bool>,
    rail_hidden: RwSignal<bool>,
}

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn stored(key: &str) -> Option<String> {
    local_storage()?.get_item(key).ok().flatten()
}

fn store(key: &str, value: &str) {
    if let Some(storage) = local_storage() {
        let _ = storage.set_item(key, value);
    }
}

/// An attribute of `<html>`: the style sheet reads it.
fn mark_page(name: &str, on: bool) {
    let Some(root) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    else {
        return;
    };
    let _ = if on {
        root.set_attribute(name, "true")
    } else {
        root.remove_attribute(name)
    };
}

/// Whether the event comes from a field that takes text.
fn typing(event: &web_sys::KeyboardEvent) -> bool {
    event
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .is_some_and(|el| {
            el.closest("input, textarea, select, [contenteditable='true']")
                .ok()
                .flatten()
                .is_some()
        })
}

/// The layout of the shell: read from this browser, written on each change,
/// and folded by the keys `[` and `]`.
pub fn provide_layout() {
    let layout = Layout {
        nav_hidden: RwSignal::new(stored(NAV_KEY).as_deref() == Some("true")),
        rail_hidden: RwSignal::new(stored(RAIL_KEY).as_deref() == Some("true")),
    };
    Effect::new(move |_| {
        let (nav, rail) = (layout.nav_hidden.get(), layout.rail_hidden.get());
        store(NAV_KEY, &nav.to_string());
        store(RAIL_KEY, &rail.to_string());
        mark_page("data-kairos-nav-hidden", nav);
        mark_page("data-kairos-rail-hidden", rail);
    });
    let keys = window_event_listener(ev::keydown, move |event| {
        let modified = event.ctrl_key() || event.meta_key() || event.alt_key();
        match side_of_key(&event.key(), modified, typing(&event)) {
            Some(Side::Nav) => layout.nav_hidden.update(|v| *v = !*v),
            Some(Side::Rail) => layout.rail_hidden.update(|v| *v = !*v),
            None => {}
        }
    });
    on_cleanup(move || keys.remove());
    provide_context(layout);
}

/// The button of the top bar that folds the nav. A narrow screen has the
/// menu button of the shell, so the style sheet hides this one there.
#[component]
pub fn NavToggle() -> impl IntoView {
    let layout = expect_context::<Layout>();
    let label = move || {
        if layout.nav_hidden.get() {
            "Show the navigation ([)"
        } else {
            "Hide the navigation ([)"
        }
    };
    view! {
        <button type="button" class="kairos-navtoggle" data-testid="nav-toggle"
            title=label aria-label=label
            aria-pressed=move || layout.nav_hidden.get().to_string()
            on:click=move |_| layout.nav_hidden.update(|v| *v = !*v)
        >
            {move || if layout.nav_hidden.get() { "»" } else { "«" }}
        </button>
    }
}

/// The button of the item header that folds the rail.
#[component]
pub fn RailToggle() -> impl IntoView {
    let layout = expect_context::<Layout>();
    view! {
        <span class="kairos-railtoggle" data-testid="rail-toggle" title="Key: ]">
            <Button variant="default" size="xs"
                on_click=Callback::new(move |_| layout.rail_hidden.update(|v| *v = !*v))>
                {move || if layout.rail_hidden.get() { "Show panel" } else { "Hide panel" }}
            </Button>
        </span>
    }
}

/// The reading view of an item, over the whole window. `close_href` is the
/// page of the item.
#[component]
pub fn ReadingView(
    #[prop(into)] code: String,
    #[prop(into)] title: Signal<String>,
    #[prop(into)] content: Signal<String>,
    #[prop(into)] terms: Signal<Vec<markdown::TermLink>>,
) -> impl IntoView {
    let zoom = RwSignal::new(
        stored(ZOOM_KEY)
            .and_then(|v| v.parse().ok())
            .filter(|v| TEXT_ZOOM.contains(v))
            .unwrap_or(TEXT_ZOOM_START),
    );
    Effect::new(move |_| store(ZOOM_KEY, &zoom.get().to_string()));
    let navigate = StoredValue::new(use_navigate());
    let href = StoredValue::new(format!("/items/{code}"));
    let close = move || {
        navigate.with_value(|go| {
            go(
                &href.get_value(),
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            )
        })
    };
    // The page under the view does not scroll.
    mark_page("data-kairos-reading", true);
    // The keys scroll the view at once.
    let root: NodeRef<html::Div> = NodeRef::new();
    Effect::new(move |_| {
        if let Some(el) = root.get() {
            let _ = el.focus();
        }
    });
    let keys = window_event_listener(ev::keydown, move |event| {
        // `Esc` that closed a large image does not close this view too.
        if event.key() == "Escape" && !event.default_prevented() {
            close();
        }
    });
    on_cleanup(move || {
        keys.remove();
        mark_page("data-kairos-reading", false);
    });

    view! {
        <div class="kairos-reading" data-testid="reading-view" role="dialog" aria-modal="true"
            aria-label="Reading view" tabindex="-1" node_ref=root>
            <div class="kairos-reading__bar">
                <span class="kairos-reading__code">{code.clone()}</span>
                <span data-testid="reading-smaller">
                    <Button variant="default" size="xs"
                        on_click=Callback::new(move |_| zoom.update(|z| *z = step_zoom(*z, false)))>
                        "A−"
                    </Button>
                </span>
                <span class="kairos-reading__size" data-testid="reading-size">
                    {move || format!("{}%", zoom.get())}
                </span>
                <span data-testid="reading-larger">
                    <Button variant="default" size="xs"
                        on_click=Callback::new(move |_| zoom.update(|z| *z = step_zoom(*z, true)))>
                        "A+"
                    </Button>
                </span>
                <span data-testid="reading-close">
                    <Button variant="default" size="xs" on_click=Callback::new(move |_| close())>
                        "Close"
                    </Button>
                </span>
            </div>
            <article class="kairos-reading__page"
                style:zoom=move || format!("{}%", zoom.get())>
                <h1 class="kairos-reading__title">{move || title.get()}</h1>
                <div class="kairos-markdown" inner_html=move || {
                    terms.with(|terms| {
                        content.with(|content| markdown::to_html_with_terms(content, terms))
                    })
                }></div>
            </article>
        </div>
    }
}

/// The image or the diagram of a text that a click is on. Not an image of
/// the editor, and not an image that is a link.
fn picture_of(event: &web_sys::MouseEvent) -> Option<String> {
    let target = event.target()?.dyn_into::<web_sys::Element>().ok()?;
    let picture = target
        .closest(".kairos-markdown img, .kairos-markdown .kairos-mermaid-diagram svg")
        .ok()??;
    if picture.closest("a[href], .kairos-write").ok()?.is_some() {
        return None;
    }
    Some(picture.outer_html())
}

/// The large view of an image or a diagram: the wheel and the buttons zoom,
/// a drag moves it, `Esc` closes it. The shell has one.
#[component]
pub fn ImageZoom() -> impl IntoView {
    let picture = RwSignal::new(None::<String>);
    let scale = RwSignal::new(1.0_f64);
    let offset = RwSignal::new((0.0_f64, 0.0_f64));
    let drag = RwSignal::new(None::<(f64, f64)>);

    let clicks = window_event_listener(ev::click, move |event| {
        if let Some(html) = picture_of(&event) {
            scale.set(1.0);
            offset.set((0.0, 0.0));
            drag.set(None);
            picture.set(Some(html));
        }
    });
    let keys = window_event_listener(ev::keydown, move |event| {
        if event.key() == "Escape" && picture.get_untracked().is_some() {
            event.prevent_default();
            picture.set(None);
        }
    });
    on_cleanup(move || {
        clicks.remove();
        keys.remove();
    });

    let zoom = move |factor: f64| scale.update(|s| *s = scale_by(*s, factor));

    move || {
        picture.get().map(|html| {
            view! {
                <div class="kairos-zoom" data-testid="image-zoom" role="dialog" aria-modal="true"
                    aria-label="Large image"
                    on:wheel=move |event: web_sys::WheelEvent| {
                        event.prevent_default();
                        zoom(if event.delta_y() < 0.0 { 1.15 } else { 1.0 / 1.15 });
                    }
                    on:pointerdown=move |event: web_sys::PointerEvent| {
                        let (x, y) = offset.get_untracked();
                        drag.set(Some((f64::from(event.client_x()) - x,
                            f64::from(event.client_y()) - y)));
                    }
                    on:pointermove=move |event: web_sys::PointerEvent| {
                        if let Some((x, y)) = drag.get_untracked() {
                            offset.set((f64::from(event.client_x()) - x,
                                f64::from(event.client_y()) - y));
                        }
                    }
                    on:pointerup=move |_| drag.set(None)
                    on:pointercancel=move |_| drag.set(None)
                >
                    <div class="kairos-zoom__bar" on:pointerdown=|event| event.stop_propagation()>
                        <span data-testid="zoom-out">
                            <Button variant="default" size="xs"
                                on_click=Callback::new(move |_| zoom(1.0 / 1.4))>"−"</Button>
                        </span>
                        <span class="kairos-reading__size" data-testid="zoom-size">
                            {move || format!("{:.0}%", scale.get() * 100.0)}
                        </span>
                        <span data-testid="zoom-in">
                            <Button variant="default" size="xs"
                                on_click=Callback::new(move |_| zoom(1.4))>"+"</Button>
                        </span>
                        <span data-testid="zoom-close">
                            <Button variant="default" size="xs"
                                on_click=Callback::new(move |_| picture.set(None))>
                                "Close"
                            </Button>
                        </span>
                    </div>
                    <div class="kairos-zoom__stage" inner_html=html
                        style:transform=move || {
                            let (x, y) = offset.get();
                            format!("translate({x}px, {y}px) scale({})", scale.get())
                        }
                    ></div>
                </div>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_zoom_goes_one_step_and_stops_at_the_ends() {
        assert_eq!(step_zoom(100, true), 115);
        assert_eq!(step_zoom(100, false), 80);
        assert_eq!(step_zoom(80, false), 80);
        assert_eq!(step_zoom(250, true), 250);
    }

    #[test]
    fn the_image_scale_has_bounds() {
        assert_eq!(scale_by(1.0, 2.0), 2.0);
        assert_eq!(scale_by(6.0, 2.0), IMAGE_MAX);
        assert_eq!(scale_by(0.6, 0.5), IMAGE_MIN);
    }

    #[test]
    fn a_key_folds_a_side_but_not_while_a_person_types() {
        assert_eq!(side_of_key("[", false, false), Some(Side::Nav));
        assert_eq!(side_of_key("]", false, false), Some(Side::Rail));
        assert_eq!(side_of_key("[", true, false), None);
        assert_eq!(side_of_key("]", false, true), None);
        assert_eq!(side_of_key("a", false, false), None);
    }
}
