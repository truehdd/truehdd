//! Standard output that does not panic when its reader goes away.

use std::io::{ErrorKind, Write};
use std::path::Path;

/// Prints a line to stdout. Once nothing can be written there the command ends, without
/// a message when the reader closed the pipe.
pub fn line(args: std::fmt::Arguments) {
    if let Err(error) = exit_if_closed(writeln!(std::io::stdout(), "{args}")) {
        eprintln!("Error: cannot write to stdout: {error}");
        std::process::exit(crate::exit::WRITE);
    }
}

fn exit_if_closed<T>(result: std::io::Result<T>) -> std::io::Result<T> {
    if matches!(&result, Err(error) if error.kind() == ErrorKind::BrokenPipe) {
        std::process::exit(crate::exit::WRITE);
    }
    result
}

/// Whether an output path stands for stdout.
pub fn is_stdout(path: &Path) -> bool {
    path.as_os_str() == "-"
}

/// Stdout for audio. As with [`line`], the command ends without a message when the reader
/// closed the pipe.
pub struct AudioStdout;

impl Write for AudioStdout {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        exit_if_closed(std::io::stdout().write(buf))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        exit_if_closed(std::io::stdout().flush())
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
