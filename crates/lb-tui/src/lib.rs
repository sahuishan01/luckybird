#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod event;
pub mod overlay;
pub mod render;
pub mod statusline;
pub mod term;

pub use event::{read_burst, read_event, EditorEvent, KeyCode, KeyEvent2, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
pub use overlay::{OverlayModel, OverlayRow};
pub use render::{byte_at_screen, CursorShape, horizontal_scroll, text_area, Diagnostic, DiagnosticSeverity, Highlight, InlineHint, SuggestionBox, TabItem, View};
pub use statusline::StatusLine;
pub use term::Tui;
