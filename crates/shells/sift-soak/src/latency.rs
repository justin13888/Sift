//! NFR-5 — keystroke-to-results latency over the scale corpus (#296).
//!
//! # What is timed
//!
//! **[`App::search`] itself**, once per keystroke, as a person types: every query in
//! [`CLASSES`] is replayed one character at a time, and each prefix is one search of the whole
//! scope, timed from the call to the report it returns. It is the same steps a shell's search is
//! made in (D-158), run one after another. What a shell adds and this leaves out is the wait for
//! the step in progress and for its loop to come round. The limit is the macOS shell's page,
//! [`LIMIT`], so a keystroke here asks for what a keystroke there does.
//!
//! The scope is FR-19's: every account at once, D-79's merge across all five per-account
//! indexes on every keystroke. One class narrows to the primary account's inbox (FR-20), the
//! largest folder the corpus holds.
//!
//! # How, by the reference environment's protocol
//!
//! **Over several launches.** The protocol takes latency percentiles over at least 200
//! operations across at least five process launches, and discards the first operation of each
//! launch as a separate measurement rather than hiding it as a warm-up. A launch here is a
//! fresh [`App`] opening the corpus's sealed files anew — new connections, an empty page cache,
//! every page decrypted from the file again — and each one replays the whole query set.
//!
//! **The cold paths are their own rows.** D-42 requires NFR-5 measured with page decryption in
//! place on the first search after launch and on the first keystroke after the L2 shed has
//! released database memory. Each launch's first keystroke is the first row, and each launch
//! ends with an L2 shed and one more keystroke, the second.
//!
//! # What is reported
//!
//! p50, p95 and p99 per class, over every warm keystroke of every class, and for the two cold
//! paths, by nearest rank. NFR-5's bound is on the overall p95 and on each cold path's;
//! [`verdict`] names the classes that breach it, so a failure says where to look.
//!
//! # What it is not
//!
//! A figure from whatever machine runs it. NFR-5 is stated on the reference rig
//! (D-136), and nothing here adjusts the bound to the machine. Relevance is not
//! measured either: whether the right message comes first is the relevance corpus's (#102).

use core::time::Duration;
use std::time::Instant;

use sift_app::App;

/// NFR-5's bound on the overall p95.
pub const NFR5_P95: Duration = Duration::from_millis(100);

/// Results asked for per keystroke: the macOS shell's `searchLimit`.
pub const LIMIT: u32 = 200;

/// Where a class's queries search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Every account — FR-19's default.
    Everywhere,
    /// The primary account's inbox only — FR-20's narrowing.
    PrimaryInbox,
}

/// One kind of query, and the ones typed for it.
#[derive(Debug, Clone, Copy)]
pub struct Class {
    pub name: &'static str,
    pub queries: &'static [&'static str],
    pub scope: Scope,
}

/// The query set. Words are the corpus's own vocabulary, so a prefix finds what a person's
/// would; the body class uses words only an opened body carries.
pub const CLASSES: &[Class] = &[
    Class {
        name: "word",
        queries: &["quarterly", "invoice", "kowalski", "itinerary"],
        scope: Scope::Everywhere,
    },
    Class {
        name: "multi-word",
        queries: &[
            "budget review",
            "release notes version",
            "dinner party photos",
        ],
        scope: Scope::Everywhere,
    },
    Class {
        name: "phrase",
        queries: &["\"follow up\"", "\"release notes\""],
        scope: Scope::Everywhere,
    },
    Class {
        name: "operator",
        queries: &["is:unread in:inbox", "is:read in:archive", "from:nakamura"],
        scope: Scope::Everywhere,
    },
    Class {
        name: "mixed",
        queries: &[
            "is:unread budget",
            "from:tanaka invoice",
            "in:inbox quarterly report",
        ],
        scope: Scope::Everywhere,
    },
    Class {
        name: "folder",
        queries: &["quarterly", "is:unread", "travel itinerary"],
        scope: Scope::PrimaryInbox,
    },
    Class {
        name: "cjk",
        queries: &["会議の議事録", "季度报告"],
        scope: Scope::Everywhere,
    },
    Class {
        name: "body",
        queries: &["spreadsheet", "warehouse ledger"],
        scope: Scope::Everywhere,
    },
];

/// Every prefix of `query` a person types on the way to it, one character at a time. A
/// prefix that is only whitespace is skipped, as the shell skips it.
#[must_use]
pub fn keystrokes(query: &str) -> Vec<&str> {
    query
        .char_indices()
        .map(|(i, c)| &query[..i + c.len_utf8()])
        .filter(|p| !p.trim().is_empty())
        .collect()
}

/// The nearest-rank `per_mille` percentile of `sorted`, which must be sorted ascending.
/// Zero where there are no samples.
#[must_use]
pub fn percentile(sorted: &[Duration], per_mille: usize) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let rank = (per_mille * sorted.len()).div_ceil(1000).max(1);
    sorted[rank.min(sorted.len()) - 1]
}

/// One class's distribution, or every class's together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Figures {
    pub class: &'static str,
    pub samples: usize,
    pub p50: Duration,
    pub p95: Duration,
    pub p99: Duration,
    pub max: Duration,
}

impl Figures {
    #[must_use]
    pub fn of(class: &'static str, samples: &mut [Duration]) -> Self {
        samples.sort_unstable();
        Self {
            class,
            samples: samples.len(),
            p50: percentile(samples, 500),
            p95: percentile(samples, 950),
            p99: percentile(samples, 990),
            max: samples.last().copied().unwrap_or_default(),
        }
    }
}

/// The protocol's floor on launches.
pub const PROTOCOL_LAUNCHES: u32 = 5;

/// A replay's figures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub launches: u32,
    /// Warm keystrokes, per class.
    pub classes: Vec<Figures>,
    /// Every warm keystroke of every class: what NFR-5's p95 is stated over.
    pub overall: Figures,
    /// Each launch's first search.
    pub cold_launch: Figures,
    /// Each launch's first keystroke after the L2 shed.
    pub after_shed: Figures,
    /// Queries whose last keystroke found nothing in the last launch, so a run that found
    /// nothing is visible as one: a search answering nothing quickly is not a fast search.
    pub empty_queries: Vec<&'static str>,
    /// Every keystroke whose own median over the launches is past [`NFR5_P95`], slowest first:
    /// a class names a kind of query, and what to fix is what was typed.
    pub over: Vec<Keystroke>,
}

/// One keystroke that breached, and its median over the launches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keystroke {
    pub class: &'static str,
    pub typed: &'static str,
    pub median: Duration,
}

/// The keystrokes whose median is past the bound, slowest first.
fn over(per_key: Vec<((usize, &'static str), Vec<Duration>)>) -> Vec<Keystroke> {
    let mut over: Vec<Keystroke> = per_key
        .into_iter()
        .map(|((class, typed), mut samples)| {
            samples.sort_unstable();
            Keystroke {
                class: CLASSES[class].name,
                typed,
                median: percentile(&samples, 500),
            }
        })
        .filter(|k| k.median > NFR5_P95)
        .collect();
    over.sort_by_key(|k| core::cmp::Reverse(k.median));
    over
}

/// Replay every class's queries over `launches` launches, each a fresh application from
/// `launch`. `primary` is the account the folder class narrows to; its inbox is the folder.
///
/// # Errors
/// A launch failed, the primary account or its inbox does not exist, or a search refused.
pub fn replay(
    launch: &mut dyn FnMut() -> Result<App, String>,
    primary: &str,
    launches: u32,
) -> Result<Run, String> {
    let mut per_class: Vec<Vec<Duration>> = vec![Vec::new(); CLASSES.len()];
    let mut cold = Vec::new();
    let mut shed = Vec::new();
    let mut empty_queries = Vec::new();
    // A prefix two queries of a class share is one keystroke, typed twice.
    let mut per_key: std::collections::BTreeMap<(usize, &'static str), Vec<Duration>> =
        std::collections::BTreeMap::new();
    for n in 0..launches {
        let mut app = launch()?;
        let inbox = sift_app::folder::folders(app.account(primary)?)?
            .into_iter()
            .find(|f| f.role.as_deref() == Some("Inbox"))
            .ok_or_else(|| format!("account `{primary}` has no inbox"))?
            .id;
        let last_launch = n + 1 == launches;
        let mut first = true;
        for (index, (class, samples)) in CLASSES.iter().zip(&mut per_class).enumerate() {
            let (account, folder) = match class.scope {
                Scope::Everywhere => (None, None),
                Scope::PrimaryInbox => (Some(primary), Some(inbox)),
            };
            for query in class.queries {
                let mut last_hits = 0;
                for prefix in keystrokes(query) {
                    let (took, hits) = timed(&mut app, prefix, account, folder)?;
                    last_hits = hits;
                    // The first operation of a launch is its own measurement, never a warm one.
                    if core::mem::take(&mut first) {
                        cold.push(took);
                    } else {
                        samples.push(took);
                        per_key.entry((index, prefix)).or_default().push(took);
                    }
                }
                if last_launch && last_hits == 0 {
                    empty_queries.push(*query);
                }
            }
        }
        // D-42's second cold path: database memory released by the L2 shed, then a keystroke.
        app.memory_pressure(sift_governor::Pressure::Warning);
        if app.tier() != sift_governor::Tier::L2 {
            return Err(format!(
                "the L2 shed did not happen (tier {:?})",
                app.tier()
            ));
        }
        shed.push(timed(&mut app, CLASSES[0].queries[0], None, None)?.0);
    }

    let mut all: Vec<Duration> = per_class.iter().flatten().copied().collect();
    Ok(Run {
        launches,
        classes: CLASSES
            .iter()
            .zip(&mut per_class)
            .map(|(c, s)| Figures::of(c.name, s))
            .collect(),
        overall: Figures::of("overall", &mut all),
        cold_launch: Figures::of("cold launch", &mut cold),
        after_shed: Figures::of("after L2", &mut shed),
        empty_queries,
        over: over(per_key.into_iter().collect()),
    })
}

/// One keystroke: how long the search took, and how many hits it returned.
fn timed(
    app: &mut App,
    input: &str,
    account: Option<&str>,
    folder: Option<i64>,
) -> Result<(Duration, usize), String> {
    let started = Instant::now();
    let report = app.search_in(input, account, folder, LIMIT)?;
    Ok((started.elapsed(), report.hits.len()))
}

/// Whether `run` meets NFR-5: `Ok` where the overall p95 and each cold path's p95 are within
/// [`NFR5_P95`], and otherwise the classes to blame. A cold path over the bound is named
/// itself; an overall p95 over it names every warm class whose own p95 is over, or, where none
/// is on its own, the one with the highest.
///
/// # Errors
/// A p95 the bound covers exceeds it.
pub fn verdict(run: &Run) -> Result<(), Vec<&'static str>> {
    let mut blamed: Vec<&'static str> = [&run.cold_launch, &run.after_shed]
        .into_iter()
        .filter(|c| c.p95 > NFR5_P95)
        .map(|c| c.class)
        .collect();
    if run.overall.p95 > NFR5_P95 {
        let over: Vec<&'static str> = run
            .classes
            .iter()
            .filter(|c| c.p95 > NFR5_P95)
            .map(|c| c.class)
            .collect();
        if over.is_empty() {
            blamed.extend(run.classes.iter().max_by_key(|c| c.p95).map(|c| c.class));
        } else {
            blamed.extend(over);
        }
    }
    if blamed.is_empty() {
        Ok(())
    } else {
        Err(blamed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn keystrokes_are_every_prefix_by_character_skipping_blank_ones() {
        assert_eq!(keystrokes("is:u"), ["i", "is", "is:", "is:u"]);
        assert_eq!(keystrokes(" a b"), [" a", " a ", " a b"]);
        assert_eq!(keystrokes("a b"), ["a", "a ", "a b"]);
        assert_eq!(keystrokes("会議"), ["会", "会議"]);
    }

    #[test]
    fn percentiles_are_by_nearest_rank() {
        let sorted: Vec<Duration> = (1..=100).map(|n| MS * n).collect();
        assert_eq!(percentile(&sorted, 500), MS * 50);
        assert_eq!(percentile(&sorted, 950), MS * 95);
        assert_eq!(percentile(&sorted, 990), MS * 99);
        assert_eq!(percentile(&sorted[..1], 990), MS);
        assert_eq!(percentile(&[], 950), Duration::ZERO);
    }

    fn figures(class: &'static str, p95: Duration) -> Figures {
        Figures {
            class,
            samples: 1,
            p50: p95,
            p95,
            p99: p95,
            max: p95,
        }
    }

    fn run(classes: &[(&'static str, Duration)], overall: Duration, cold: Duration) -> Run {
        Run {
            launches: 1,
            classes: classes.iter().map(|(c, d)| figures(c, *d)).collect(),
            overall: figures("overall", overall),
            cold_launch: figures("cold launch", cold),
            after_shed: figures("after L2", MS),
            empty_queries: Vec::new(),
            over: Vec::new(),
        }
    }

    #[test]
    fn the_keystrokes_over_the_bound_are_named_slowest_first_by_their_median() {
        let named = over(vec![
            ((0, "q"), vec![MS * 90, MS * 500, MS * 95]),
            ((0, "qu"), vec![MS * 120, MS * 110, MS * 130]),
            ((3, "is:"), vec![MS * 300, MS * 10, MS * 200]),
        ]);
        let named: Vec<_> = named.iter().map(|k| (k.class, k.typed, k.median)).collect();
        // One slow launch of `q` is noise, not a keystroke over the bound.
        assert_eq!(
            named,
            [("operator", "is:", MS * 200), ("word", "qu", MS * 120)]
        );
    }

    #[test]
    fn the_verdict_is_on_the_overall_p95_and_names_the_class_that_breached() {
        assert_eq!(verdict(&run(&[("word", MS * 300)], MS * 100, MS)), Ok(()));
        assert_eq!(
            verdict(&run(&[("word", MS * 20), ("body", MS * 140)], MS * 101, MS)),
            Err(vec!["body"])
        );
        // None over on its own, and the worst is still named.
        assert_eq!(
            verdict(&run(&[("word", MS * 90), ("cjk", MS * 99)], MS * 101, MS)),
            Err(vec!["cjk"])
        );
    }

    #[test]
    fn a_cold_path_over_the_bound_fails_on_its_own() {
        assert_eq!(
            verdict(&run(&[("word", MS)], MS, MS * 101)),
            Err(vec!["cold launch"])
        );
    }

    #[test]
    fn a_replay_over_a_small_corpus_times_every_class_and_finds_something() {
        let dir = std::env::temp_dir().join(format!("sift-latency-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let scratch = sift_corpus::Scratch {
            options: sift_corpus::Options {
                shape: sift_corpus::Shape::SCALE.divided(1000).expect("divide"),
                ..sift_corpus::Options::scale()
            },
            opened_percent: 50,
        };
        let written = sift_corpus::into_app(&mut App::new(), &dir, &scratch, &mut |_| {});
        let mut launch = || {
            let mut app = App::new();
            sift_corpus::attach(&mut app, &dir, &scratch).map_err(|e| e.to_string())?;
            Ok(app)
        };
        let launches = 2;
        let replayed = written
            .map_err(|e| e.to_string())
            .and_then(|_| replay(&mut launch, "Corpus 1", launches));
        let _ = std::fs::remove_dir_all(&dir);
        let run = replayed.expect("replay");

        assert_eq!(run.classes.len(), CLASSES.len());
        assert_eq!(run.cold_launch.samples, 2);
        assert_eq!(run.after_shed.samples, 2);
        for (figures, class) in run.classes.iter().zip(CLASSES) {
            let typed: usize = class.queries.iter().map(|q| keystrokes(q).len()).sum();
            // Each launch's first keystroke is the cold row's, not its class's.
            let first = usize::from(core::ptr::eq(class, &CLASSES[0]));
            assert_eq!(figures.samples, 2 * (typed - first), "{}", class.name);
            assert!(figures.p50 <= figures.p95 && figures.p95 <= figures.p99);
        }
        assert_eq!(
            run.overall.samples,
            run.classes.iter().map(|c| c.samples).sum::<usize>()
        );
        // Five hundred messages are too few for every query to land, but not for most.
        assert!(
            run.empty_queries.len() < 6,
            "nothing found for {:?}",
            run.empty_queries
        );
    }
}
