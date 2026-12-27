//! What the owner's hand can do to a page. Apart from `control`, which
//! listens for it, so that `page` can be compiled into the vault's own
//! browser (`mecha-vault/src/site/mod.rs`) with nothing else of mecha's.

use serde::{Deserialize, Serialize};

/// One act of the owner's. A place is a fraction of the picture's width and
/// height, so the page showing it need not know the browser's size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Act {
    Click { x: f64, y: f64 },
    Scroll { x: f64, y: f64, dy: f64 },
    Text { text: String },
    Key { key: String },
    Back,
}

/// The keys the view sends that are not text: name to Windows key code,
/// which is what the page's own handlers read.
pub(super) fn key_code(key: &str) -> Option<u32> {
    Some(match key {
        "Backspace" => 8,
        "Tab" => 9,
        "Enter" => 13,
        "Escape" => 27,
        "PageUp" => 33,
        "PageDown" => 34,
        "End" => 35,
        "Home" => 36,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "Delete" => 46,
        _ => return None,
    })
}
