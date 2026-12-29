//! Read-only SQL with its keywords, strings and numbers tinted, for query
//! previews and generated SQL.

use std::ops::Range;

use gpui_kit::*;

use super::theme::{SQL_COMMENT, SQL_KEYWORD, SQL_NUMBER, SQL_STRING, c};
use strata_core::sql::KEYWORDS;

/// `sql` as styled text, in the colors of the SQL editor.
pub fn sql_text(sql: impl Into<SharedString>) -> StyledText {
    let sql: SharedString = sql.into();
    let highlights: Vec<_> = tokens(&sql)
        .into_iter()
        .map(|(range, color)| (range, HighlightStyle { color: Some(c(color)), ..Default::default() }))
        .collect();
    StyledText::new(sql).with_highlights(highlights)
}

/// The tinted parts of `sql`, in order. Keywords inside string literals or
/// after a `.` (`public.users`) stay plain, and so do the digits of a name.
fn tokens(sql: &str) -> Vec<(Range<usize>, u32)> {
    let bytes = sql.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out = vec![];
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            b'\'' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'\'' {
                    i += 1;
                }
                i = (i + 1).min(bytes.len());
                out.push((start..i, SQL_STRING));
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push((start..i, SQL_COMMENT));
            }
            b if word(b) => {
                while i < bytes.len() && word(bytes[i]) {
                    i += 1;
                }
                let after_dot = start > 0 && bytes[start - 1] == b'.';
                if b.is_ascii_digit() {
                    if bytes[start..i].iter().all(u8::is_ascii_digit) {
                        out.push((start..i, SQL_NUMBER));
                    }
                } else if !after_dot && KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(&sql[start..i])) {
                    out.push((start..i, SQL_KEYWORD));
                }
            }
            _ => i += 1,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{SQL_COMMENT, SQL_KEYWORD, SQL_NUMBER, SQL_STRING, tokens};

    #[test]
    fn tints_keywords_strings_numbers_and_comments() {
        let sql = "select a1 FROM public.update WHERE n = 42 AND s = 'from é 7' -- set";
        let found: Vec<_> = tokens(sql).into_iter().map(|(r, color)| (&sql[r], color)).collect();
        assert_eq!(
            found,
            [
                ("select", SQL_KEYWORD),
                ("FROM", SQL_KEYWORD),
                ("WHERE", SQL_KEYWORD),
                ("42", SQL_NUMBER),
                ("AND", SQL_KEYWORD),
                ("'from é 7'", SQL_STRING),
                ("-- set", SQL_COMMENT),
            ]
        );
    }

    #[test]
    fn an_unclosed_string_runs_to_the_end() {
        assert_eq!(tokens("a = 'x"), [(4..6, SQL_STRING)]);
    }
}
