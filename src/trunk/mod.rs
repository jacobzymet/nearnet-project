//! Shared-link trunk contention simulator.
//!
//! Interprets a trunk scenario JSON, runs each requested seed, policy, mode, and
//! engine combination, and prints one JSON summary per run.

mod cache;
mod channel;
mod cohort;
mod cohort_handlers;
mod config;
mod detailed;
mod engine;
mod report;

use crate::cli::usage_error;
use crate::sim_common::merge_case_config;
use serde_json::Value;
use std::{env, fs, process};

use crate::trunk::cohort::Sim;
use crate::trunk::config::{CaseConfig, Engine, TrunkMode};

const USAGE: &str = "usage: trunk <scenarios/trunk.json> [--seeds N] [--case NAME]";

#[derive(Debug, Default, PartialEq, Eq)]
struct TrunkArgs {
    scenario: String,
    seed_limit: Option<usize>,
    only_case: Option<String>,
}

fn parse_args(args: &[String]) -> Result<Option<TrunkArgs>, String> {
    if args.iter().skip(1).any(|arg| arg == "-h" || arg == "--help") {
        return Ok(None);
    }
    if args.len() < 2 {
        return Err("expected <scenario.json>".into());
    }
    if args[1].starts_with('-') {
        return Err(format!("unknown argument: {}", args[1]));
    }
    let mut parsed = TrunkArgs { scenario: args[1].clone(), ..Default::default() };
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--seeds" => {
                let value = args.get(i + 1).ok_or("missing value for --seeds")?;
                let limit =
                    value.parse::<usize>().map_err(|_| format!("invalid --seeds: {value}"))?;
                if limit == 0 {
                    return Err("--seeds must be at least 1".into());
                }
                parsed.seed_limit = Some(limit);
                i += 2;
            }
            "--case" => {
                let value = args.get(i + 1).ok_or("missing value for --case")?;
                if value.is_empty() {
                    return Err("--case must be non-empty".into());
                }
                parsed.only_case = Some(value.clone());
                i += 2;
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Some(parsed))
}

fn load_case(root: &Value, case_name: &str) -> Result<CaseConfig, String> {
    let cfg: CaseConfig = merge_case_config(root, case_name)?;
    cfg.validate(case_name)?;
    Ok(cfg)
}

fn run(args: &TrunkArgs) -> Result<(), String> {
    let raw = fs::read(&args.scenario).map_err(|e| format!("read {}: {e}", args.scenario))?;
    let root: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("parse {}: {e}", args.scenario))?;
    let seed_entries = root.get("seeds").and_then(Value::as_array).ok_or("missing seeds array")?;
    let mut seeds = Vec::new();
    for value in seed_entries.iter().take(args.seed_limit.unwrap_or(usize::MAX)) {
        seeds.push(value.as_u64().ok_or("seed is not an unsigned integer")?);
    }
    if seeds.is_empty() {
        return Err("no seeds selected (check scenario seeds and --seeds)".into());
    }
    let cases = root.get("cases").and_then(Value::as_object).ok_or("missing cases object")?;
    if cases.is_empty() {
        return Err("scenario defines no cases".into());
    }
    if let Some(requested) = args.only_case.as_deref()
        && !cases.contains_key(requested)
    {
        let available: Vec<&str> = cases.keys().map(String::as_str).collect();
        return Err(format!(
            "unknown case '{requested}'; available cases: {}",
            available.join(", ")
        ));
    }

    let mut runs = 0usize;
    for case_name in cases.keys() {
        if args.only_case.as_deref().is_some_and(|c| c != case_name) {
            continue;
        }
        let cfg = load_case(&root, case_name)?;
        if cfg.policies.is_empty() {
            return Err(format!("case '{case_name}' defines no policies"));
        }
        if cfg.modes.is_empty() {
            return Err(format!("case '{case_name}' defines no modes"));
        }
        let engines: Vec<Engine> = if cfg.overlap_detailed {
            vec![Engine::Detailed, Engine::Cohort]
        } else {
            vec![Engine::Cohort]
        };
        for &seed in &seeds {
            for policy in &cfg.policies {
                for mode_str in &cfg.modes {
                    let mode = TrunkMode::parse(mode_str)?;
                    for &engine in &engines {
                        let mut sim = Sim::new(cfg.clone(), seed, policy, mode, engine)?;
                        sim.run()?;
                        let rec = sim.summarize(case_name, policy)?;
                        println!("{rec}");
                        runs += 1;
                    }
                }
            }
        }
    }
    if runs == 0 {
        return Err("selection produced zero trunk runs".into());
    }
    Ok(())
}

pub fn cli_main() {
    let args: Vec<String> = env::args().collect();
    let parsed = match parse_args(&args) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{USAGE}");
            return;
        }
        Err(msg) => {
            eprintln!("{msg}");
            usage_error(USAGE);
        }
    };
    if let Err(err) = run(&parsed) {
        eprintln!("trunk: {err}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests;
