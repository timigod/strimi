//! Reads and writes tables as spreadsheets and other diaries know them.

/// A spreadsheet runs whatever starts with one of these. A quote mark in front
/// keeps it a text.
const RISKY: &[char] = &['=', '+', '-', '@', '\t', '\r', '\n'];

/// Quote marks that are there already do not count. Otherwise nobody could tell
/// them from the one that `field` puts in front.
fn is_risky(text: &str) -> bool {
    text.trim_start_matches('\'').starts_with(RISKY)
}

/// One field, safe to open in a spreadsheet.
pub fn field(text: &str) -> String {
    let safe = if is_risky(text) {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    if safe.contains([',', '"', '\n', '\r']) {
        return format!("\"{}\"", safe.replace('"', "\"\""));
    }
    safe
}

pub fn row<S: AsRef<str>>(fields: &[S]) -> String {
    let fields: Vec<String> = fields.iter().map(|text| field(text.as_ref())).collect();
    format!("{}\r\n", fields.join(","))
}

/// Takes off the quote mark that `field` put in front, and no other.
fn unguard(text: String) -> String {
    match text.strip_prefix('\'') {
        Some(rest) if is_risky(rest) => rest.to_owned(),
        _ => text,
    }
}

/// Every row of a table, or none when a quoted field never ends.
pub fn parse(text: &str) -> Option<Vec<Vec<String>>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (mut rows, mut row, mut now) = (Vec::new(), Vec::new(), String::new());
    let mut quoted = false;
    let mut letters = text.chars().peekable();
    let mut end = |row: &mut Vec<String>| {
        let whole = std::mem::take(row);
        if whole.iter().any(|field| !field.is_empty()) {
            rows.push(whole);
        }
    };
    while let Some(letter) = letters.next() {
        match letter {
            '"' if quoted && letters.peek() == Some(&'"') => {
                letters.next();
                now.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if now.is_empty() => quoted = true,
            _ if quoted => now.push(letter),
            ',' => row.push(unguard(std::mem::take(&mut now))),
            '\r' if letters.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(unguard(std::mem::take(&mut now)));
                end(&mut row);
            }
            _ => now.push(letter),
        }
    }
    if quoted {
        return None;
    }
    row.push(unguard(now));
    end(&mut row);
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_in_a_field_runs() {
        for (text, expected) in [
            ("Harbour Lights", "Harbour Lights"),
            ("=1+1", "'=1+1"),
            ("@SUM(A1)", "'@SUM(A1)"),
            ("-2", "'-2"),
            ("+1,2", "\"'+1,2\""),
            ("\tx", "'\tx"),
            ("\r\nx", "\"'\r\nx\""),
            ("say \"hi\"", "\"say \"\"hi\"\"\""),
            ("'71", "'71"),
            ("'=x", "''=x"),
        ] {
            assert_eq!(field(text), expected);
        }
    }

    #[test]
    fn what_is_written_reads_back_the_same() {
        let rows = [
            vec!["Date", "Name", "Review"],
            vec![
                "2026-01-02",
                "=HYPERLINK(\"x\")",
                "One, two\n\"three\"\r\nfour",
            ],
            vec!["", "'71", "-"],
            vec!["'=x", "''+1", "'@a, b"],
            vec!["'", "''", "'-"],
        ];
        let text: String = rows.iter().map(|fields| row(fields)).collect();
        assert_eq!(parse(&text).unwrap(), rows);
        assert_eq!(parse(&format!("\u{feff}{text}\n\n")).unwrap(), rows);
        assert_eq!(parse("a,\"b"), None);
        assert_eq!(parse(""), Some(vec![]));
    }
}
