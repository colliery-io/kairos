//! The flight-level square (KAIROS-T-0829, KAIROS-A-0092): a small square
//! before the code of an item that shows its flight level. Violet is a
//! strategy, ice is an initiative, teal is delivery work: the colours of
//! the level pills. A document and an ADR have no flight level, and no
//! square.

use aurora_dark::tokens::token;
use leptos::prelude::*;

use super::item::api::Family;

/// The colour token of the flight level of a family. `None`: the family
/// has no flight level.
pub(crate) fn level_token(family: Family) -> Option<&'static str> {
    match family {
        Family::Strategy => Some(token::VIOLET),
        Family::Initiative => Some(token::ICE),
        Family::Task => Some(token::TEAL),
        Family::Document | Family::Adr => None,
    }
}

/// The name of the flight level, for the hover text.
pub(crate) fn level_name(family: Family) -> Option<&'static str> {
    match family {
        Family::Strategy => Some("Strategy"),
        Family::Initiative => Some("Initiative"),
        Family::Task => Some("Delivery"),
        Family::Document | Family::Adr => None,
    }
}

/// The square. It renders nothing for a document or an ADR.
#[component]
pub(crate) fn LevelMark(family: Family) -> impl IntoView {
    level_token(family).map(|color| {
        view! {
            <span
                class="kairos-level"
                data-testid="level-mark"
                data-level=level_name(family).unwrap_or_default().to_lowercase()
                title=level_name(family).unwrap_or_default()
                style=format!("background:{color};")
            ></span>
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KAIROS-A-0092: the colours of the level pills, and no square for a
    /// document or an ADR.
    #[test]
    fn each_flight_level_has_its_token_and_a_document_has_none() {
        assert_eq!(level_token(Family::Strategy), Some(token::VIOLET));
        assert_eq!(level_token(Family::Initiative), Some(token::ICE));
        assert_eq!(level_token(Family::Task), Some(token::TEAL));
        assert_eq!(level_token(Family::Document), None);
        assert_eq!(level_token(Family::Adr), None);
        assert_eq!(level_name(Family::Task), Some("Delivery"));
        assert_eq!(level_name(Family::Adr), None);
    }
}
