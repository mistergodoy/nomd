//! The commands' standard output: [`out!`] and [`outln!`] in place of
//! `print!` and `println!` (#376).
//!
//! When the reader of a pipe closes it before the end (`nomd export | head`,
//! a pager quit with `q`), the next write fails with `BrokenPipe`. `print!`
//! panics on it: Rust's panic message on stderr and exit code 1, which a
//! script with `set -o pipefail` takes for a failure of nomd's. Here the
//! command stops at that write as the panic stopped it, unwinding (an open
//! transaction rolls back, nothing after the write runs), but without the
//! panic hook, so nothing is printed, and [`exit_code`] makes the end a
//! success: no one is left to read the rest. Any other failure (a full disk)
//! panics as `print!` does.
//!
//! Unwinding rather than returning an error: the output is written in a
//! couple hundred places, many of them outside a `Result`, and `print!`
//! already unwound there; one place decides what a closed pipe means.
//!
//! The hooks keep `println!`: their stdout is Claude Code's, which reads it
//! to the end, and their exit code is a verdict [`crate::hook`] chooses. The
//! MCP server writes its stdout through its transport only; the crate's
//! `clippy::print_stdout` keeps `print!` out of everything else.

use std::fmt::Arguments;
use std::io::{ErrorKind, Write};
use std::process::ExitCode;

/// What unwinds a command whose reader closed the pipe.
struct ReaderGone;

/// Writes to stdout; see the module's documentation for a failed write.
pub(crate) fn write(args: Arguments<'_>) {
    if let Err(e) = std::io::stdout().lock().write_fmt(args) {
        if e.kind() == ErrorKind::BrokenPipe {
            std::panic::resume_unwind(Box::new(ReaderGone));
        }
        panic!("failed printing to stdout: {e}");
    }
}

/// The exit code of the command's thread: what it returned, success if its
/// reader closed the pipe, failure if it panicked.
pub(crate) fn exit_code(joined: std::thread::Result<ExitCode>) -> ExitCode {
    match joined {
        Ok(code) => code,
        Err(payload) if payload.is::<ReaderGone>() => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// `print!` for a command's output (see the module).
macro_rules! out {
    ($($arg:tt)*) => {
        $crate::output::write(format_args!($($arg)*))
    };
}

/// `println!` for a command's output (see the module).
macro_rules! outln {
    () => {
        $crate::output::write(format_args!("\n"))
    };
    ($($arg:tt)*) => {
        $crate::output::write(format_args!("{}\n", format_args!($($arg)*)))
    };
}

pub(crate) use {out, outln};
