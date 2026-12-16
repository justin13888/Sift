//! FR-19, FR-20 and FR-21: search, and relevance judgements.

use super::*;

// ---------------------------------------------------------------------------------------
// FR-19, FR-20, FR-21 — search, and the two things shown beside the results.
// ---------------------------------------------------------------------------------------

/// The operators, executed. Conjunctive, because that is what a person means by typing two.
#[test]
fn the_operators_narrow_rather_than_widen() {
    let mut cmds = hostile();
    cmds.extend(["search receipt", "search from:someone is:unread"]);
    let out = session(&cmds);
    let counts: Vec<usize> = out
        .lines()
        .filter_map(|l| l.split_once(" result(s)"))
        .filter_map(|(n, _)| n.trim().parse().ok())
        .collect();
    assert_eq!(counts.len(), 2, "{out}");
    assert!(
        counts[0] >= counts[1],
        "adding a term widened the results: {counts:?}"
    );
}

/// The failure this is written against: `form:alice` is a plausible typo for `from:alice`, and
/// a search that silently read it as free text returns nothing with no way to tell why.
#[test]
fn a_typo_that_looks_like_an_operator_says_it_was_read_as_text() {
    let mut cmds = hostile();
    cmds.push("search form:alice");
    let out = session(&cmds);
    assert!(out.contains("read as text, not as an operator"), "{out}");
}

/// Empty results and unevaluated filters look identical. A person who searches
/// `has:attachment`, gets nothing, and concludes they have no attachments has been misled.
#[test]
fn a_filter_that_was_never_evaluated_says_so_rather_than_returning_nothing_quietly() {
    let mut cmds = hostile();
    cmds.push("search has:attachment");
    let out = session(&cmds);
    assert!(out.contains("0 result(s)"), "{out}");
    assert!(
        out.contains("`has:attachment` was judged only for messages you have opened"),
        "an unevaluated filter returned nothing without saying so: {out}"
    );
}

/// The caveat is keyed on the query rather than printed under every search: one printed
/// unconditionally is one nobody reads.
#[test]
fn a_caveat_appears_only_for_the_query_it_is_about() {
    let mut cmds = hostile();
    cmds.push("search is:unread");
    let out = session(&cmds);
    assert!(!out.contains("has:attachment"), "{out}");
    assert!(!out.contains("Message bodies are searched only"), "{out}");
}

/// D-81's consequence is stated under a query that searches text: bodies enter the index when
/// a message is first opened, so the bodies of unopened mail were not searched.
#[test]
fn a_text_search_says_which_bodies_it_covered() {
    let mut cmds = hostile();
    cmds.push("search receipt");
    let out = session(&cmds);
    assert!(
        out.contains("Message bodies are searched only for messages you have opened"),
        "{out}"
    );
}

/// FR-5: a folder matches on its semantic use, which means the same thing in every locale,
/// as well as on its display name.
#[test]
fn a_folder_is_matched_semantically_rather_than_by_a_localised_name() {
    let mut cmds = hostile();
    cmds.push("search in:inbox");
    let out = session(&cmds);
    assert!(out.contains("A receipt"), "{out}");
}

/// #24: a relevance judgement names the hit by the number `search` printed, and is written
/// keyed on the provider's identifier — never on the local identity a resync would replace.
#[test]
fn a_relevance_judgement_is_recorded_against_the_hit_the_search_numbered() {
    let dir = scratch("sift-harness-relevance");
    let file = dir.join("corpus.tsv");
    let record = format!("relevance record {} #1 receipt", file.display());

    let mut cmds = hostile();
    cmds.extend(["search receipt", record.as_str()]);
    let out = session(&cmds);
    assert!(out.contains("  #1 [local]"), "{out}");
    assert!(out.contains("recorded: `receipt` sought"), "{out}");

    let written = std::fs::read_to_string(&file).expect("the corpus was written");
    let mut lines = written.lines();
    assert_eq!(lines.next(), Some("# sift relevance corpus v1"));
    let fields: Vec<&str> = lines.next().expect("one judgement").split('\t').collect();
    assert_eq!(fields.len(), 4, "{written}");
    assert_eq!(fields[0], "mail");
    assert_ne!(
        fields[1], "-",
        "no provider identifier was recorded: {written}"
    );
    assert_eq!(fields[3], "receipt");
}

/// #24: the recording recipe quotes each command whole, so no shell expands its `~`; the
/// harness reads it as the home directory itself.
#[test]
fn a_relevance_corpus_under_tilde_is_written_to_the_home_directory() {
    let home = scratch("sift-harness-home");
    let mut cmds = hostile();
    cmds.push("relevance record ~/corpus.tsv #1 receipt");
    let out = Command::new(env!("CARGO_BIN_EXE_sift-harness"))
        .args(&cmds)
        .env("HOME", &*home)
        .output()
        .expect("harness runs");
    let transcript = String::from_utf8_lossy(&out.stdout);
    assert!(
        transcript.contains("recorded: `receipt` sought"),
        "{transcript}"
    );
    let written = std::fs::read_to_string(home.join("corpus.tsv")).expect("written under HOME");
    assert!(
        written.starts_with("# sift relevance corpus v1\n"),
        "{written}"
    );
}

/// FR-21's label. `search` is the local half, and the transcript says so — and how many
/// providers the server half would ask — rather than leaving the absence of server results to
/// imply that none could.
#[test]
fn a_search_says_that_nothing_was_asked_of_a_provider() {
    let mut cmds = hostile();
    cmds.push("search receipt");
    let out = session(&cmds);
    assert!(out.contains("nothing was asked of a provider"), "{out}");
    assert!(out.contains("though 1 could search its server"), "{out}");
}

/// FR-21's second half, from a transcript: the corpus holds a word only in the body of an
/// archived message nobody opened, so the local half finds nothing and the provider finds it,
/// labelled as the provider's.
#[test]
fn the_server_half_finds_what_only_an_unopened_body_holds() {
    let mut cmds = hostile();
    cmds.extend(["search quokka", "search --server quokka"]);
    let out = session(&cmds);
    let (local, server) = out
        .split_once("found only by a provider's own search")
        .expect("the server half ran");
    assert!(local.contains("0 result(s)"), "{out}");
    assert!(!local.contains("[server]"), "{out}");
    assert!(server.contains("[server]"), "{out}");
    // Every provider searched the text, so the unopened-bodies caveat no longer applies.
    assert!(
        !local
            .rsplit_once("read as:")
            .is_some_and(|(_, last)| last.contains("Message bodies are searched only")),
        "{out}"
    );
}
