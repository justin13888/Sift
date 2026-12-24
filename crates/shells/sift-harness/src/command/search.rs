//! Search, and the relevance judgements recorded through it.

use super::*;

/// FR-19, FR-20 and FR-21 — search, and what the query was understood to mean.
///
/// The interpretation is printed **before** the results, because that is the order in which it
/// is useful: a query that found nothing and one that was misread look identical from the
/// results alone, and `form:alice` is a plausible typo for `from:alice`.
///
/// `--server` runs FR-21's second half as well, as a shell does once the local half is on
/// screen: each provider whose declared capability covers the query is asked, what it found
/// that the store did not hold is ingested as envelopes, and each result is labelled by where
/// it came from. Without it nothing leaves the process.
pub(super) fn search(app: &mut App, args: &[&str]) -> Output {
    const USAGE: &str = "search [--server] [--in <account> [--folder <id>]] <query>";
    let (server, args) = match args {
        ["--server", rest @ ..] => (true, rest),
        rest => (false, rest),
    };
    let (account, terms) = match args {
        ["--in", account, rest @ ..] => (Some(*account), rest),
        rest => (None, rest),
    };
    // FR-20's folder scope (#196), by the identity `folder-list` prints.
    let (folder, terms) = match terms {
        ["--folder", folder, rest @ ..] => (
            Some(
                folder
                    .parse::<i64>()
                    .map_err(|_| format!("`{folder}` is not a folder identity"))?,
            ),
            rest,
        ),
        rest => (None, rest),
    };
    if terms.is_empty() {
        return Err(USAGE.to_owned());
    }
    let query = terms.join(" ");
    let report = if server {
        // The same whole-mailbox reach as the local half below, so the two transcripts of one
        // query differ only by what the providers added.
        app.search_with_server_in(&query, account, folder, u32::MAX)?
    } else {
        app.search_in(&query, account, folder, u32::MAX)?
    };

    let mut out = vec![format!("read as: {}", report.interpretation.join("; "))];
    out.extend(report.caveats.iter().map(|c| format!("-- {c}")));
    out.push(format!(
        "{} result(s){}{}",
        report.hits.len(),
        if server {
            let from_server = report
                .hits
                .iter()
                .filter(|h| h.source == sift_app::search::Source::Server)
                .count();
            format!(", {from_server} found only by a provider's own search")
        } else if report.delegable_accounts == 0 {
            ", all from this machine — nothing was asked of a provider".to_owned()
        } else {
            // FR-21: this command is the local half. Saying how many providers the server half
            // would ask keeps the absence of server results from implying none could.
            format!(
                ", all from this machine — nothing was asked of a provider, though {} could \
                 search its server (`search --server` asks)",
                report.delegable_accounts
            )
        },
        if report.hits.len() > SEARCH_SHOWN {
            format!(", the newest {SEARCH_SHOWN} shown")
        } else {
            String::new()
        }
    ));
    // Numbered, so that `relevance record` can name the hit the person was looking for by the
    // position they saw it at.
    out.extend(
        report
            .hits
            .iter()
            .take(SEARCH_SHOWN)
            .enumerate()
            .map(|(n, h)| {
                format!(
                    "  #{} [{}] {}  {}  {}",
                    n + 1,
                    match h.source {
                        sift_app::search::Source::Local => "local",
                        sift_app::search::Source::Server => "server",
                    },
                    h.row.id,
                    h.row.sender,
                    h.row.subject
                )
            }),
    );
    Ok(out)
}

/// How many results `search` prints, and so how far `relevance record`'s `#n` can reach.
///
/// A display cap only. `App::search`'s limit also bounds how many of each account's newest
/// messages it reads before filtering, so passing this number to it would make everything older
/// than an account's newest 50 unfindable here — and a relevance corpus recorded through that
/// window could only ever name recent mail.
pub(super) const SEARCH_SHOWN: usize = 50;

/// `search`, reading every message of every account searched rather than a recent window, so
/// the harness can find — and `relevance record` can name — a message of any age. The ranking
/// report reads the same whole set, so what is recorded and what is scored agree.
fn whole_mailbox_search(
    app: &mut App,
    query: &str,
    account: Option<&str>,
) -> Result<sift_app::search::Report, String> {
    app.search(query, account, u32::MAX)
}

/// #24 — record one relevance judgement: this query was issued, and this was the message sought.
///
/// `#n` is position n of `search <query>`'s results — the same query over the same whole
/// mailbox, in the same order, so the number a person read off the transcript names the
/// message they meant. A message past the shown results is named by the identity `search`
/// prints for it under a narrower query, with the original query recorded. The judgement is keyed
/// on the provider's identifiers rather than the local identity, so it survives a resync; see
/// `sift_app::relevance`. Nothing is ranked here: `mise run relevance-eval` does that.
pub(super) fn relevance(app: &mut App, args: &[&str]) -> Output {
    let ["record", file, target, query @ ..] = args else {
        return Err("relevance record <file> <#n|id> <query>".to_owned());
    };
    if query.is_empty() {
        return Err("relevance record <file> <#n|id> <query>".to_owned());
    }
    let query = query.join(" ");
    let id = match target.strip_prefix('#') {
        Some(n) => {
            let n: usize = n
                .parse()
                .map_err(|_| format!("`{target}` is not a result number"))?;
            let report = whole_mailbox_search(app, &query, None)?;
            report
                .hits
                .get(n.checked_sub(1).ok_or("results are numbered from 1")?)
                .filter(|_| n <= SEARCH_SHOWN)
                .map(|h| h.row.id)
                .ok_or_else(|| {
                    format!(
                        "`{query}` has no result {n}; it returned {}, and `search` numbers \
                         at most {SEARCH_SHOWN} — name a message past them by its identity",
                        report.hits.len()
                    )
                })?
        }
        None => parse_id(target)?,
    };
    let judgement = app.relevance_judgement(&query, id)?;
    judgement.append_to(&home_relative(file)?)?;
    Ok(vec![format!(
        "recorded: `{}` sought {id} in {}",
        judgement.query, judgement.account
    )])
}

/// A leading `~` or `~/` read as the home directory. A whole session is one quoted argument per
/// command, so the shell that launched the harness never saw the path and expanded nothing.
fn home_relative(path: &str) -> Result<std::path::PathBuf, String> {
    let rest = match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => rest.trim_start_matches('/'),
        _ => return Ok(std::path::PathBuf::from(path)),
    };
    let home = std::env::var_os("HOME").ok_or_else(|| format!("`{path}`: HOME is not set"))?;
    Ok(std::path::Path::new(&home).join(rest))
}
