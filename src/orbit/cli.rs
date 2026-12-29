//! Command-line interface for orbital simulation, ephemeris sampling, and verification.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, Read};
use std::process;

use serde::Serialize;

use crate::cli::usage_error;
use crate::orbit::kepler::{EphemerisModel, distance_to_light_us};
use crate::orbit::sampling::sample_scenario_positions;
use crate::orbit::schema::Scenario;
use crate::orbit::sim::{ALL_POLICIES, run_simulation};
use crate::orbit::verify::run_verification_suite;

const USAGE: &str = "usage: orbit simulate --scenario <path|-> [--policy <all|direct|static_dtn|cgr|cache_cgr>] [--out <path>]\n       orbit ephemeris --scenario <path|-> [--times-s <t0,t1,...>] [--out <path>]\n       orbit verify [--out <path>]";

#[derive(Serialize)]
struct EphemerisSampleOut {
    t_s: f64,
    bodies: BTreeMap<String, [f64; 3]>,
    stations: BTreeMap<String, [f64; 3]>,
    pair_distances_km: BTreeMap<String, f64>,
    pair_light_us: BTreeMap<String, u64>,
}

enum OrbitCommand {
    Simulate { scenario: String, policy: Option<String>, out: Option<String> },
    Ephemeris { scenario: String, times: Vec<f64>, out: Option<String> },
    Verify { out: Option<String> },
}

fn read_scenario_input(path: &str) -> Result<Scenario, String> {
    let raw = if path == "-" {
        let mut buf = String::new();
        io::stdin().read_to_string(&mut buf).map_err(|e| format!("Failed reading stdin: {}", e))?;
        buf
    } else {
        fs::read_to_string(path).map_err(|e| format!("Failed reading {}: {}", path, e))?
    };
    serde_json::from_str(&raw).map_err(|e| format!("Invalid scenario JSON: {}", e))
}

fn take_value(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    *i += 1;
    args.get(*i).cloned().ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_times(raw: &str) -> Result<Vec<f64>, String> {
    let mut times = Vec::new();
    for part in raw.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        let t = token.parse::<f64>().map_err(|_| format!("invalid --times-s value: {token}"))?;
        if !t.is_finite() {
            return Err(format!("invalid --times-s value: {token}"));
        }
        times.push(t);
    }
    Ok(times)
}

fn parse_simulate(args: &[String]) -> Result<OrbitCommand, String> {
    let mut scenario = None;
    let mut policy = None;
    let mut out = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scenario" | "-s" => scenario = Some(take_value(args, &mut i, "--scenario")?),
            "--policy" | "-p" => policy = Some(take_value(args, &mut i, "--policy")?),
            "--out" | "-o" => out = Some(take_value(args, &mut i, "--out")?),
            other => return Err(format!("unknown argument for simulate: {other}")),
        }
        i += 1;
    }
    let Some(scenario) = scenario else {
        return Err("missing --scenario <path|->".into());
    };
    if let Some(ref value) = policy
        && value != "all"
        && !ALL_POLICIES.contains(&value.as_str())
    {
        return Err(format!("invalid --policy: {value}"));
    }
    Ok(OrbitCommand::Simulate { scenario, policy, out })
}

fn parse_ephemeris(args: &[String]) -> Result<OrbitCommand, String> {
    let mut scenario = None;
    let mut times_str = None;
    let mut out = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scenario" | "-s" => scenario = Some(take_value(args, &mut i, "--scenario")?),
            "--times-s" | "-t" => times_str = Some(take_value(args, &mut i, "--times-s")?),
            "--out" | "-o" => out = Some(take_value(args, &mut i, "--out")?),
            other => return Err(format!("unknown argument for ephemeris: {other}")),
        }
        i += 1;
    }
    let Some(scenario) = scenario else {
        return Err("missing --scenario <path|->".into());
    };
    let times = parse_times(times_str.as_deref().unwrap_or("0"))?;
    Ok(OrbitCommand::Ephemeris { scenario, times, out })
}

fn parse_verify(args: &[String]) -> Result<OrbitCommand, String> {
    let mut out = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" | "-o" => out = Some(take_value(args, &mut i, "--out")?),
            other => return Err(format!("unknown argument for verify: {other}")),
        }
        i += 1;
    }
    Ok(OrbitCommand::Verify { out })
}

fn parse_args(args: &[String]) -> Result<Option<OrbitCommand>, String> {
    if args.iter().skip(1).any(|arg| arg == "-h" || arg == "--help") {
        return Ok(None);
    }
    let Some(subcommand) = args.get(1).map(String::as_str) else {
        return Err("missing subcommand".into());
    };
    let rest = &args[2..];
    let command = match subcommand {
        "simulate" => parse_simulate(rest)?,
        "ephemeris" => parse_ephemeris(rest)?,
        "verify" => parse_verify(rest)?,
        other => return Err(format!("unknown subcommand: {other}")),
    };
    Ok(Some(command))
}

fn write_output(json: &str, out_path: Option<&str>) -> Result<(), String> {
    if let Some(p) = out_path {
        fs::write(p, json).map_err(|e| format!("Failed writing {}: {}", p, e))
    } else {
        println!("{}", json);
        Ok(())
    }
}

fn run_ephemeris(
    scenario: Scenario,
    times: Vec<f64>,
    out_path: Option<&str>,
) -> Result<(), String> {
    let scenario = scenario.apply_edits_validated()?;
    let ephem = EphemerisModel::new(&scenario);
    let mut samples = Vec::new();
    for t_s in times {
        let sample = sample_scenario_positions(&ephem, &scenario, t_s)?;
        let mut bodies = BTreeMap::new();
        for (i, b) in scenario.bodies.iter().enumerate() {
            bodies.insert(b.id.clone(), sample.bodies[i]);
        }
        let mut stations = BTreeMap::new();
        for (i, st) in scenario.stations.iter().enumerate() {
            stations.insert(st.id.clone(), sample.stations[i]);
        }
        let mut pair_distances_km = BTreeMap::new();
        let mut pair_light_us = BTreeMap::new();
        for i in 0..scenario.bodies.len() {
            for j in (i + 1)..scenario.bodies.len() {
                let a = &scenario.bodies[i].id;
                let b = &scenario.bodies[j].id;
                let pa = sample.bodies[i];
                let pb = sample.bodies[j];
                let dx = pb[0] - pa[0];
                let dy = pb[1] - pa[1];
                let dz = pb[2] - pa[2];
                let d = (dx * dx + dy * dy + dz * dz).sqrt();
                let key = format!("{}-{}", a, b);
                pair_distances_km.insert(key.clone(), d);
                pair_light_us.insert(key, distance_to_light_us(d));
            }
        }
        samples.push(EphemerisSampleOut {
            t_s,
            bodies,
            stations,
            pair_distances_km,
            pair_light_us,
        });
    }
    let json = serde_json::to_string_pretty(&samples)
        .map_err(|e| format!("Failed serializing ephemeris: {e}"))?;
    write_output(&json, out_path)
}

pub fn cli_main() {
    let args: Vec<String> = env::args().collect();
    let command = match parse_args(&args) {
        Ok(Some(command)) => command,
        Ok(None) => {
            println!("{USAGE}");
            return;
        }
        Err(msg) => {
            eprintln!("{msg}");
            usage_error(USAGE);
        }
    };

    match command {
        OrbitCommand::Simulate { scenario, policy, out } => {
            let scenario = match read_scenario_input(&scenario) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{}", e);
                    process::exit(1);
                }
            };
            let result = match run_simulation(&scenario, policy.as_deref()) {
                Ok(result) => result,
                Err(error) => {
                    eprintln!("{}", error);
                    process::exit(1);
                }
            };
            let json = match serde_json::to_string(&result) {
                Ok(json) => json,
                Err(e) => {
                    eprintln!("Failed serializing simulation output: {e}");
                    process::exit(1);
                }
            };
            if let Err(e) = write_output(&json, out.as_deref()) {
                eprintln!("{}", e);
                process::exit(1);
            }
        }
        OrbitCommand::Ephemeris { scenario, times, out } => {
            let scenario = match read_scenario_input(&scenario) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{}", e);
                    process::exit(1);
                }
            };
            if let Err(error) = run_ephemeris(scenario, times, out.as_deref()) {
                eprintln!("{}", error);
                process::exit(1);
            }
        }
        OrbitCommand::Verify { out } => {
            let report = run_verification_suite();
            let json = match serde_json::to_string_pretty(&report) {
                Ok(json) => json,
                Err(e) => {
                    eprintln!("Failed serializing verification: {e}");
                    process::exit(1);
                }
            };
            if let Err(e) = write_output(&json, out.as_deref()) {
                eprintln!("{}", e);
                process::exit(1);
            }
            if !report.passed {
                process::exit(1);
            }
        }
    }
}

#[cfg(test)]
mod tests;
