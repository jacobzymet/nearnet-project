//! Shared helpers for the command-line front-ends.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process;
use std::time::Duration;

use serde::Serialize;
use serde_json::json;

/// Return the value for `name` in either `--name=value` or `--name value` form,
/// or an error when `--name` appears without a value.
pub(crate) fn flag_value(args: &[String], name: &str) -> Result<Option<String>, String> {
    let mut i = 2;
    while i < args.len() {
        let token = args[i].as_str();
        if let Some((flag_name, value)) = token.split_once('=') {
            if flag_name == name {
                return Ok(Some(value.to_string()));
            }
            i += 1;
        } else if token == name {
            return args
                .get(i + 1)
                .cloned()
                .map(Some)
                .ok_or_else(|| format!("missing value for {name}"));
        } else {
            // Skip over another flag and its value so a value matching `name` is not misread.
            i += 2;
        }
    }
    Ok(None)
}

/// Consume the value at `i + 1` for an option loop, returning an error if absent.
pub(crate) fn next_flag_value(
    args: &[String],
    i: &mut usize,
    flag: &str,
) -> Result<String, String> {
    *i += 1;
    args.get(*i).cloned().ok_or_else(|| format!("missing value for {flag}"))
}

/// Whether any argument after the program name requests help.
pub(crate) fn help_requested(args: &[String]) -> bool {
    args.iter().skip(1).any(|arg| arg == "-h" || arg == "--help")
}

/// Whether help appears at the given argument positions.
pub(crate) fn help_at(args: &[String], positions: &[usize]) -> bool {
    positions.iter().any(|&i| args.get(i).is_some_and(|a| a == "-h" || a == "--help"))
}

/// Read text from `path_opt`, treating `None` and `-` as stdin.
pub(crate) fn read_input(path_opt: Option<String>) -> Result<String, String> {
    match path_opt {
        Some(p) if p != "-" => fs::read_to_string(&p).map_err(|e| format!("read {p}: {e}")),
        _ => {
            let mut buf = String::new();
            io::stdin().read_to_string(&mut buf).map_err(|e| format!("read stdin: {e}"))?;
            Ok(buf)
        }
    }
}

/// Send one JSON line to a control socket and print the single response line.
pub(crate) fn line_rpc(addr: &str, json_req: &str) -> io::Result<()> {
    let mut stream = TcpStream::connect_timeout(
        &addr.parse().map_err(io::Error::other)?,
        Duration::from_secs(5),
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    writeln!(stream, "{json_req}")?;
    stream.flush()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    print!("{line}");
    Ok(())
}

/// Print an error JSON object to stderr and exit with status 1.
pub(crate) fn print_json_error(error: &str) -> ! {
    eprintln!("{}", json!({"ok": false, "error": error}));
    process::exit(1);
}

/// Print any serializable value as pretty JSON, exiting with a JSON error on failure.
pub(crate) fn print_json_pretty(value: &impl Serialize) {
    match serde_json::to_string_pretty(value) {
        Ok(rendered) => println!("{rendered}"),
        Err(e) => print_json_error(&e.to_string()),
    }
}

/// Print usage to stderr and exit with status 2 for invalid command lines.
pub(crate) fn usage_error(usage: &str) -> ! {
    eprintln!("{usage}");
    process::exit(2);
}
