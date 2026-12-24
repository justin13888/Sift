//! The commands. Each maps onto something a shell does, and the mutating ones go through
//! the action register by identifier — which is what makes this a shell rather than a
//! script that happens to call the same crates.

use sift_app::App;
use sift_credentials::store::CredentialStore as _;
use sift_foundation::identity::LocalId;
use sift_mutations::intent::{Intent, State};
use sift_presentation::action;
use sift_session::{Session, Watching};
use sift_subsystem::Subsystem;

mod account;
mod list;
mod read;
mod search;
mod sync;
mod triage;

use account::{account, ingest, refresh_credential};
use list::{list, observe, open, parse_id, poll, resolve, row, select, thread, window};
use read::{attachments, blocked, body, close, links, resource, save};
use search::{relevance, search};
use sync::{folder_list, folders, memory, now_millis, sync, watch};
use triage::{actions, flush, invoke, queue, restart, tags, undo, wheel};

type Output = Result<Vec<String>, String>;

pub fn run(session: &mut Session, line: &str) -> Output {
    let mut parts = line.split_whitespace();
    let Some(verb) = parts.next() else {
        return Ok(vec![]);
    };
    let rest: Vec<&str> = parts.collect();

    // D-24: the tag is task-scoped and re-established at each boundary, not set once. A
    // command is this shell's equivalent of a stage boundary.
    let subsystem = match verb {
        "ingest" | "list" | "row" | "thread" | "folders" | "folder-list" | "watch" => {
            Subsystem::Store
        }
        "observe" | "poll" => Subsystem::Presentation,
        "do" | "queue" | "flush" | "wheel" | "restart" => Subsystem::Mutations,
        "actions" | "select" | "open" | "tags" => Subsystem::Presentation,
        "sync" => Subsystem::Sync,
        "body" | "resource" | "close" | "blocked" | "links" => Subsystem::Sanitize,
        "net" => Subsystem::Network,
        _ => Subsystem::Shell,
    };
    sift_alloc::tagged(subsystem, || dispatch(session, verb, &rest))
}

fn dispatch(session: &mut Session, verb: &str, rest: &[&str]) -> Output {
    let rest = rest.to_vec();
    // The two verbs that are the session's rather than the application's: D-18's registry
    // sits above the application and is what a shell actually binds to.
    match verb {
        "observe" => return observe(session, &rest),
        "poll" => return poll(session),
        // D-98's register is presentation-layer, so invoking one is the session's rather than
        // the application's — and a shell binds to the session anyway.
        "do" => return invoke(session, &rest),
        "undo" => return undo(session),
        "actions" => return actions(session),
        "tags" => return tags(session, &rest),
        _ => {}
    }
    let app = session.app_mut();
    match verb {
        "help" => Ok(help()),
        "account" => account(app, &rest),
        "ingest" => ingest(app, &rest),
        "list" => list(app, &rest),
        "row" => row(app, &rest),
        "thread" => thread(app, &rest),
        "select" => select(app, &rest),
        "open" => open(app, &rest),
        "window" => window(app, &rest),
        "queue" => queue(app, &rest),
        "flush" => flush(app, &rest),
        "wheel" => wheel(app, &rest),
        "restart" => restart(app, &rest),
        "memory" => memory(app),
        "folders" => folders(app, &rest),
        "folder-list" => folder_list(app, &rest),
        "watch" => watch(app, &rest),
        "sync" => sync(app, &rest),
        "body" => body(app, &rest),
        "blocked" => blocked(app, &rest),
        "links" => links(app, &rest),
        "attachments" => attachments(app, &rest),
        "search" => search(app, &rest),
        "relevance" => relevance(app, &rest),
        "save" => save(app, &rest),
        "resource" => resource(app, &rest),
        "close" => close(app, &rest),
        "net" => net(app, &rest),
        other => Err(format!("unknown command `{other}` — try `help`")),
    }
}

fn help() -> Vec<String> {
    [
        "account add <name> <rich|minimal|unstable-ids>   add an account of a capability shape",
        "account add-replayed <name> [corpus]             an account backed by D-65's fixture corpus:",
        "                                                 a kind (default the first), or a variant",
        "account writes <name> <on|off>                   authorize writes to a mailbox, or withdraw it",
        "account authorize <name> <client-id> [kind]      begin a real authorization; prints the address",
        "account callback <name> <url>                    finish one, from what the scheme handed back",
        "account forget <name>                            FR-4: erase every credential, by enumeration",
        "account list                                     accounts and what they declare",
        "account condition <name>                         D-49's one condition for the account",
        "folders <account>                                what the provider enumerates (D-83)",
        "folder-list <account>                            what a shell lists: id, role, name (#196)",
        "watch <account> <remote-id> <on|off>             FR-43's watched set",
        "sync <account> [max-pages]                       cursor, delta, envelopes, one transaction",
        "body <id|#n>                                     fetch and render through the seven stages",
        "blocked <id|#n>                                  FR-29: what was withheld, and the rule",
        "links <id|#n>                                    FR-30/FR-42: where each link really goes",
        "attachments <id|#n>                              FR-10: what is carried, fetching none of it",
        "search [--server] [--in <account> [--folder <id>]] <query>",
        "                                                 FR-20: operators, and how they were read;",
        "                                                 --server also asks each provider (FR-21)",
        "relevance record <file> <#n|id> <query>          #24: <query> sought its hit n (unscoped) or <id>",
        "save <id|#n> <part> <dir> [write]                NFR-53: the final path, shown before the write",
        "resource <url|#n>                                answer one load, as the scheme handler does",
        "close <token|#>                                  revoke a document — D-90's navigation",
        "net [account]                                    bytes on the wire (FR-36)",
        "ingest <account> <subject>...                    ingest a message (delivered)",
        "list [account [--folder <id>]]                   the message list, read THROUGH the overlay",
        "observe <account|*> [limit]                      register a D-18 observation; prints its handle",
        "poll                                             deliver what changed since the last poll",
        "row <account>                                    FR-6's fields, as a shell receives them",
        "thread <id|#n>                                   D-54: the message's thread, oldest first",
        "select <id>...                                   set the selection (D-99, keyed on identity)",
        "select --hits <query>                            select every hit `search` shows (FR-17)",
        "select --every-hit <query>                       Select All: every hit, past any page (#294)",
        "open <id|#n>                                     open a message in the reader",
        "window <open|close>                              a window exists, or does not",
        "actions                                          the palette: a filtered view of the register",
        "undo                                             FR-15: reverse the last gesture, by compensation",
        "tags [account]                                   FR-37: the selection's tags, or an account's",
        "do <action-id> [arg]                             invoke an action by identifier (D-98)",
        "queue [account]                                  the durable queue, by state",
        "flush <account> [--leave-in-flight]              issue one batch; optionally stop there",
        "wheel <account>                                  the wheel's flush: what a fire sends, and D-38's notices",
        "restart <account>                                what a crash leaves: Issued -> Reconciling",
        "memory                                           per-subsystem attribution (D-24), and the caches",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// FR-36 counts bytes on the wire.
fn net(app: &mut App, args: &[&str]) -> Output {
    let names: Vec<String> = match args {
        [] => app.account_names().into_iter().map(str::to_owned).collect(),
        [name] => vec![(*name).to_owned()],
        _ => return Err("net [account]".to_owned()),
    };
    let mut out = Vec::new();
    for name in names {
        let account = app.account(&name)?;
        let Some(adapter) = account.adapter.as_ref() else {
            continue;
        };
        let (sent, received) = adapter.wire_bytes();
        out.push(format!("{name}  sent {sent}  received {received}"));
    }
    if out.is_empty() {
        out.push("no account has a provider behind it".to_owned());
    }
    out.push(
        "   (bytes on the interface, so the handshake, the framing and the headers are in \
         there — a count above the encryption would understate a metered link)"
            .to_owned(),
    );
    Ok(out)
}

#[cfg(test)]
mod tests;
