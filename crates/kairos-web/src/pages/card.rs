//! The parts of an item card (KAIROS-T-0830, KAIROS-D-0024): the title is
//! first, then one quiet line with the flight-level square, the code, who
//! has the item and its age in the column. A card shows only the facts
//! that its page does not give. The boards, the For me page and the
//! watching lane compose these parts in their own `<article>`.

use aurora_dark::frame::use_toaster;
use leptos::prelude::*;

/// The age in days from which a card marks its age as old.
pub(crate) const OLD_DAYS: i64 = 30;

/// The code without the prefix of its board: `KAIROS-T-0805` gives
/// `T-0805`. A board shows it, because each card of a board has the same
/// prefix. A prefix can hold `-`, so the two last parts are read from the
/// end. A text that is not a short code comes back as it is.
pub(crate) fn short_number(code: &str) -> &str {
    let mut ends = code.rmatch_indices('-').map(|(index, _)| index);
    match (ends.next(), ends.next()) {
        (Some(_), Some(second)) => &code[second + 1..],
        _ => code,
    }
}

/// The initials of a person, from a name or an email: `Robin Lee` and
/// `robin.lee@example.com` give `RL`; one word gives its first two
/// letters.
pub(crate) fn initials(name: &str) -> String {
    let local = name.split('@').next().unwrap_or(name);
    let parts: Vec<&str> = local
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    let letters: String = match parts.as_slice() {
        [] => String::new(),
        [one] => one.chars().take(2).collect(),
        [first, second, ..] => first
            .chars()
            .take(1)
            .chain(second.chars().take(1))
            .collect(),
    };
    letters.to_uppercase()
}

/// The age on a card: `21d`. `None` before the first full day.
pub(crate) fn age_text(days: i64) -> Option<String> {
    (days >= 1).then(|| format!("{days}d"))
}

/// The hover text of the age.
pub(crate) fn age_title(days: i64) -> String {
    if days == 1 {
        "1 day in this column".to_string()
    } else {
        format!("{days} days in this column")
    }
}

/// True when the browser offers the clipboard (a secure context).
fn has_clipboard(navigator: &web_sys::Navigator) -> bool {
    js_sys::Reflect::get(navigator, &"clipboard".into())
        .map(|value| !value.is_undefined() && !value.is_null())
        .unwrap_or(false)
}

/// The code of a card. A click copies the full code: the card has no copy
/// button, and the title is the link to the item. `short`: show the code
/// without the prefix of its board. `data-copy` holds the full code; the
/// card of a page can hold `data-code`, so the button does not.
#[component]
pub(crate) fn CardCode(#[prop(into)] code: String, #[prop(optional)] short: bool) -> impl IntoView {
    let toaster = use_toaster();
    // The prefix stays in the text for a screen reader and for a search
    // of the page; the eye gets the short number.
    let (prefix, shown) = if short {
        let number = short_number(&code);
        (
            code[..code.len() - number.len()].to_string(),
            number.to_string(),
        )
    } else {
        (String::new(), code.clone())
    };
    let tip = format!("Copy {code}");
    let attr = code.clone();
    view! {
        <button
            type="button"
            class="cl-mono kairos-card__code"
            data-copy=attr
            title=tip
            on:click=move |ev: leptos::ev::MouseEvent| {
                ev.stop_propagation();
                let Some(window) = web_sys::window() else {
                    return;
                };
                let navigator = window.navigator();
                if !has_clipboard(&navigator) {
                    return;
                }
                let _ = navigator.clipboard().write_text(&code);
                toaster.success(format!("Kairos copied {code}."));
            }
        >
            {(!prefix.is_empty()).then(|| view! { <span class="cl-sr-only">{prefix}</span> })}
            {shown}
        </button>
    }
}

/// Who has the item: the initials, with the full text on hover.
#[component]
pub(crate) fn CardWho(
    #[prop(into)] name: String,
    #[prop(optional, into)] tip: String,
) -> impl IntoView {
    let tip = if tip.is_empty() { name.clone() } else { tip };
    view! {
        <span class="kairos-card__who" title=tip>{initials(&name)}</span>
    }
}

/// The age in the column. It is marked from [`OLD_DAYS`].
#[component]
pub(crate) fn CardAge(days: i64) -> impl IntoView {
    let old = days >= OLD_DAYS;
    age_text(days).map(|text| {
        view! {
            <span
                class="kairos-card__age"
                class:kairos-card__age--old=old
                data-testid="card-age"
                title=age_title(days)
            >
                {text}
            </span>
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_short_number_drops_the_prefix_of_the_board() {
        assert_eq!(short_number("KAIROS-T-0805"), "T-0805");
        assert_eq!(short_number("HOME-OPS-T-0012"), "T-0012");
        assert_eq!(short_number("COLLIERY-I-0732"), "I-0732");
        assert_eq!(short_number("T-0001"), "T-0001");
        assert_eq!(short_number("nocode"), "nocode");
    }

    #[test]
    fn the_initials_come_from_a_name_or_an_email() {
        assert_eq!(initials("Robin Lee"), "RL");
        assert_eq!(initials("robin.lee@example.com"), "RL");
        assert_eq!(initials("claude-code"), "CC");
        assert_eq!(initials("sam"), "SA");
        assert_eq!(initials("Jamie Ann Fox"), "JA");
        assert_eq!(initials(""), "");
    }

    #[test]
    fn the_age_shows_from_the_first_full_day() {
        assert_eq!(age_text(0), None);
        assert_eq!(age_text(1).as_deref(), Some("1d"));
        assert_eq!(age_text(72).as_deref(), Some("72d"));
        assert_eq!(age_title(1), "1 day in this column");
        assert_eq!(age_title(21), "21 days in this column");
    }
}
