//! Independent regional cells. All times in microseconds. No wall-clock reads.
//!
//! `model` holds the cache, network, task, and event records and `sim` runs seeded event
//! loops from scenario inputs, optionally checkpointing state to CBOR files via the CLI.

mod model;
mod sim;

use crate::cli::usage_error;
use crate::sim_common::merge_case_config;
use model::{Config, StudyMode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sim::State;
use std::{collections::BTreeMap, env, fs, process};

const USAGE: &str =
    "usage: study <scenario.json> <flow|packet|aggregate> [seeds-limit] [checkpoint-dir]";

struct StudyArgs {
    scenario: String,
    fidelity: String,
    limit: usize,
    checkpoint_dir: Option<String>,
}

fn parse_args(args: &[String]) -> Result<Option<StudyArgs>, String> {
    if args.iter().skip(1).any(|arg| arg == "-h" || arg == "--help") {
        return Ok(None);
    }
    if args.len() < 3 || args.len() > 5 {
        return Err("expected <scenario.json> <fidelity> [seeds-limit] [checkpoint-dir]".into());
    }
    let fidelity = args[2].as_str();
    if !matches!(fidelity, "flow" | "packet" | "aggregate") {
        return Err(format!("invalid fidelity: {fidelity}"));
    }
    let limit = match args.get(3) {
        Some(value) => {
            value.parse::<usize>().map_err(|_| format!("invalid seeds-limit: {value}"))?
        }
        None => 10,
    };
    if limit == 0 {
        return Err("seeds-limit must be at least 1".into());
    }
    Ok(Some(StudyArgs {
        scenario: args[1].clone(),
        fidelity: fidelity.to_string(),
        limit,
        checkpoint_dir: args.get(4).cloned(),
    }))
}

fn config(root: &Value, name: &str) -> Result<Config, String> {
    let c: Config = merge_case_config(root, name)?;
    c.validate(name)?;
    Ok(c)
}

// Bump the version whenever resume semantics or the state layout changes.
const CHECKPOINT_VERSION: u32 = 3;

#[derive(Serialize, Deserialize, PartialEq)]
struct CheckpointInputs {
    version: u32,
    config: Config,
    case: String,
    region: String,
    region_index: usize,
    seed: u64,
    policy: String,
    fidelity: String,
    ranks: Option<Vec<u64>>,
}

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    inputs: CheckpointInputs,
    state: State,
}

impl Checkpoint {
    fn load_or_create(
        path: &str,
        inputs: CheckpointInputs,
        mode: StudyMode,
    ) -> Result<State, String> {
        let target = std::path::Path::new(path);
        if target.try_exists().map_err(|e| format!("inspect {path}: {e}"))? {
            return Self::resume(path, &inputs);
        }
        let c = &inputs.config;
        let mut state = State::init(c, inputs.seed, inputs.region_index as u64)?;
        let midpoint = state.tasks[c.tasks / 2].start;
        state.run(c, inputs.seed, mode, inputs.fidelity == "packet", midpoint);
        let checkpoint = Self { inputs, state };
        let mut bytes = Vec::new();
        ciborium::into_writer(&checkpoint, &mut bytes)
            .map_err(|e| format!("encode {path}: {e}"))?;
        crate::fs_util::write_atomic(target, &bytes).map_err(|e| format!("write {path}: {e}"))?;
        Ok(checkpoint.state)
    }

    fn resume(path: &str, expected: &CheckpointInputs) -> Result<State, String> {
        let file = fs::File::open(path).map_err(|e| format!("open {path}: {e}"))?;
        let saved: Self = ciborium::from_reader(std::io::BufReader::new(file)).map_err(|e| {
            format!("invalid or obsolete checkpoint {path}: {e}. Use a new checkpoint directory.")
        })?;
        if saved.inputs != *expected || saved.state.tasks.len() != expected.config.tasks {
            return Err(format!(
                "checkpoint inputs changed for {path}. Use a new checkpoint directory."
            ));
        }
        Ok(saved.state)
    }
}

// Two bytes per task, in start order: class index followed by catalog ID.
fn task_stream_sha256(tasks: &[model::Task]) -> String {
    use ring::digest::{SHA256, digest};
    let pairs: Vec<u8> =
        tasks.iter().flat_map(|task| [task.class.index() as u8, task.id as u8]).collect();
    digest(&SHA256, &pairs).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn run(args: &StudyArgs) -> Result<(), String> {
    let raw = fs::read(&args.scenario).map_err(|e| format!("read {}: {e}", args.scenario))?;
    let root: Value =
        serde_json::from_slice(&raw).map_err(|e| format!("parse {}: {e}", args.scenario))?;
    let cases = root.get("cases").and_then(Value::as_object).ok_or("missing cases object")?;
    let seeds_json = root.get("seeds").and_then(Value::as_array).ok_or("missing seeds array")?;
    let regions = root.get("regions").and_then(Value::as_array).ok_or("missing regions array")?;
    let policies =
        root.get("policies").and_then(Value::as_array).ok_or("missing policies array")?;
    if cases.is_empty() {
        return Err("scenario defines no cases".into());
    }
    if args.limit == 0 || seeds_json.is_empty() {
        return Err("no seeds selected (check scenario seeds and seeds-limit)".into());
    }
    if regions.is_empty() {
        return Err("scenario defines no regions".into());
    }
    if policies.is_empty() {
        return Err("scenario defines no policies".into());
    }
    let fidelity = args.fidelity.as_str();
    let packet_fidelity = fidelity == "packet";

    for case in cases.keys() {
        let c = config(&root, case)?;
        for seed in seeds_json.iter().take(args.limit) {
            let seed = seed.as_u64().ok_or("seed is not an unsigned integer")?;
            for (r, region) in regions.iter().enumerate() {
                for mode_json in policies {
                    let mode =
                        StudyMode::parse(mode_json.as_str().ok_or("policy is not a string")?)?;
                    let mut state = if let Some(dir) = &args.checkpoint_dir {
                        let path =
                            format!("{dir}/{case}-{seed}-{r}-{}-{fidelity}.cbor", mode.as_str());
                        let inputs = CheckpointInputs {
                            version: CHECKPOINT_VERSION,
                            config: c.clone(),
                            case: case.clone(),
                            region: region.as_str().ok_or("invalid region name")?.to_owned(),
                            region_index: r,
                            seed,
                            policy: mode.as_str().to_owned(),
                            fidelity: fidelity.to_owned(),
                            ranks: c
                                .external
                                .then(crate::sim_common::external_ranks)
                                .transpose()?,
                        };
                        Checkpoint::load_or_create(&path, inputs, mode)?
                    } else {
                        State::init(&c, seed, r as u64)?
                    };
                    state.run(&c, seed, mode, packet_fidelity, u64::MAX);
                    let m = &state.net.metrics;
                    if !(m.used_background_bytes <= m.background_bytes
                        && m.background_bytes <= m.total_bytes
                        && m.up_bytes <= m.total_bytes
                        && m.energy_j <= c.energy_j
                        && m.queue_peak_bytes <= c.queue_bytes
                        && m.storage_peak_bytes <= c.cache_bytes
                        && m.updates == m.updates_installed
                        && m.updates_installed + m.updates_rejected == m.updates_received
                        && m.updates_received <= m.updates_attempted
                        && m.violations == 0)
                    {
                        return Err(format!(
                            "resource invariant failed for {case}/{seed}/{region}/{}",
                            mode.as_str()
                        ));
                    }
                    let weight =
                        if fidelity == "aggregate" { 1_000_000_000 / c.users as u64 } else { 1 };
                    let mut groups = BTreeMap::<&str, Vec<(Option<u64>, bool, Option<u64>)>>::new();
                    let stream = task_stream_sha256(&state.tasks);
                    for t in state.tasks {
                        groups.entry(t.class.as_str()).or_default().push((t.wait, t.local, t.age))
                    }
                    let record = json!({"case":case,"seed":seed,"region":region,"mode":mode.as_str(),"weight":weight,"resources":m,"task_stream_sha256":stream,"groups":groups});
                    println!("{record}");
                }
            }
        }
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
        eprintln!("study: {err}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests;
