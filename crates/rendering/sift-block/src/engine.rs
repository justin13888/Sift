//! D-10 — the filter engine as authority, compiled engine rules as backstop.
//!
//! # Two layers, and what their disagreement means
//!
//! The filter engine is **the authority**: it decides. Rules compiled into the web engine's
//! own content-rule format are **the backstop**: they exist so that a failure in the first
//! layer is a degradation rather than an incident.
//!
//! > "**If the two ever disagree, that is a bug**, and the debug view MUST surface the
//! > disagreement rather than silently taking either answer."
//!
//! Silently taking either answer is the tempting behaviour and it destroys the value of
//! having two layers: an authority that has started saying the wrong thing looks exactly
//! like one that is working, and the backstop that would have caught it has been overruled
//! without anybody being told.
//!
//! Both layers are generated from the **same rule source**, which is what makes a
//! disagreement a real signal rather than two parsers differing about syntax.
//!
//! # An absent authority denies
//!
//! With no engine loaded — before the first list parse completes, or after L1 has shed the
//! 40 MB NFR-42 budgets — **every remote fetch is refused.** Three things follow, and each
//! is easy to get wrong:
//!
//! - Sift **MUST NOT** silently fall through to the compiled backstop. The backstop is a
//!   second opinion, not a replacement authority.
//! - Sift **may not reload the engine on demand**: a 40 MB allocation in response to a
//!   pressure signal is the shed undoing itself.
//! - The reason recorded for FR-33 **names the shed rather than a rule**, because there was
//!   no rule. Telling a user their image matched a filter would send them looking for one.
//!
//! The engine returns when pressure has been clear for L-19 **and a window is open** — not
//! when a *new* window opens, which is the difference D-93's hysteresis makes.

use adblock::Engine;
use adblock::content_blocking::{CbRule, CbType, ignore_previous_fp_documents};
use adblock::lists::{FilterSet, ParseOptions, ParsedLine, RuleTypes, parse_filter};
use adblock::request::Request;

/// What a layer said about one resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Block,
}

/// The outcome of consulting both layers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Both layers agree.
    Agreed(Verdict),
    /// **A bug**, surfaced rather than resolved. The authority's answer is used so the
    /// product keeps working; the disagreement is reported so somebody can look at it.
    Disagreed {
        authority: Verdict,
        backstop: Verdict,
    },
    /// No authority is loaded. Refused, and the reason names the shed.
    AbsentAuthority,
}

impl Decision {
    /// Whether the resource may be fetched.
    #[must_use]
    pub const fn permits_fetch(&self) -> bool {
        matches!(
            self,
            Self::Agreed(Verdict::Allow)
                | Self::Disagreed {
                    authority: Verdict::Allow,
                    ..
                }
        )
    }
}

/// The filter engine, and the compiled rules generated from the same source.
pub struct Blocker {
    /// The authority. Decides.
    engine: Engine,
    /// The backstop's decision, evaluated over **exactly the rules that survived conversion
    /// into the engine's content-rule format**.
    ///
    /// This is the point. Not every uBlock rule has a content-blocking equivalent, so the
    /// realistic disagreement is not "two matchers differ about a regex" — it is **a rule
    /// the authority enforces that silently did not make it into the backstop at all**.
    /// Evaluating the surviving subset with the same matcher isolates precisely that, and
    /// nothing else.
    backstop: Engine,
    /// The artefact installed with the body view's configuration — the same bytes the web
    /// engine enforces: the rules as the content-rule JSON both target engines compile.
    ///
    /// Held serialized rather than as parsed rules because that is NFR-42's largest line.
    /// With EasyList and EasyPrivacy loaded the parsed form is several times the size of its
    /// JSON and alone overruns the 40 MB, and the web engine consumes the JSON anyway.
    compiled: String,
    /// How many rules `compiled` holds.
    compiled_count: usize,
    /// How many rules were dropped by the conversion. A non-zero count is not a fault; it
    /// is the size of the gap between the two layers, and FR-34 shows it.
    unconverted: usize,
}

impl core::fmt::Debug for Blocker {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Blocker")
            .field("compiled_rules", &self.compiled_count)
            .field("unconverted", &self.unconverted)
            .finish_non_exhaustive()
    }
}

/// FR-27's bundled email list, as it ships — D-111 puts every list inside the binary.
///
/// Compiled in rather than read from disk, because a list read from a path at run time is a
/// list something other than the build can change, and D-111's whole argument is that the
/// integrity of list content is the integrity of the build.
///
/// It is also how **NFR-43** holds: an update is a new build, never a fetch, so nothing about
/// updating can block rendering, and a list compiled in can be stale but never absent.
pub const BUNDLED_EMAIL_LIST: &str = include_str!("../lists/email.txt");

/// FR-27's standard blocking list, EasyList, vendored at the upstream revision its header
/// records and taken under GPL-3.0 (D-112). `lists/EASYLIST-NOTICE` is its notice, says
/// which revision this is and how it is refreshed, and `lists/COPYING.GPL-3.0` is the licence.
///
/// **Only the Cask and Flatpak builds carry it**, through the `public-lists` feature: D-112
/// keeps it out of a channel whose terms GPL-3.0 forbids, and the compiled rule form ships
/// only where its list does. The test build reads it too, so the vendored text is exercised
/// by `cargo test` whatever the shipped feature set is — the tests never enter a binary.
#[cfg(any(test, feature = "public-lists"))]
pub const BUNDLED_EASYLIST: &str = include_str!("../lists/easylist.txt");

/// FR-27's standard privacy list, EasyPrivacy, under the same terms and gate as
/// [`BUNDLED_EASYLIST`].
#[cfg(any(test, feature = "public-lists"))]
pub const BUNDLED_EASYPRIVACY: &str = include_str!("../lists/easyprivacy.txt");

/// Every list this build carries, in the order they are parsed.
///
/// The email list is in every build. EasyList and EasyPrivacy join it only where the
/// `public-lists` feature is on — the Cask and Flatpak builds D-112 allows.
#[must_use]
pub const fn bundled_lists() -> &'static [&'static str] {
    #[cfg(feature = "public-lists")]
    {
        &[BUNDLED_EMAIL_LIST, BUNDLED_EASYLIST, BUNDLED_EASYPRIVACY]
    }
    #[cfg(not(feature = "public-lists"))]
    {
        &[BUNDLED_EMAIL_LIST]
    }
}

impl Blocker {
    /// The authority this build ships: every bundled list, parsed into both layers.
    ///
    /// The email list everywhere, and EasyList and EasyPrivacy in the builds D-112 lets carry
    /// them ([`bundled_lists`]). One call either way, so the one caller that loads the engine
    /// does not know which build it is in.
    ///
    /// This is the 40 MB NFR-42 budgets, and it is **not** built on demand: the application
    /// builds it only when the governor says the engine may return and a window is open.
    #[must_use]
    pub fn bundled() -> Self {
        Self::from_lists(bundled_lists())
    }

    /// Build both layers from one rule source.
    ///
    /// FR-27's lists are uBlock-syntax, which is what makes the mature public lists
    /// consumable directly rather than through a translation nobody maintains.
    #[must_use]
    pub fn from_rules(rules: &[String]) -> Self {
        Self::from_text(rules.join("\n"))
    }

    /// Build both layers from whole lists, concatenated into one rule source.
    #[must_use]
    pub fn from_lists(lists: &[&str]) -> Self {
        Self::from_text(lists.join("\n"))
    }

    fn from_text(text: String) -> Self {
        // A `$removeparam` rule decides nothing about whether a resource loads: it rewrites
        // an address, which [`crate::link`] does from the same list text. Left in, it would
        // count as a network rule the backstop lacks and show FR-34 a gap that is not one.
        let text = if text.contains("removeparam=") {
            text.lines()
                .filter(|r| !r.contains("$removeparam=") && !r.contains(",removeparam="))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            text
        };
        let total_network_rules = network_rules(text.lines());

        // Both layers from **one source**: the conversion and the authority read the same
        // text rather than one being derived from the other. The conversion goes first, so
        // what it parses is gone before either engine is built.
        let (compiled, compiled_count, converted) = compile(&text);

        // The conversion reports every rule it used, cosmetic ones included, so only the
        // network rules among them are set against the network rules of the source.
        let converted_network_rules = network_rules(converted.iter().map(String::as_str));

        let mut authority_set = FilterSet::new(false);
        authority_set.add_filter_list(text, ParseOptions::default());

        // The backstop knows only what survived conversion. A rule the authority enforces
        // and this one has never heard of is exactly the disagreement worth surfacing. It
        // only ever answers a network request, so it keeps only network rules.
        let mut backstop_set = FilterSet::new(false);
        backstop_set.add_filter_list(
            converted.join("\n"),
            ParseOptions {
                rule_types: RuleTypes::NetworkOnly,
                ..ParseOptions::default()
            },
        );

        Self {
            engine: Engine::new_with_filter_set(authority_set),
            backstop: Engine::new_with_filter_set(backstop_set),
            compiled,
            compiled_count,
            unconverted: total_network_rules.saturating_sub(converted_network_rules),
        }
    }

    /// Consult both layers.
    ///
    /// `source_domain` is the **synthetic** origin — an email has no document origin, so
    /// every rule that distinguishes first- from third-party depends on D-11 having
    /// supplied one.
    #[must_use]
    pub fn decide(&self, url: &str, source_domain: &str, request_type: &str) -> Decision {
        // The synthetic origin is supplied as the source URL: the engine's third-party
        // determination keys on it, and this is where D-11's whole point lands.
        let source_url = format!("https://{source_domain}/");
        // `GET` because the broker only ever issues one. There is no other method — NFR-21
        // permits no unrequested egress at all, and the only requests that exist are fetches
        // a user explicitly allowed.
        let Ok(request) = Request::new(url, &source_url, request_type, "GET") else {
            // An address the engine cannot even parse is not one to guess about.
            return Decision::Agreed(Verdict::Block);
        };

        let authority = verdict_of(&self.engine, &request);
        let backstop = verdict_of(&self.backstop, &request);

        if authority == backstop {
            Decision::Agreed(authority)
        } else {
            Decision::Disagreed {
                authority,
                backstop,
            }
        }
    }

    /// The rules installed with the body view's configuration, as the content-rule JSON the
    /// web engine compiles: one array, in the order the engine applies them.
    #[must_use]
    pub fn compiled_rules(&self) -> &str {
        &self.compiled
    }

    /// How many rules [`compiled_rules`](Self::compiled_rules) holds.
    ///
    /// Worth watching against the web engine's own cap on one rule list, which the three
    /// standard lists approach.
    #[must_use]
    pub const fn compiled_rule_count(&self) -> usize {
        self.compiled_count
    }

    /// How many network rules had no content-blocking equivalent.
    ///
    /// The size of the gap between the two layers, shown by FR-34 rather than hidden: a
    /// backstop that silently covers less than the authority is one nobody can reason about.
    #[must_use]
    pub const fn unconverted_rules(&self) -> usize {
        self.unconverted
    }
}

/// How many lines of a list the conversion parses at a time.
///
/// The parsed content rules are the largest thing construction touches, several times what is
/// kept, so holding a slice of them rather than all of them is what bounds the transient peak.
const CONVERSION_BATCH_LINES: usize = 16 * 1024;

/// Convert a list into the web engine's content-rule JSON, with how many rules it holds and
/// the original text of every rule the conversion used.
///
/// **In batches**, each serialized and dropped before the next is parsed. A rule's conversion
/// does not depend on any other rule but for two things, and both are kept: every
/// *ignore previous rules* entry follows every entry it may cancel, across the whole list and
/// not only its batch; and the exception for first-party documents is last, once. A
/// `$badfilter` rule, which disables another wherever it is, converts the list in one batch.
///
/// A batch whose conversion or serialization fails yields no rules and no used rules, so the
/// backstop never knows a rule the compiled artefact does not hold.
fn compile(text: &str) -> (String, usize, Vec<String>) {
    let lines: Vec<&str> = text.lines().collect();
    let batch = if text.contains("badfilter") {
        lines.len().max(1)
    } else {
        CONVERSION_BATCH_LINES
    };
    compile_in_batches(&lines, batch)
}

fn compile_in_batches(lines: &[&str], batch: usize) -> (String, usize, Vec<String>) {
    let documents = ignore_previous_fp_documents();
    let (mut acting, mut ignoring) = (Vec::new(), Vec::new());
    let (mut count, mut converted) = (0, Vec::new());
    let mut excepts_documents = false;
    for lines in lines.chunks(batch) {
        // Only the conversion needs the engine's debug mode, which keeps each rule's original
        // text: that text is how it reports which rules it used.
        let mut set = FilterSet::new(true);
        set.add_filter_list(lines.join("\n"), ParseOptions::default());
        let Ok((mut rules, used)) = set.into_content_blocking() else {
            continue;
        };
        let excepts = rules.last() == Some(&documents);
        if excepts {
            rules.pop();
        }
        // The conversion already puts a batch's ignoring rules after its acting ones.
        let split = rules
            .iter()
            .position(|r| r.action.typ == CbType::IgnorePreviousRules)
            .unwrap_or(rules.len());
        let (Ok(acts), Ok(ignores)) = (elements(&rules[..split]), elements(&rules[split..])) else {
            continue;
        };
        push_elements(&mut acting, &acts);
        push_elements(&mut ignoring, &ignores);
        excepts_documents |= excepts;
        count += rules.len();
        converted.extend(used);
    }
    if excepts_documents && let Ok(last) = elements(core::slice::from_ref(&documents)) {
        push_elements(&mut ignoring, &last);
        count += 1;
    }
    push_elements(&mut acting, &ignoring);
    drop(ignoring);
    let mut json = String::with_capacity(acting.len() + 2);
    json.push('[');
    json.push_str(&String::from_utf8_lossy(&acting));
    json.push(']');
    (json, count, converted)
}

/// Rules as the elements of a JSON array, without its brackets.
fn elements(rules: &[CbRule]) -> serde_json::Result<Vec<u8>> {
    let mut json = serde_json::to_vec(rules)?;
    json.pop();
    json.remove(0);
    Ok(json)
}

/// Append array elements to others, with the comma between them where both hold any.
fn push_elements(to: &mut Vec<u8>, more: &[u8]) {
    if !to.is_empty() && !more.is_empty() {
        to.push(b',');
    }
    to.extend_from_slice(more);
}

/// How many of these lines the engine parses as network rules.
///
/// Classified by the engine's own parser rather than by a guess at the syntax: the public
/// lists carry cosmetic exceptions, scriptlets and header lines a prefix test miscounts, and
/// the count is the size of the gap FR-34 shows.
fn network_rules<'a>(lines: impl Iterator<Item = &'a str>) -> usize {
    lines
        .filter(|line| {
            matches!(
                parse_filter(line, false, ParseOptions::default()),
                Ok(ParsedLine::Network(_))
            )
        })
        .count()
}

fn verdict_of(engine: &Engine, request: &Request) -> Verdict {
    if engine.check_network_request(request).should_block() {
        Verdict::Block
    } else {
        Verdict::Allow
    }
}

/// The blocking authority, which may be absent.
///
/// Modelled as an explicit state rather than an `Option` at each call site, so that "there
/// is no authority" has one answer everywhere and cannot be quietly handled as "allow" by
/// a caller that forgot.
#[derive(Debug, Default)]
pub enum Authority {
    Loaded(Box<Blocker>),
    /// L1 shed it, or it has not finished parsing. **Denies.**
    #[default]
    Absent,
}

impl Authority {
    /// Decide, or refuse.
    #[must_use]
    pub fn decide(&self, url: &str, source_domain: &str, request_type: &str) -> Decision {
        match self {
            Self::Loaded(b) => b.decide(url, source_domain, request_type),
            Self::Absent => Decision::AbsentAuthority,
        }
    }

    /// Whether the engine is loaded and the first body may therefore render with remote
    /// content decided rather than refused.
    ///
    /// Content blocking requires "the engine MUST be loaded before the first body renders",
    /// and D-69 moves the *list parse* off the cold-start critical path — so the two
    /// together mean a body view opened before the parse finishes renders with everything
    /// refused, and says so, rather than waiting.
    #[must_use]
    pub const fn is_loaded(&self) -> bool {
        matches!(self, Self::Loaded(_))
    }
}

#[cfg(test)]
mod tests;
