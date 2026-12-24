//! NFR-5's search-latency benchmark (#296): build the scale corpus, replay typed queries
//! against `App::search`, and fail where the overall p95 exceeds 100 ms.
//!
//! ```text
//! sift-bench-search --dir DIR [--divide N] [--seed N] [--launches N] [--opened PERCENT]
//! ```
//!
//! `--dir` is a scratch directory the benchmark owns: it must not exist or be empty, it holds
//! the sealed account files while the run lasts, and it is removed when the run ends. No
//! credential store is touched, nothing reaches the network, and the corpus is the same for one
//! seed on every machine. `--divide 100` is the smoke size CI runs per change. `--launches`
//! defaults to the reference environment protocol's five.
//!
//! Exits 0 when the overall p95 and both cold paths' are within NFR-5's 100 ms, 1 when one is
//! not — naming the query classes that breached — and 64 when the run could not be made.
//!
//! The figure is the machine's it ran on, which it prints first. NFR-5 is stated on the
//! reference rig (D-136), so a figure from anywhere else is evidence about that machine and not
//! a measurement of the requirement.

// Printing the figures is what a benchmark *is*.
#![allow(clippy::print_stdout, clippy::print_stderr)]

/// D-24's tagging allocator, as a release build ships it: NFR-5 is a property of the product.
#[global_allocator]
static ALLOC: sift_alloc::Tagging<std::alloc::System> = sift_alloc::Tagging(std::alloc::System);

use sift_corpus::{Options, Progress, Scratch};
use sift_soak::latency::{self, Figures, NFR5_P95};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage: sift-bench-search --dir DIR [--divide N] [--seed N] [--launches N] \
                     [--opened PERCENT]";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("sift-bench-search: {e}");
            ExitCode::from(64)
        }
    }
}

/// The scratch directory, removed however the run ends.
struct Owned(PathBuf);

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(args: Vec<String>) -> Result<ExitCode, String> {
    let mut dir: Option<PathBuf> = None;
    let mut options = Options::scale();
    let mut divisor = 1u64;
    let mut launches = latency::PROTOCOL_LAUNCHES;
    let mut opened = Scratch::DEFAULT_OPENED_PERCENT;
    let mut it = args.into_iter();
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))
        };
        match flag.as_str() {
            "--dir" => dir = Some(PathBuf::from(value()?)),
            "--divide" => divisor = number(&flag, &value()?)?,
            "--seed" => options.seed = number(&flag, &value()?)?,
            "--launches" => {
                launches = u32::try_from(number(&flag, &value()?)?)
                    .map_err(|_| "--launches is too large".to_owned())?;
            }
            "--opened" => opened = number(&flag, &value()?)?.min(100),
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            other => return Err(format!("unknown argument `{other}`\n{USAGE}")),
        }
    }
    let dir = dir.ok_or_else(|| format!("--dir is required\n{USAGE}"))?;
    if launches == 0 {
        return Err("--launches must be at least 1".to_owned());
    }
    if std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_some()) {
        return Err(format!(
            "{} is not empty; the benchmark writes only into a directory of its own",
            dir.display()
        ));
    }
    options.shape = options.shape.divided(divisor).map_err(|e| e.to_string())?;
    let owned = Owned(dir);

    machine();
    let shape = options.shape;
    println!(
        "corpus:  {} accounts, {} messages, a {}-message inbox, {opened}% of bodies opened, \
         seed {}{}",
        shape.accounts,
        shape.messages,
        shape.inbox,
        options.seed,
        if divisor > 1 {
            format!(" (the scale corpus divided by {divisor})")
        } else {
            String::new()
        }
    );

    let mut app = sift_app::App::new();
    let started = Instant::now();
    // A line per account, when it is written: a CI log is not a terminal to redraw.
    let mut progress = |p: Progress| {
        if p.written == p.total {
            eprintln!(
                "  account {}: {} messages ({:.1?})",
                p.account + 1,
                p.total,
                started.elapsed()
            );
        }
    };
    let scratch = Scratch {
        options,
        opened_percent: opened,
    };
    let written = sift_corpus::into_app(&mut app, &owned.0, &scratch, &mut progress)
        .map_err(|e| e.to_string())?;
    println!(
        "built:   {} messages, {} bodies indexed, {} bytes sealed on disk, in {:.1?}",
        written.report.messages(),
        written.opened,
        written.report.file_bytes(),
        started.elapsed()
    );

    let primary = written
        .report
        .accounts
        .first()
        .map(|a| a.display_name.clone())
        .ok_or("the corpus has no accounts")?;
    // The writing application is closed before the first launch, so no launch shares its
    // connections or its page cache.
    drop(app);

    let replayed = Instant::now();
    let mut launch = || {
        let mut app = sift_app::App::new();
        sift_corpus::attach(&mut app, &owned.0, &scratch).map_err(|e| e.to_string())?;
        Ok(app)
    };
    let run = latency::replay(&mut launch, &primary, launches)?;
    println!(
        "replay:  {launches} launch(es), each the whole query set, limit {}, in {:.1?}{}",
        latency::LIMIT,
        replayed.elapsed(),
        if launches < latency::PROTOCOL_LAUNCHES {
            format!(
                " — fewer than the protocol's {} launches",
                latency::PROTOCOL_LAUNCHES
            )
        } else {
            String::new()
        }
    );
    println!();
    println!(
        "{:<12} {:>8} {:>10} {:>10} {:>10} {:>10}",
        "class", "keys", "p50", "p95", "p99", "max"
    );
    for f in &run.classes {
        row(f);
    }
    row(&run.overall);
    row(&run.cold_launch);
    row(&run.after_shed);
    if !run.empty_queries.is_empty() {
        println!(
            "\nno results at the last keystroke of: {:?}",
            run.empty_queries
        );
    }
    if !run.over.is_empty() {
        println!(
            "\n{} keystroke(s) with a median over {}, slowest first:",
            run.over.len(),
            ms(NFR5_P95)
        );
        for k in run.over.iter().take(20) {
            println!("{:<12} {:>10}  {}", k.class, ms(k.median), k.typed);
        }
    }
    drop(owned);

    let summary = format!(
        "overall p95 {}, cold launch p95 {}, after L2 p95 {}, bound {}",
        ms(run.overall.p95),
        ms(run.cold_launch.p95),
        ms(run.after_shed.p95),
        ms(NFR5_P95)
    );
    Ok(match latency::verdict(&run) {
        Ok(()) => {
            println!("\nNFR-5: pass — {summary}");
            ExitCode::SUCCESS
        }
        Err(classes) => {
            println!(
                "\nNFR-5: FAIL — {summary}; breached by: {}",
                classes.join(", ")
            );
            ExitCode::FAILURE
        }
    })
}

fn row(f: &Figures) {
    println!(
        "{:<12} {:>8} {:>10} {:>10} {:>10} {:>10}",
        f.class,
        f.samples,
        ms(f.p50),
        ms(f.p95),
        ms(f.p99),
        ms(f.max)
    );
}

fn ms(d: core::time::Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1000.0)
}

/// What the figures were measured on — printed first, because they mean nothing without it.
fn machine() {
    let cpus = std::thread::available_parallelism().map_or(0, std::num::NonZeroUsize::get);
    println!(
        "machine: {} {}, {cpus} logical CPUs, {}, {} build — counts for NFR-5 only on \
         D-136's reference rig",
        std::env::consts::OS,
        std::env::consts::ARCH,
        cpu_model().unwrap_or_else(|| "CPU model unknown".to_owned()),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
}

#[cfg(target_os = "macos")]
fn cpu_model() -> Option<String> {
    let out = std::process::Command::new("sysctl")
        .args(["-n", "machdep.cpu.brand_string", "hw.memsize"])
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let mut lines = text.lines();
    let model = lines.next()?.trim().to_owned();
    let memory = lines
        .next()
        .and_then(|m| m.trim().parse::<u64>().ok())
        .map_or_else(String::new, |b| format!(", {} GiB", b >> 30));
    Some(format!("{model}{memory}"))
}

#[cfg(not(target_os = "macos"))]
fn cpu_model() -> Option<String> {
    let info = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    info.lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, m)| m.trim().to_owned())
}

fn number(flag: &str, text: &str) -> Result<u64, String> {
    text.parse()
        .map_err(|_| format!("{flag} takes a whole number, not `{text}`"))
}
