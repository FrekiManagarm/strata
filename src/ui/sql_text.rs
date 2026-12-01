//! Read-only SQL with keywords tinted, for query previews and generated SQL.

use std::ops::Range;

use gpui_kit::*;

use super::theme::{ACCENT2, c};
use crate::domain::sql::KEYWORDS;

/// `sql` as styled text, keywords in the accent color. Keywords inside
/// string literals or after a `.` (`public.users`) stay plain.
pub fn sql_text(sql: impl Into<SharedString>) -> StyledText {
    let sql: SharedString = sql.into();
    let bytes = sql.as_bytes();
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = vec![];
    let mut i = 0;
    let mut in_string = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' {
            in_string = !in_string;
            i += 1;
            continue;
        }
        if !in_string && b.is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let after_dot = start > 0 && bytes[start - 1] == b'.';
            if !after_dot && KEYWORDS.contains(&&sql[start..i]) {
                let style = HighlightStyle {
                    color: Some(c(ACCENT2)),
                    ..Default::default()
                };
                highlights.push((start..i, style));
            }
            continue;
        }
        i += 1;
    }
    StyledText::new(sql).with_highlights(highlights)
}
