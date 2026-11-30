//! Standard output that does not panic when its reader goes away.

use std::io::{ErrorKind, Write};

/// Prints a line to stdout. Once nothing can be written there the command ends, without
/// a message when the reader closed the pipe.
pub fn line(args: std::fmt::Arguments) {
    if let Err(error) = writeln!(std::io::stdout(), "{args}") {
        if error.kind() != ErrorKind::BrokenPipe {
            eprintln!("Error: cannot write to stdout: {error}");
        }
        std::process::exit(crate::exit::WRITE);
    }
}

macro_rules! outln {
    () => {
        $crate::out::line(format_args!(""))
    };
    ($($arg:tt)*) => {
        $crate::out::line(format_args!($($arg)*))
    };
}

pub(crate) use outln;
