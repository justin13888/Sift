//! Accounts: adding one, ingesting a fixture, and the OAuth client a refresh uses.

use super::*;

pub(super) fn account(app: &mut App, args: &[&str]) -> Output {
    match args {
        ["add", name, shape] => {
            app.add_account(name, shape)?;
            Ok(vec![format!("added `{name}` ({shape})")])
        }
        ["add-replayed", name] | ["add-replayed", name, _] => {
            // D-65. Not a convenience: a cursor outside the retained window, a throttle and
            // a batch answered out of order cannot be arranged against a real account on
            // demand, and a shell drivable only against one would leave every one of them
            // untested end to end.
            // Recorded as replayed rather than as a provider, because that is what a later
            // run reconnects it by. Adding it through `add_provider_account` put it in the
            // container under the kind that means "reach this over the network with a
            // credential", and a restored corpus account has neither and needs neither.
            // The corpus is a kind the register names, or one of its variants; with none, the
            // first kind registered, which is what this command did before it took one. The
            // corpus is not recorded with the account: a relaunch reconnects every replayed
            // account to the first kind's, and this process never relaunches.
            let corpus = match args {
                [_, _, corpus] => Some(*corpus),
                _ => None,
            };
            let adapter = match corpus {
                Some(corpus) => sift_app::authorize::replayed_from(corpus)?,
                None => sift_app::authorize::replayed(),
            };
            let id = app.add_account_of_kind(name, adapter, sift_app::REPLAYED_KIND)?;
            Ok(vec![match corpus {
                Some(corpus) => format!("added `{name}` (replayed {corpus})  id={id}"),
                None => format!("added `{name}` (replayed)  id={id}"),
            }])
        }
        ["authorize", name, client_id] | ["authorize", name, client_id, _] => {
            // The kind is the register's opaque string; with none given, the first one
            // registered, which is what this command did before there were two.
            let kind = requested_kind(match args {
                [_, _, _, kind] => Some(kind),
                _ => None,
            })?;
            // D-36's registration is checked *before* the flow starts. This shell has not
            // registered the scheme with the system — a bundle does that, and a bundle is
            // what this binary is not — so it says so rather than opening a browser the user
            // would return from to nothing.
            // D-71's fact, which the shell owns. This binary is not a bundle, so it claims no
            // scheme unless a test forces it to exercise the URL's shape.
            app.registered_schemes = if std::env::var("SIFT_CALLBACK_SCHEME_REGISTERED").is_ok() {
                vec![sift_foundation::identifiers::callback_scheme_for(client_id)]
            } else {
                Vec::new()
            };
            let registered = app.scheme_is_registered(client_id);
            let url = sift_app::authorize::begin(
                &mut app.broker,
                kind,
                client_id,
                registered,
                now_millis(),
            )
            .map_err(|e| e.to_string())?;
            app.pending_authorization
                .insert((*name).to_owned(), (kind, (*client_id).to_owned()));
            Ok(vec![
                format!(
                    "the callback returns through the registered scheme{}",
                    if sift_app::authorize::callback_arrives_on_a_socket() {
                        " and a socket"
                    } else {
                        ", never a socket — NFR-24 admits none for any purpose"
                    }
                ),
                format!(
                    "open this, then paste what comes back to `account callback {name} <url>`:"
                ),
                url,
            ])
        }
        ["callback", name, callback] => {
            let (kind, client_id) = app
                .pending_authorization
                .get(*name)
                .cloned()
                .ok_or_else(|| format!("no authorization is in progress for `{name}`"))?;
            let id = app.complete_authorization(name, kind, &client_id, callback, now_millis())?;
            app.pending_authorization.remove(*name);
            Ok(vec![format!("added `{name}`  id={id}")])
        }
        ["writes", name, state] => {
            let enabled = match *state {
                "on" => true,
                "off" => false,
                _ => return Err("account writes <name> <on|off>".to_owned()),
            };
            app.set_writes_enabled(name, enabled)?;
            Ok(vec![if enabled {
                format!(
                    "`{name}` may now be changed: archive, move, flag, label, mark read, \
                     report junk, and move to the provider's own Trash."
                )
            } else {
                format!("`{name}` is watched only. Triage is recorded here and held.")
            }])
        }
        ["forget", name] => {
            let id = app.account(name)?.id;
            // FR-4's erasure is local and provable, and it does **not** block on revoking
            // the grant at the provider: that would mean an account the user asked to remove
            // staying until a server answered.
            app.broker.erase(id).map_err(|e| e.to_string())?;
            credentials_left(name, app.broker.store(), id)
        }
        ["condition", name] => {
            let mut out = vec![format!(
                "`{name}` condition: {}",
                app.condition_of(name)?.name()
            )];
            // What the one condition can hide, so it is said beside it rather than in it.
            if let Some(why) = app.attention_of(name)? {
                out.push(format!("`{name}` attention: {}", why.name()));
            }
            if app.is_paused(name) {
                out.push(format!("`{name}` is paused"));
            }
            Ok(out)
        }
        ["list"] => {
            let mut out = Vec::new();
            for (name, a) in app.accounts() {
                out.push(format!(
                    "{name}  id={}  tags={}  junk-report={}  fetch-batch={}  mutation-batch={}  \
                     connections/3-folders={}",
                    a.id,
                    a.capabilities.offers_tags(),
                    a.capabilities.offers_junk_report(),
                    a.capabilities.fetch_batch_size(),
                    a.capabilities.mutation_batch_size(),
                    a.capabilities.connections_for(3),
                ));
            }
            if out.is_empty() {
                out.push("no accounts".to_owned());
            }
            Ok(out)
        }
        _ => Err("account add <name> <shape> | account list".to_owned()),
    }
}

/// What `account forget` says once the erasure has run: how many credential items are left, or
/// that the store would not say — never a count it did not establish (FR-4).
pub(super) fn credentials_left(
    name: &str,
    store: &impl sift_credentials::store::CredentialStore,
    account: sift_foundation::identity::AccountId,
) -> Output {
    let remaining = store
        .remaining(account)
        .map_err(|e| format!("{name}: the erasure is not confirmed: {e}"))?;
    Ok(vec![format!(
        "{name}: {} credential item(s) remain",
        remaining.len()
    )])
}

pub(super) fn ingest(app: &mut App, args: &[&str]) -> Output {
    let [name, subject @ ..] = args else {
        return Err("ingest <account> <subject>...".to_owned());
    };
    if subject.is_empty() {
        return Err("a message needs a subject".to_owned());
    }
    let subject = subject.join(" ");
    let a = app.account(name)?;
    let id = a.ids.next();
    // Normalized once, here, before anything renders or indexes it — NFR-54.
    let display = sift_foundation::normalize::for_display(&subject);
    let stored = display.as_str().to_owned();
    sift_app::insert_message(a, id, &stored, id.millis())?;
    a.subjects.insert(id, stored);
    Ok(vec![format!("{id}  delivered")])
}
/// Ask the broker for a fresh access token.
///
/// Every rule about how that happens is the broker's — this only says which registration to
/// refresh against, which is the shell's because the client identifier is.
pub(super) fn refresh_credential(
    app: &mut App,
    name: &str,
    account: sift_foundation::identity::AccountId,
) -> Result<String, String> {
    // The account's own kind, as the container recorded it — never the first one registered,
    // which would present one provider's refresh token to another's token endpoint.
    let recorded = app.account(name)?.kind.clone();
    let kind = sift_registry::by_persisted(&recorded)
        .ok_or_else(|| format!("`{name}` is of a kind this build does not have: {recorded}"))?
        .kind;
    let client_id = refresh_client(app.pending_authorization.get(name), kind, |var| {
        std::env::var(var).ok()
    })
    .ok_or_else(|| {
        format!(
            "no client identifier is known for this account, so it cannot be refreshed — set {}",
            client_variable(kind)
        )
    })?;
    let registration = sift_app::authorize::registration(kind, &client_id)?;
    let mut transport = sift_http::Https::to(&registration.profile.token.host)
        .map_err(|why| format!("the trust store could not be consulted: {why}"))?;
    app.broker
        .refresh(&mut transport, &registration, account)
        .map(|pair| pair.access)
        .map_err(|e| e.to_string())
}

/// The kind `account authorize` begins with: the one named, or — with none named — the first
/// one registered, which is what the command did before there were two.
pub(super) fn requested_kind(named: Option<&str>) -> Result<sift_registry::ProviderKind, String> {
    match named {
        Some(kind) => sift_app::authorize::kind(kind).ok_or_else(|| {
            let known: Vec<&str> = sift_registry::KINDS
                .iter()
                .map(|d| d.kind.as_str())
                .collect();
            format!("no such provider kind `{kind}` — try {}", known.join(", "))
        }),
        None => Ok(sift_registry::KINDS
            .first()
            .ok_or("this build has no provider adapters")?
            .kind),
    }
}

/// The environment variable that configures a kind's client: `SIFT_OAUTH_CLIENT_ID_<KIND>`,
/// the same name `mise run macos` reads, spelled from the register's opaque kind string.
pub(super) fn client_variable(kind: sift_registry::ProviderKind) -> String {
    format!(
        "SIFT_OAUTH_CLIENT_ID_{}",
        kind.as_str().to_ascii_uppercase()
    )
}

/// Which client refreshes an account of `kind`.
///
/// The flow this session began for the account, if it began one for **this** kind; otherwise
/// the kind's own variable. A client is issued by one provider and is meaningless at another's
/// token endpoint, so one variable for every kind would refresh a second kind's account with
/// the first kind's client. The unsuffixed `SIFT_OAUTH_CLIENT_ID` predates the second kind and
/// still configures the first one, exactly as the macOS build reads it — and no other.
pub(super) fn refresh_client(
    pending: Option<&(sift_registry::ProviderKind, String)>,
    kind: sift_registry::ProviderKind,
    env: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let usable = |client: String| (!client.trim().is_empty()).then(|| client.trim().to_owned());
    pending
        .filter(|(pending, _)| *pending == kind)
        .map(|(_, client)| client.clone())
        .or_else(|| env(&client_variable(kind)).and_then(usable))
        .or_else(|| {
            let first = sift_registry::KINDS.first().map(|d| d.kind);
            (first == Some(kind))
                .then(|| env("SIFT_OAUTH_CLIENT_ID"))
                .flatten()
                .and_then(usable)
        })
}
