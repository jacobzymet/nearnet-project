//! Fixed allowlist CONNECT router. Each route is
//! [target address, chain CONNECT, one-way us, bit/s] or
//! [target address, chain CONNECT, one-way us, bit/s, total path one-way us].

mod proxy;
mod routes;

use crate::arrival_us;
use crate::cli::{help_requested, usage_error};
use proxy::{DEFAULT_MAX_CONCURRENT_CONNECTIONS, Gate};
use routes::routes;
use std::{
    env,
    io::{self, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    thread,
};

const USAGE: &str = "usage: gate <listen-addr> <routes-dir>\n       gate predict <light-us> <rate-bps> <bytes> [legs]";

fn configured_max_connections() -> usize {
    env::var("NEARNET_GATE_MAX_CONNECTIONS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_MAX_CONCURRENT_CONNECTIONS)
}

pub(crate) fn accept_connection(g: &Gate, mut socket: TcpStream) {
    let Some(permit) = g.try_acquire_connection() else {
        // Reject immediately without blocking the accept loop when at capacity.
        let _ = socket.set_nonblocking(true);
        let _ = socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\n\r\n");
        return;
    };
    let h = g.clone();
    thread::spawn(move || {
        let _permit = permit;
        let _ = h.serve(socket);
    });
}

enum GateCommand {
    Predict { light_us: u64, rate_bps: u64, bytes: u64, legs: u64 },
    Serve { addr: String, dir: PathBuf },
}

fn parse_args(args: &[String]) -> Result<Option<GateCommand>, String> {
    let Some(cmd) = args.get(1).map(String::as_str) else {
        return Err("missing command".into());
    };
    if help_requested(args) {
        return Ok(None);
    }
    if cmd == "predict" {
        if args.len() < 5 || args.len() > 6 {
            return Err("predict expects 3 or 4 numeric arguments".into());
        }
        let light_us = args[2].parse::<u64>().map_err(|_| "invalid light-us".to_string())?;
        let rate_bps = args[3].parse::<u64>().map_err(|_| "invalid rate-bps".to_string())?;
        let bytes = args[4].parse::<u64>().map_err(|_| "invalid bytes".to_string())?;
        let legs = match args.get(5) {
            Some(value) => value.parse::<u64>().map_err(|_| "invalid legs".to_string())?,
            None => 6,
        };
        Ok(Some(GateCommand::Predict { light_us, rate_bps, bytes, legs }))
    } else {
        if args.len() != 3 {
            return Err("serve expects <listen-addr> <routes-dir>".into());
        }
        Ok(Some(GateCommand::Serve { addr: args[1].clone(), dir: PathBuf::from(&args[2]) }))
    }
}

fn predict_arrival(light_us: u64, rate_bps: u64, bytes: u64, legs: u64) -> Result<u64, String> {
    if rate_bps == 0 {
        return Err("invalid rate-bps".to_string());
    }
    let delay =
        light_us.checked_mul(legs).ok_or_else(|| "light-time delay overflow".to_string())?;
    arrival_us(0, bytes, rate_bps, delay, true).ok_or_else(|| "arrival time overflow".to_string())
}

pub fn cli_main() -> io::Result<()> {
    let args: Vec<String> = env::args().collect();
    let command = match parse_args(&args) {
        Ok(Some(command)) => command,
        Ok(None) => {
            println!("{USAGE}");
            return Ok(());
        }
        Err(msg) => {
            eprintln!("{msg}");
            usage_error(USAGE);
        }
    };
    match command {
        GateCommand::Predict { light_us, rate_bps, bytes, legs } => {
            match predict_arrival(light_us, rate_bps, bytes, legs) {
                Ok(us) => {
                    println!("{us}");
                    Ok(())
                }
                Err(msg) => {
                    eprintln!("{msg}");
                    usage_error(USAGE);
                }
            }
        }
        GateCommand::Serve { addr, dir } => {
            let g = Gate::new(
                env::var_os("NEARNET_TRACE_HOPS").is_some(),
                dir,
                configured_max_connections(),
            );
            routes(&g.dir)?;
            let listener = TcpListener::bind(&addr)?;
            println!("{}", listener.local_addr()?);
            for socket in listener.incoming().flatten() {
                accept_connection(&g, socket);
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;
