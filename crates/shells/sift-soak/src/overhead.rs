//! NFR-44 — what the attribution that feeds the soak costs: the same workload timed under
//! each allocator, in separate processes, alternated.

use std::process::Command;

use super::*;

/// NFR-44's budget: attribution overhead at or under 2% in release, counters-only.
pub const NFR44_BUDGET: f64 = 0.02;

/// Rounds each benchmark process runs before it starts timing, so the first sync's inserts and
/// the first render's cold caches are not charged to either allocator.
const WARM_ROUNDS: u32 = 5;

/// Run `rounds` reading rounds after [`WARM_ROUNDS`], and time them.
///
/// Under whichever global allocator the calling binary installed, which is the whole point.
///
/// # Why the reading half, and not the whole round
///
/// The whole round waits on durable writes — a sync's transaction, a flushed intent's journal
/// — and a disk's latency varies by tens of percent between one trial and the next, which
/// swamps a 2% budget with noise that has nothing to do with either allocator. The reading
/// half is where the load allocates densely and waits on nothing: MIME parse, sanitize, the
/// cascade, the broker, the list projection, the search. Time spent waiting on a disk
/// allocates nothing and costs the tagging allocator nothing, so the fraction measured here
/// **bounds the whole load's from above** rather than approximating it.
///
/// # Errors
/// The load failed.
pub fn workload(rounds: u32, accounts: usize) -> Result<Span, String> {
    let mut load = Load::new(accounts)?;
    for _ in 0..WARM_ROUNDS {
        load.reading_round()?;
    }
    let cpu = || sift_observe::cpu_time().ok_or("this platform reports no CPU time");
    let start = Instant::now();
    let cpu_start = cpu()?;
    for _ in 0..rounds {
        load.reading_round()?;
    }
    let cpu_end = cpu()?;
    Ok(Span {
        wall: start.elapsed(),
        cpu: cpu_end.saturating_sub(cpu_start),
    })
}

/// One benchmark process's timed span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// Reported, never judged: it charges the trial for everything else the machine ran.
    pub wall: Duration,
    /// CPU time in [`sift_observe::cpu_time`]'s platform units. **What the verdict reads.**
    pub cpu: u64,
}

/// The entry point both binaries share for `workload <rounds> [accounts]`: print the timed
/// span as `<wall nanoseconds> <cpu units>` and nothing else, because the parent reads it.
pub fn workload_main(args: &[String]) -> std::process::ExitCode {
    let parse = |i: usize, default: u32| -> Result<u32, String> {
        args.get(i).map_or(Ok(default), |s| {
            s.parse().map_err(|_| format!("`{s}` is not a count"))
        })
    };
    let result = parse(0, 100)
        .and_then(|rounds| Ok((rounds, parse(1, 3)?)))
        .and_then(|(rounds, accounts)| workload(rounds, accounts as usize));
    match result {
        Ok(span) => {
            println!("{} {}", span.wall.as_nanos(), span.cpu);
            std::process::ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("workload: {why}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// What NFR-44's benchmark measured.
#[derive(Debug, Clone)]
pub struct Overhead {
    /// Each trial's span under the tagging allocator.
    pub tagged: Vec<Span>,
    /// Each trial's span under the system allocator alone.
    pub baseline: Vec<Span>,
}

impl Overhead {
    /// The median, across trials, of each trial's tagged CPU time over its own baseline's,
    /// less one.
    ///
    /// **CPU time** rather than wall time, because wall time on a shared machine charges a
    /// trial for every other process that ran beside it — measured at tens of percent between
    /// adjacent trials, which a 2% budget cannot be resolved through.
    ///
    /// **Paired**, because the two halves of one trial run back to back and share whatever
    /// the machine was doing then; a ratio of two independent medians would compare a quiet
    /// minute's baseline against a busy minute's tagged run.
    ///
    /// **The median**, because a trial disturbed anyway is an outlier in one direction and a
    /// mean would let it decide the verdict.
    #[must_use]
    pub fn fraction(&self) -> f64 {
        let ratios = self.ratios();
        ratios.get(ratios.len() / 2).copied().unwrap_or(f64::NAN)
    }

    /// Each trial's paired ratio, less one, sorted.
    fn ratios(&self) -> Vec<f64> {
        let mut ratios: Vec<f64> = self
            .tagged
            .iter()
            .zip(&self.baseline)
            .map(|(t, b)| t.cpu as f64 / b.cpu.max(1) as f64 - 1.0)
            .collect();
        ratios.sort_by(f64::total_cmp);
        ratios
    }

    /// How far the median could plausibly be from the truth: the standard error of a median,
    /// with the spread estimated from the interquartile range so that one disturbed trial
    /// does not inflate it.
    ///
    /// `IQR / 1.349` estimates a standard deviation, and `1.2533 σ / √n` is a median's
    /// standard error. Both are the textbook constants; neither is tuned to this workload.
    #[must_use]
    pub fn uncertainty(&self) -> f64 {
        let ratios = self.ratios();
        let n = ratios.len();
        if n < 4 {
            return f64::INFINITY;
        }
        let iqr = ratios[(3 * n) / 4] - ratios[n / 4];
        1.2533 * (iqr / 1.349) / (n as f64).sqrt()
    }

    /// NFR-44's verdict, where the measurement can support one.
    ///
    /// A pass needs the median **and two standard errors** inside the budget, and a failure
    /// needs them all outside it. Anything between is no verdict: a machine too noisy to
    /// resolve 2% must say so rather than report whichever side of the line the noise landed
    /// on — which, on a shared machine, it measurably does from one run to the next.
    #[must_use]
    pub fn verdict(&self) -> Option<bool> {
        let (f, e) = (self.fraction(), 2.0 * self.uncertainty());
        if f + e <= NFR44_BUDGET {
            Some(true)
        } else if f - e > NFR44_BUDGET {
            Some(false)
        } else {
            None
        }
    }
}

/// NFR-44: the same workload under each allocator, in separate processes, alternated.
///
/// Separate processes because a global allocator is chosen per binary; alternated, and the
/// order swapped every trial, so a machine that warms or throttles over the run charges both
/// sides equally rather than whichever ran second.
///
/// # Errors
/// A benchmark process could not be started, failed, or printed something that is not a span.
pub fn overhead(
    tagged_exe: &Path,
    baseline_exe: &Path,
    rounds: u32,
    trials: u32,
    accounts: usize,
) -> Result<Overhead, String> {
    let once = |exe: &Path| -> Result<Span, String> {
        let output = Command::new(exe)
            .args(["workload", &rounds.to_string(), &accounts.to_string()])
            .output()
            .map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
        if !output.status.success() {
            return Err(format!(
                "{} failed: {}",
                exe.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        parse_span(&text)
            .ok_or_else(|| format!("{} printed `{}`, not a span", exe.display(), text.trim()))
    };
    let mut result = Overhead {
        tagged: Vec::new(),
        baseline: Vec::new(),
    };
    for trial in 0..trials.max(1) {
        if trial % 2 == 0 {
            result.baseline.push(once(baseline_exe)?);
            result.tagged.push(once(tagged_exe)?);
        } else {
            result.tagged.push(once(tagged_exe)?);
            result.baseline.push(once(baseline_exe)?);
        }
    }
    Ok(result)
}

/// Read what [`workload_main`] prints.
fn parse_span(text: &str) -> Option<Span> {
    let mut words = text.split_whitespace();
    let wall = Duration::from_nanos(words.next()?.parse().ok()?);
    let cpu = words.next()?.parse().ok()?;
    words.next().is_none().then_some(Span { wall, cpu })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_overhead_is_the_median_paired_cpu_ratio_and_ignores_wall_time() {
        // Wall time is deliberately wild here, and the third trial is a disturbed outlier:
        // neither may move the verdict.
        let span = |wall_ms: u64, cpu: u64| Span {
            wall: Duration::from_millis(wall_ms),
            cpu,
        };
        let o = Overhead {
            tagged: vec![span(900, 101), span(1, 100), span(5, 500)],
            baseline: vec![span(1, 100), span(900, 100), span(5, 10)],
        };
        assert!((o.fraction() - 0.01).abs() < 1e-9, "{}", o.fraction());
    }

    fn trials(ratios_percent: &[u64]) -> Overhead {
        let span = |cpu| Span {
            wall: Duration::ZERO,
            cpu,
        };
        Overhead {
            tagged: ratios_percent
                .iter()
                .map(|p| span(10_000 + p * 100))
                .collect(),
            baseline: ratios_percent.iter().map(|_| span(10_000)).collect(),
        }
    }

    #[test]
    fn a_quiet_measurement_inside_the_budget_passes() {
        assert_eq!(trials(&[0, 1, 1, 1, 1, 1, 1, 1, 2]).verdict(), Some(true));
    }

    #[test]
    fn a_quiet_measurement_beyond_the_budget_fails() {
        assert_eq!(trials(&[5, 6, 6, 6, 6, 6, 6, 6, 7]).verdict(), Some(false));
    }

    #[test]
    fn a_noisy_measurement_is_no_verdict_whichever_side_its_median_fell() {
        // Observed on a shared machine: paired ratios spread across tens of percent, and the
        // median landing on either side of 2% from one run to the next.
        let noisy = trials(&[0, 0, 0, 1, 1, 30, 30, 30, 30]);
        assert!(noisy.fraction() < NFR44_BUDGET);
        assert_eq!(noisy.verdict(), None);
        assert_eq!(
            trials(&[1, 1]).verdict(),
            None,
            "two trials resolve nothing"
        );
    }

    #[test]
    fn a_span_is_read_back_exactly_as_printed() {
        assert_eq!(
            parse_span("1500 42\n"),
            Some(Span {
                wall: Duration::from_nanos(1500),
                cpu: 42
            })
        );
        assert_eq!(parse_span("1500"), None);
        assert_eq!(parse_span("1500 42 7"), None);
    }

    #[test]
    fn the_benchmark_workload_runs_and_is_timed() {
        let span = workload(3, 1).expect("the workload");
        assert!(span.wall > Duration::ZERO);
    }
}
