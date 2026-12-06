//! How much terminal history is worth keeping, and what to drop first.
//!
//! Scrollback is kept so a reader can come back to a terminal that has moved on - a restart, a
//! reconnect, or a session reopened the next day. Kept, not accumulated: the reference keeps the
//! newest 5,000 rows and at most 8 MiB per terminal, and so does Orion. The oldest rows go first,
//! whole rows only, so a line is never cut in half and a multi-byte character is never split.
//!
//! Both layers that keep history - the daemon's terminals and the engine's panes - trim through
//! [`bounded`], so the cap is one number in one place rather than a per-writer opinion.

/// The newest rows a terminal keeps.
pub const MAX_LINES: usize = 5_000;

/// The most bytes a terminal keeps, whatever the row count.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

/// `text` trimmed to the retained history: newest rows, both caps applied.
pub fn bounded(text: &str) -> &str {
    let text = fit_bytes(text);
    &text[start_of_last(text, MAX_LINES)..]
}

/// The newest `rows` rows of `text`, untrimmed by the byte cap.
///
/// Reads use this: a caller that asks for 200 lines gets the last 200 rows of whatever was kept,
/// not a slice of an arbitrarily cut string.
pub fn tail(text: &str, rows: usize) -> &str {
    if rows == 0 {
        return "";
    }
    &text[start_of_last(text, rows)..]
}

/// Drops the oldest bytes until the document fits, keeping whole rows where there are rows.
fn fit_bytes(text: &str) -> &str {
    if text.len() <= MAX_BYTES {
        return text;
    }
    let mut start = text.len() - MAX_BYTES;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    // The first kept row must be whole: start after the newline that ends the row the cut landed
    // in. A document with no newline in the remainder is one enormous row, and its tail is the
    // only honest answer.
    match text[start..].find('\n') {
        Some(offset) => &text[start + offset + 1..],
        None => &text[start..],
    }
}

/// The byte offset where the last `rows` rows begin.
fn start_of_last(text: &str, rows: usize) -> usize {
    let total = row_count(text);
    if rows >= total {
        return 0;
    }
    let drop = total - rows;
    let mut seen = 0;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            seen += 1;
            if seen == drop {
                return index + 1;
            }
        }
    }
    // Unreachable while `rows < total`, but a wrong guess must not panic in a writer thread.
    text.len()
}

/// How many rows a plain-text history holds.
///
/// A trailing newline terminates the last row rather than starting an empty one, which is what a
/// reader expects: `"a\nb\n"` is two rows, not three.
fn row_count(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    text.bytes().filter(|byte| *byte == b'\n').count() + usize::from(!text.ends_with('\n'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caps_match_the_reference() {
        assert_eq!(MAX_LINES, 5_000);
        assert_eq!(MAX_BYTES, 8 * 1024 * 1024);
    }

    #[test]
    fn the_oldest_rows_are_dropped_first() {
        let text = (0..MAX_LINES + 2)
            .map(|row| format!("row {row}"))
            .collect::<Vec<_>>()
            .join("\n");

        let kept = bounded(&text);
        let rows = kept.lines().collect::<Vec<_>>();
        let newest = format!("row {}", MAX_LINES + 1);

        assert_eq!(rows.len(), MAX_LINES);
        assert_eq!(rows.first(), Some(&"row 2"));
        assert_eq!(rows.last(), Some(&newest.as_str()));
    }

    #[test]
    fn a_trailing_newline_is_a_terminator_not_a_row() {
        let text = (0..MAX_LINES + 1)
            .map(|row| format!("row {row}\n"))
            .collect::<String>();

        let kept = bounded(&text);
        let rows = kept.lines().collect::<Vec<_>>();

        assert_eq!(rows.len(), MAX_LINES);
        assert_eq!(rows.first(), Some(&"row 1"));
    }

    #[test]
    fn a_document_over_the_byte_cap_keeps_whole_rows_and_its_tail() {
        // Rows long enough that the byte cap bites while the row cap still has room: fewer than
        // `MAX_LINES` rows, more than `MAX_BYTES` bytes.
        let row = format!("{}\n", "0123456789abcdef".repeat(120));
        let count = MAX_BYTES / row.len() + 100;
        assert!(
            count < MAX_LINES,
            "the row cap must not be the one that bites"
        );
        let text = row.repeat(count);

        let kept = bounded(&text);

        assert!(kept.len() <= MAX_BYTES);
        assert!(kept.len() > MAX_BYTES - row.len() * 2);
        assert!(kept.ends_with(&text[text.len() - row.len()..]));
        // The cut starts at a row boundary, so the first line is a whole row, not a fragment.
        assert_eq!(kept.lines().next(), Some(row.trim_end()));
    }

    #[test]
    fn a_multibyte_row_is_cut_on_a_character_boundary() {
        let row = "éééééééé\n";
        let count = MAX_BYTES / row.len() + 500;
        let text = row.repeat(count);

        let kept = bounded(&text);

        assert!(kept.len() <= MAX_BYTES);
        // Slicing proves validity: a boundary that split a character would already have panicked
        // in `bounded`, so check the shape a reader sees as well.
        assert!(kept.starts_with("éééééééé\n"));
    }

    #[test]
    fn one_enormous_row_keeps_its_tail() {
        let text = "a".repeat(MAX_BYTES + 100);

        let kept = bounded(&text);

        assert_eq!(kept.len(), MAX_BYTES);
        assert!(kept.bytes().all(|byte| byte == b'a'));
    }

    #[test]
    fn tail_keeps_the_newest_rows() {
        assert_eq!(tail("a\nb\nc", 2), "b\nc");
        assert_eq!(tail("a\nb\nc", 0), "");
        assert_eq!(tail("a\nb\nc", 9), "a\nb\nc");
        assert_eq!(tail("", 1), "");
        assert_eq!(tail("a\n", 1), "a\n");
    }

    #[test]
    fn trimming_is_idempotent() {
        let text = (0..MAX_LINES + 10)
            .map(|row| format!("row {row}"))
            .collect::<Vec<_>>()
            .join("\n");

        let once = bounded(&text);
        assert_eq!(bounded(once), once);
    }
}
