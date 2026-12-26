//! Printing. The macros of the standard library panic when the reader of a pipe is gone, as in
//! `githarbor issues | head`. The ones here take their place in this crate.

use std::fmt::Arguments;
use std::io::{ErrorKind, Write};

/// Print to the standard output. Without a reader, a command goes on to its end, so that its exit code
/// says what it always says.
pub(crate) fn out(text: Arguments<'_>) {
    if cfg!(test) {
        // The one that a test keeps to itself.
        return std::print!("{text}");
    }
    let mut stdout = std::io::stdout().lock();
    match stdout.write_fmt(text).and_then(|()| stdout.flush()) {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => {
            err(format_args!("error: cannot write the output: {e}\n"));
            std::process::exit(1);
        }
        _ => {}
    }
}

/// Print to the standard error output, if somebody still reads it.
pub(crate) fn err(text: Arguments<'_>) {
    let _ = std::io::stderr().lock().write_fmt(text);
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
