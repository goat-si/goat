//! mesh-30: a fake goat2 host with 30 synthetic machines and 10,000 cards, its control and
//! metrics endpoint, a CPU sampler and the gates of PRD perf.md #14 (docs/parity/mesh-30.md).
//!
//! The fake host exists only to measure the renderer. Its batching, cursor and epoch logic model
//! the PRD's invariants; they are not the specification of goat2-host.

pub mod batch;
pub mod cpu;
pub mod gate;
pub mod http;
pub mod metrics;
pub mod real_gate;
pub mod real_runner;
pub mod remotes;
pub mod server;
pub mod world;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::time::Duration;

const USAGE: &str = "usage:
  goat2-parity-mesh-host remotes
  goat2-parity-mesh-host [serve] [--port N] [--control-port N] [--token T] [--machines 30]
      [--cards 10000] [--churn-pct 5] [--churn-every-ms 1000] [--batch-ms 16] [--no-churn]
      [--needs-you-per-machine 1] [--queue-cap-bytes 8388608] [--seed N]
  goat2-parity-mesh-host sample-cpu --root-pid PID --control URL --out FILE [--host-pid PID]
      [--phase hidden] [--interval-ms 250]
  goat2-parity-mesh-host gate --out DIR [--metrics FILE] [--spec FILE] [--cpu FILE]
      --spec-exit CODE
  goat2-parity-mesh-host kill-tree --root-pid PID [--grace-ms 3000]";

fn value<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, String> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))
}

fn number<T: std::str::FromStr>(args: &[String], i: &mut usize, flag: &str) -> Result<T, String> {
    let v = value(args, i, flag)?;
    v.parse()
        .map_err(|_| format!("{flag}: not a number: {v}\n{USAGE}"))
}

pub fn parse_serve(args: &[String]) -> Result<server::HostConfig, String> {
    let mut cfg = server::HostConfig::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" => cfg.port = number(args, &mut i, "--port")?,
            "--control-port" => cfg.control_port = number(args, &mut i, "--control-port")?,
            "--token" => cfg.token = Some(value(args, &mut i, "--token")?.to_owned()),
            "--machines" => cfg.world.machines = number(args, &mut i, "--machines")?,
            "--cards" => cfg.world.cards = number(args, &mut i, "--cards")?,
            "--churn-pct" => cfg.world.churn_pct = number(args, &mut i, "--churn-pct")?,
            "--churn-every-ms" => {
                cfg.churn_every = Duration::from_millis(number(args, &mut i, "--churn-every-ms")?)
            }
            "--batch-ms" => cfg.batch = Duration::from_millis(number(args, &mut i, "--batch-ms")?),
            "--no-churn" => cfg.churn_on = false,
            "--needs-you-per-machine" => {
                cfg.world.needs_you_per_machine = number(args, &mut i, "--needs-you-per-machine")?
            }
            "--queue-cap-bytes" => cfg.queue_cap_bytes = number(args, &mut i, "--queue-cap-bytes")?,
            "--seed" => cfg.world.seed = number(args, &mut i, "--seed")?,
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
        i += 1;
    }
    cfg.validate()?;
    Ok(cfg)
}

fn serve(args: &[String]) -> Result<i32, String> {
    let cfg = parse_serve(args)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async move {
        let running = server::start(cfg).await.map_err(|e| e.to_string())?;
        println!(
            "{}",
            serde_json::to_string(&running.ready).map_err(|e| e.to_string())?
        );
        use std::io::Write;
        let _ = std::io::stdout().flush();
        let _ = tokio::signal::ctrl_c().await;
        Ok(0)
    })
}

fn sample_cpu(args: &[String]) -> Result<i32, String> {
    let mut root_pid = None;
    let mut host_pid = None;
    let mut control = None;
    let mut out = None;
    let mut phase = gate::CPU_PHASE.to_owned();
    let mut interval = Duration::from_millis(250);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--root-pid" => root_pid = Some(number(args, &mut i, "--root-pid")?),
            "--host-pid" => host_pid = Some(number(args, &mut i, "--host-pid")?),
            "--control" => control = Some(value(args, &mut i, "--control")?.to_owned()),
            "--out" => out = Some(PathBuf::from(value(args, &mut i, "--out")?)),
            "--phase" => phase = value(args, &mut i, "--phase")?.to_owned(),
            "--interval-ms" => {
                interval = Duration::from_millis(number(args, &mut i, "--interval-ms")?)
            }
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
        i += 1;
    }
    let args = cpu::SampleArgs {
        root_pid: root_pid.ok_or(format!("--root-pid is required\n{USAGE}"))?,
        host_pid,
        control: control.ok_or(format!("--control is required\n{USAGE}"))?,
        phase,
        out: out.ok_or(format!("--out is required\n{USAGE}"))?,
        interval,
    };
    cpu::run(&args).map_err(|e| e.to_string())?;
    Ok(0)
}

fn read_json<T: serde::de::DeserializeOwned>(path: Option<&PathBuf>) -> Option<T> {
    let text = std::fs::read_to_string(path?).ok()?;
    serde_json::from_str(&text).ok()
}

fn run_gate(args: &[String]) -> Result<i32, String> {
    let mut metrics = None;
    let mut spec = None;
    let mut cpu_file = None;
    let mut out = None;
    let mut spec_exit = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--spec-exit" => spec_exit = Some(number(args, &mut i, "--spec-exit")?),
            "--metrics" => metrics = Some(PathBuf::from(value(args, &mut i, "--metrics")?)),
            "--spec" => spec = Some(PathBuf::from(value(args, &mut i, "--spec")?)),
            "--cpu" => cpu_file = Some(PathBuf::from(value(args, &mut i, "--cpu")?)),
            "--out" => out = Some(PathBuf::from(value(args, &mut i, "--out")?)),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
        i += 1;
    }
    let out = out.ok_or(format!("--out is required\n{USAGE}"))?;
    // The Playwright exit is a gate of its own; a run without it never passes.
    let spec_exit: i32 = spec_exit.ok_or(format!("--spec-exit is required\n{USAGE}"))?;
    let m: Option<metrics::MetricsReport> = read_json(metrics.as_ref());
    let s: Option<serde_json::Value> = read_json(spec.as_ref());
    let c: Option<cpu::CpuReport> = read_json(cpu_file.as_ref());
    let eval = gate::evaluate(m.as_ref(), s.as_ref(), c.as_ref(), Some(spec_exit));
    let show = |p: &Option<PathBuf>| {
        p.as_ref()
            .map_or("(none)".to_owned(), |p| p.display().to_string())
    };
    let inputs = [
        ("host metrics", show(&metrics)),
        ("spec JSON (MESH30_OUT)", show(&spec)),
        ("CPU samples", show(&cpu_file)),
    ];
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    std::fs::write(
        out.join("RESULT.md"),
        gate::markdown(&eval, m.as_ref(), &inputs),
    )
    .map_err(|e| e.to_string())?;
    std::fs::write(
        out.join("RESULT.json"),
        serde_json::to_vec_pretty(&eval).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    for g in &eval.gates {
        println!(
            "{} {}: {}",
            if g.pass { "pass" } else { "FAIL" },
            g.name,
            g.detail
        );
    }
    println!(
        "mesh-30 {}: {}",
        if eval.pass { "PASS" } else { "FAIL" },
        out.join("RESULT.md").display()
    );
    Ok(if eval.pass { 0 } else { 1 })
}

fn kill_tree(args: &[String]) -> Result<i32, String> {
    let mut root_pid = None;
    let mut grace = Duration::from_millis(3000);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--root-pid" => root_pid = Some(number(args, &mut i, "--root-pid")?),
            "--grace-ms" => grace = Duration::from_millis(number(args, &mut i, "--grace-ms")?),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
        i += 1;
    }
    let root = root_pid.ok_or(format!("--root-pid is required\n{USAGE}"))?;
    cpu::kill_tree(root, grace).map_err(|e| e.to_string())?;
    Ok(0)
}

/// The binary's entry: returns the exit code.
pub fn main_with_args(args: &[String]) -> Result<i32, String> {
    match args.first().map(String::as_str) {
        Some("remotes") => {
            if args.len() != 1 {
                return Err(format!("remotes takes no arguments\n{USAGE}"));
            }
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            runtime.block_on(async {
                let ready = remotes::start().await.map_err(|e| e.to_string())?;
                println!(
                    "{}",
                    serde_json::to_string(&ready).map_err(|e| e.to_string())?
                );
                use std::io::Write;
                std::io::stdout().flush().map_err(|e| e.to_string())?;
                tokio::signal::ctrl_c().await.map_err(|e| e.to_string())?;
                Ok(0)
            })
        }
        Some("real-observer") => {
            if args.len() != 3 {
                return Err("usage: real-observer WORK OUT".into());
            }
            let output = real_runner::path(&args[2]);
            let pass = match real_runner::run(&real_runner::path(&args[1]), &output) {
                Ok(pass) => pass,
                Err(error) => {
                    std::fs::create_dir_all(&output).map_err(|e| e.to_string())?;
                    std::fs::write(
                        output.join("RESULT.md"),
                        format!("# mesh-30 observer RESULT\n\nFAIL: {error}\n"),
                    )
                    .map_err(|e| e.to_string())?;
                    std::fs::write(
                        output.join("RESULT.json"),
                        serde_json::to_vec_pretty(
                            &serde_json::json!({"pass": false, "error": error}),
                        )
                        .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?;
                    return Err(error);
                }
            };
            Ok(if pass { 0 } else { 1 })
        }
        Some("serve") => serve(&args[1..]),
        Some("sample-cpu") => sample_cpu(&args[1..]),
        Some("gate") => run_gate(&args[1..]),
        Some("kill-tree") => kill_tree(&args[1..]),
        Some("-h" | "--help") => {
            println!("{USAGE}");
            Ok(0)
        }
        _ => serve(args),
    }
}
