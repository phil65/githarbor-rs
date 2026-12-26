//! Printing. The macros of the standard library panic when the reader of a pipe is gone, as in
//! `githarbor issues | head`. The ones here take their place in this crate.

use std::borrow::Cow;
use std::fmt::Arguments;
use std::io::{ErrorKind, IsTerminal, Write};

/// `text` for a terminal. Others write titles, comments, names and files, and a control character in
/// them could clear the screen, forge lines or fill the clipboard. They are shown the way JSON escapes
/// them, so that JSON stays valid. A `log` may have colours and overwrite its own line. They end with it:
/// text can be invisible, too.
fn for_terminal(text: &str, log: bool) -> Cow<'_, str> {
    let harmless = |c: char| !c.is_control() || matches!(c, '\n' | '\t');
    if text.chars().all(harmless) {
        return Cow::Borrowed(text);
    }
    let mut shown = String::with_capacity(text.len() + 16);
    let mut rest = text;
    let mut styled = false;
    while let Some(c) = rest.chars().next() {
        let mut len = c.len_utf8();
        if c == '\u{1b}' && log {
            len += line_sequence(&rest[len..]).unwrap_or(0);
        }
        if harmless(c) || len > c.len_utf8() || c == '\r' && (log || rest.starts_with("\r\n")) {
            shown.push_str(&rest[..len]);
            if len > c.len_utf8() && rest[..len].ends_with('m') {
                styled = !matches!(&rest[1..len], "[m" | "[0m");
            }
        } else {
            shown.push_str(&format!("\\u{:04x}", c as u32));
        }
        rest = &rest[len..];
    }
    if styled {
        shown.push_str("\u{1b}[0m");
    }
    Cow::Owned(shown)
}

/// Length of `[...m` (colours) or `[...K` (delete in the line) at the start of `text`.
fn line_sequence(text: &str) -> Option<usize> {
    let parameters = text.strip_prefix('[')?;
    let end = parameters.find(|c: char| !matches!(c, '0'..='9' | ';' | ':'))?;
    parameters[end..].starts_with(['m', 'K']).then_some(end + 2)
}

/// Print to the standard output. Without a reader, a command goes on to its end, so that its exit code
/// says what it always says.
pub(crate) fn out(text: Arguments<'_>) {
    write_out(&text.to_string(), false);
}

/// Print a part of the log of a job.
pub(crate) fn log(text: &str) {
    write_out(text, true);
}

fn write_out(text: &str, log: bool) {
    if cfg!(test) {
        // The one that a test keeps to itself.
        return std::print!("{text}");
    }
    let mut stdout = std::io::stdout().lock();
    let text = match stdout.is_terminal() {
        true => for_terminal(text, log),
        false => Cow::Borrowed(text),
    };
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => {
            err(format_args!("error: cannot write the output: {e}\n"));
            std::process::exit(1);
        }
        _ => {}
    }
}

/// Print to the standard error output, if somebody still reads it.
pub(crate) fn err(text: Arguments<'_>) {
    let text = text.to_string();
    let mut stderr = std::io::stderr().lock();
    let _ = match stderr.is_terminal() {
        true => stderr.write_all(for_terminal(&text, false).as_bytes()),
        false => stderr.write_all(text.as_bytes()),
    };
}

/// Say on the standard error output why the program ends.
pub fn report(error: &dyn std::error::Error) {
    err(format_args!("error: {error}\n"));
}

macro_rules! print {
    ($($arg:tt)*) => { $crate::output::out(format_args!($($arg)*)) };
}

macro_rules! println {
    () => { $crate::output::out(format_args!("\n")) };
    ($($arg:tt)*) => { $crate::output::out(format_args!("{}\n", format_args!($($arg)*))) };
}

macro_rules! eprintln {
    ($($arg:tt)*) => { $crate::output::err(format_args!("{}\n", format_args!($($arg)*))) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_are_shown() {
        let title = "a\u{1b}]52;c;eA==\u{7}\u{1b}[2J\r#2 \u{9b}2J\u{7f}\u{8}";
        assert_eq!(
            for_terminal(title, false),
            r"a\u001b]52;c;eA==\u0007\u001b[2J\u000d#2 \u009b2J\u007f\u0008"
        );
        for text in ["\u{fc} \u{65e5}\u{672c}\u{1f600}\ta\nb\r\n", ""] {
            assert_eq!(for_terminal(text, false), text);
        }
        assert_eq!(for_terminal("\u{1b}[31mred", false), r"\u001b[31mred");
    }

    #[test]
    fn a_log_keeps_its_colours() {
        let log = "\u{1b}[31;1mred\u{1b}[0m\u{1b}[m\r\u{1b}[0Kx\n";
        assert_eq!(for_terminal(log, true), log);
        assert_eq!(
            for_terminal("\u{1b}[2J\u{1b}[1A\u{1b}]0;x\u{7}\u{1b}[31", true),
            r"\u001b[2J\u001b[1A\u001b]0;x\u0007\u001b[31"
        );
    }

    #[test]
    fn the_style_of_a_log_ends_with_it() {
        assert_eq!(
            for_terminal("a\u{1b}[0m\u{1b}[8mb\n", true),
            "a\u{1b}[0m\u{1b}[8mb\n\u{1b}[0m"
        );
    }

    #[test]
    fn json_stays_valid() {
        let json = serde_json::to_string("\u{1b}\u{9b}\u{7f}").unwrap();
        let shown = for_terminal(&json, false);
        assert!(!shown.chars().any(char::is_control));
        let read: String = serde_json::from_str(&shown).unwrap();
        assert_eq!(read, "\u{1b}\u{9b}\u{7f}");
    }
}
