use super::*;

/// #233, D-122 — while a job has an account's adapter out, no call the shell makes on its
/// loop waits for it.
///
/// #258, #262 — a body, a source, an attachment list and a save asked for meanwhile are
/// **queued behind the job rather than refused**: each request returns at once, nothing
/// borrows the account out from under the job, and the job answers all four between two of
/// its steps through the adapter it already has, while it still has it. The panel's flush
/// returns at once too; on the worker it finds the account lent and is answered busy rather
/// than queued behind the job's conversation, and once the adapter is back the hop that
/// follows names the account through `account_returned`, once, and asking again succeeds.
#[test]
fn no_call_on_the_shells_loop_waits_for_an_account_that_is_lent() {
    ephemeral();
    let returned: &'static Returned = Box::leak(Box::default());
    let mut app: *mut SiftApp = core::ptr::null_mut();
    let host = SiftHostCallbacks {
        context: core::ptr::from_ref(returned).cast_mut().cast(),
        account_returned: record_returned,
        ..callbacks()
    };
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: run_inline,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(host, init, &raw mut app) },
        SiftStatus::Ok
    );
    let ends = synced_ends(app);
    let message = SiftId::from_u128(ends.newest);
    // The corpus's oldest message is the one whose attachment was recorded.
    let attached = SiftId::from_u128(ends.oldest);
    let directory = scratch();
    let name = "mail";
    let layer = unsafe { layer(app) }.expect("a live layer");
    let identity = {
        let session = layer.session.lock().expect("session");
        let (_, open) = session
            .app()
            .accounts()
            .find(|(n, _)| *n == name)
            .expect("the account");
        open.id
    };
    let account = identity.as_u128();

    // What a job's first held step leaves behind while it talks to the provider — for a
    // sync, its whole turn.
    let adapter = {
        let mut session = layer.session.lock().expect("session");
        let open = session.app_mut().account(name).expect("open");
        open.lent = true;
        open.adapter.take().expect("an adapter")
    };
    // A plan resolved before the job began, so the save below has one to consume.
    let plan = 4_000_000_001_u64;
    let path = directory.join("saved-during-a-sync.pdf");
    layer.plans.lock().expect("plans").insert(
        plan,
        sift_app::attachment::SavePlan {
            message: sift_foundation::identity::LocalId::from_u128(attached.to_u128()),
            part: "2".to_owned(),
            media_type: "application/pdf".to_owned(),
            file_name: "saved-during-a-sync.pdf".to_owned(),
            final_path: path.clone(),
            renamed: false,
            declared_size: 1,
        },
    );

    let handle = app as usize;

    // #258, #262: the four requests return at once and are queued, not refused.
    let heard: &'static Heard = Box::leak(Box::default());
    let tickets = {
        let (asked, asking) = std::sync::mpsc::channel();
        // As an address: an answer holds borrowed strings, so `Heard` is not `Sync`, and it
        // is only touched under its own lock.
        let at = core::ptr::from_ref(heard) as usize;
        std::thread::spawn(move || {
            let app = handle as *mut SiftApp;
            // SAFETY: leaked above, so it outlives the thread.
            let heard: &'static Heard = unsafe { &*(at as *const Heard) };
            let _ = asked.send([
                ask_document(app, message, 0, 0, heard),
                ask_source(app, message, heard),
                ask_attachments(app, message, heard),
                ask_save(app, plan, heard).1,
            ]);
        });
        asking
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("a body request waited for the account that is lent")
    };
    settle(app);
    assert_eq!(
        heard.count(),
        0,
        "a request for a lent account was answered without the job that has it"
    );
    {
        let session = layer.session.lock().expect("session");
        let open = session
            .app()
            .accounts()
            .find(|(n, _)| *n == name)
            .expect("open")
            .1;
        assert!(
            open.lent && open.adapter.is_none(),
            "the job's account was borrowed"
        );
        assert!(session.app().bodies_pending());
    }
    assert!(!path.exists(), "the save wrote before the job reached it");
    // Between two of the job's held steps, the job serves them through its own adapter —
    // on the job's thread, as a job does.
    let (served, adapter) = as_a_job(move || {
        let served = sift_app::App::serve_bodies_held(
            &mut crate::layer::Held::new(layer),
            Some((identity, adapter.as_ref())),
        );
        (served, adapter)
    });
    assert_eq!(served, 4);
    for ticket in tickets {
        assert_eq!(
            heard.take(ticket).expect("answered by the job").status,
            SiftStatus::Ok,
            "ticket {ticket} was not answered"
        );
    }
    assert!(path.exists(), "the save the job served wrote nothing");
    {
        let session = layer.session.lock().expect("session");
        let open = session
            .app()
            .accounts()
            .find(|(n, _)| *n == name)
            .expect("open")
            .1;
        assert!(
            open.lent,
            "serving the queue gave the job's adapter back early"
        );
    }

    // The panel's flush is asked for and returns at once; the worker finds the account
    // lent and answers busy rather than waiting for the job.
    let flushes: &'static Flushes = Box::leak(Box::default());
    let (asked, asking) = std::sync::mpsc::channel();
    let at = core::ptr::from_ref(flushes) as usize;
    std::thread::spawn(move || {
        // SAFETY: leaked above, so it outlives the thread.
        let flushes: &'static Flushes = unsafe { &*(at as *const Flushes) };
        let _ = asked.send(ask_flush(handle as *mut SiftApp, "mail", flushes));
    });
    let ticket = asking
        .recv_timeout(std::time::Duration::from_secs(1))
        .expect("asking for a flush waited for the account that is lent");
    settle(app);
    assert_eq!(
        flushes.take(ticket).expect("the flush was answered").status,
        SiftStatus::Busy,
        "a flush of a lent account was not answered busy"
    );
    assert!(
        returns_promptly(move || {
            let live = unsafe { super::layer(handle as *mut SiftApp) }.expect("a live layer");
            drop(live.session.lock().expect("session"));
        }),
        "a gesture that needs no provider waited behind the adapter that is out"
    );

    // A hop while the job still has the account says nothing.
    deliver(layer);
    assert!(
        returned.lock().expect("returned").is_empty(),
        "the shell was told to ask again while the account was still lent"
    );

    // The job's last held step gives the adapter back, and the hop after it says so, once.
    sift_app::Locked::with(&mut crate::layer::Held::new(layer), |app| {
        let open = app.account(name).expect("open");
        open.adapter = Some(adapter);
        open.lent = false;
    })
    .expect("the session");
    deliver(layer);
    deliver(layer);
    assert_eq!(
        *returned.lock().expect("returned"),
        vec![account],
        "the account that came back was not named exactly once"
    );

    // And asking again is answered.
    let document = open(app, message);
    assert!(!unsafe { document.html.as_str() }.expect("html").is_empty());

    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// A layer that answers on its worker inline, with one synced message whose account is
/// lent — what a job's first held step leaves behind — and the job's adapter, its account
/// and the layer.
fn lent_message() -> (*mut SiftApp, SiftId, sift_app::Live, AccountIdentity) {
    let app = start(run_inline, ignored_root());
    let message = ordinary_message(app);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let mut session = layer.session.lock().expect("session");
    let open = session.app_mut().account("mail").expect("open");
    open.lent = true;
    let adapter = open.adapter.take().expect("an adapter");
    let identity = open.id;
    drop(session);
    (app, message, adapter, identity)
}

type AccountIdentity = sift_foundation::identity::AccountId;

/// #258 — the reader moved on while its body was fetched. The answer to the older request
/// is not handed over: the reader is answered with a failure it discards, the document that
/// was rendered for it is revoked rather than left live with nobody holding its token, and
/// the newer request is answered with its own message.
#[test]
fn an_answer_the_reader_has_moved_on_from_is_dropped_and_its_document_revoked() {
    let (app, message, adapter, identity) = lent_message();
    let layer = unsafe { layer(app) }.expect("a live layer");
    let heard: &'static Heard = Box::leak(Box::default());

    // Asked for, and served by the job holding the account — but not yet handed over: the
    // answer waits in the application for the hop, as it does between the worker and the
    // shell's loop.
    let older = ask_document(app, message, 0, 0, heard);
    let adapter = as_a_job(move || {
        let mut session = layer.session.lock().expect("session");
        assert_eq!(
            sift_app::App::serve_bodies_held(session.app_mut(), Some((identity, adapter.as_ref()))),
            1
        );
        adapter
    });
    {
        let mut session = layer.session.lock().expect("session");
        assert_eq!(session.app().resources.live_documents(), 1);
        // The fetch kept the body; forgotten here so the newer request waits for the job as
        // the older did, rather than being answered from the cache at once.
        session
            .app_mut()
            .account("mail")
            .expect("open")
            .store
            .store
            .execute("DELETE FROM body_cache", [])
            .expect("forgotten");
    }
    assert_eq!(heard.count(), 0);

    // The selection moves: the same reader asks for a body again before the hop runs.
    let newer = ask_document(app, message, 1, 0, heard);
    let stale = heard
        .take(older)
        .expect("the older request is still answered once");
    assert_eq!(stale.status, SiftStatus::Failed);
    assert!(stale.document.is_none(), "a stale document was handed over");
    assert!(
        layer.documents.lock().expect("documents").is_empty(),
        "a stale document was kept for a reader that never saw it"
    );
    {
        let session = layer.session.lock().expect("session");
        assert_eq!(
            session.app().resources.live_documents(),
            0,
            "a stale document's token was left live"
        );
        assert_eq!(session.app().open_message, None);
    }

    // The newer one is answered with its own document.
    as_a_job(move || {
        sift_app::App::serve_bodies_held(
            &mut crate::layer::Held::new(layer),
            Some((identity, adapter.as_ref())),
        );
    });
    let fresh = heard.take(newer).expect("the newer request was answered");
    assert_eq!(fresh.status, SiftStatus::Ok);
    assert!(fresh.document.is_some());
    assert_eq!(layer.documents.lock().expect("documents").len(), 1);

    // And a request still waiting when a newer one supersedes it is answered at once.
    let waiting = ask_source(app, message, heard);
    let replacing = ask_source(app, message, heard);
    assert_eq!(
        heard.take(waiting).expect("superseded and answered").status,
        SiftStatus::Failed
    );
    assert!(
        heard.take(replacing).is_none(),
        "the newer one is still waiting"
    );

    // Each request that waits also woke the worker, whose job holds the layer while it finds
    // the account lent. The quit does not wait for that job (D-70), so this test does (#370).
    let watched = watch(app);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
    freed(&watched);
}

/// #258 — a provider that asks Sift to wait is said to be asking, with the delay it asked
/// for, rather than collapsing into "could not be displayed"; the account is not left lent;
/// and asking again once it answers opens the body.
#[test]
fn a_throttled_body_is_its_own_answer_with_the_delay_the_provider_asked_for() {
    let app = start(run_inline, ignored_root());
    let message = ordinary_message(app);
    let layer = unsafe { layer(app) }.expect("a live layer");
    let real = {
        let mut session = layer.session.lock().expect("session");
        let open = session.app_mut().account("mail").expect("open");
        open.adapter
            .replace(Box::new(Failing(sift_provider::adapter::Reason::Throttled)))
    };
    let heard: &'static Heard = Box::leak(Box::default());
    for (ticket, kind) in [
        (ask_document(app, message, 0, 0, heard), "body"),
        (ask_source(app, message, heard), "source"),
    ] {
        let answer = heard.answer(app, ticket);
        assert_eq!(
            answer.status,
            SiftStatus::Throttled,
            "the {kind} was not throttled"
        );
        assert_eq!(answer.retry_after, THROTTLED_FOR);
        assert!(answer.document.is_none() && answer.source.is_none());
    }
    {
        let session = layer.session.lock().expect("session");
        let open = session
            .app()
            .accounts()
            .find(|(n, _)| *n == "mail")
            .expect("open")
            .1;
        assert!(
            !open.lent && open.adapter.is_some(),
            "a throttle left the account lent"
        );
    }

    // The provider answers again, and the retry the reader makes is served.
    layer
        .session
        .lock()
        .expect("session")
        .app_mut()
        .account("mail")
        .expect("open")
        .adapter = real;
    let ticket = ask_document(app, message, 0, 0, heard);
    assert_eq!(heard.answer(app, ticket).status, SiftStatus::Ok);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

/// #49 under D-70 — quitting does not wait for a sync in flight, and the sync that
/// outlives the quit neither reaches the shell nor leaks the layer.
#[test]
fn shutdown_abandons_a_running_sync_rather_than_waiting_for_it() {
    let asked: &'static Asked = Box::leak(Box::default());
    let app = start_asking(asked);
    let name = "mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );

    let weak = watch(app);

    let layer = unsafe { layer(app) }.expect("a live layer");
    let held = layer.session.lock().expect("session");
    assert_eq!(
        unsafe { sift_sync_account(app, name.as_ptr(), name.len()) },
        SiftStatus::Ok
    );
    job_holds(&weak);
    let before = asked.posts.load(std::sync::atomic::Ordering::SeqCst);

    let handle = app as usize;
    assert!(
        returns_promptly(move || {
            let status = unsafe { sift_shutdown(handle as *mut SiftApp) };
            assert_eq!(status, SiftStatus::Ok);
        }),
        "shutdown waited for a sync in flight, which D-70 forbids"
    );

    // The provider answers after the quit. The running job still holds the layer, so the
    // lock this test holds is still a lock on something that exists.
    drop(held);
    freed(&weak);
    assert_eq!(
        asked.posts.load(std::sync::atomic::Ordering::SeqCst),
        before,
        "a sync that finished after shutdown reached the shell, whose context may be gone"
    );
}

#[test]
fn initialization_opens_the_log_and_a_condition_change_is_written_to_it() {
    // NFR-55's log was complete and nothing opened it. Initialization opens it with the
    // launch and the shell's core-dump readback, and the condition the boundary announces
    // is written beside it by its own identifier.
    let app = start(drop_it, ignored_root());
    let layer = unsafe { layer(app) }.expect("a live layer");
    let name = "Work Mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );
    deliver(layer);
    let text = {
        let session = layer.session.lock().expect("session");
        let log = session.app().diagnostic_log().expect("the log is open");
        std::fs::read_to_string(log.directory().join("diagnostic.log")).expect("read")
    };
    assert!(
        text.lines()
            .any(|l| l.ends_with(" runtime launch core_dumps=disabled")),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            " presentation condition account={:032x} from=none to=",
            account.to_u128()
        )),
        "{text}"
    );
    assert!(!text.contains("Work"), "{text}");
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn the_crash_counters_are_written_whole_into_the_buffer_a_handler_supplies() {
    let mut buffer = [0u8; 4096];
    let n = unsafe { sift_crash_counters(buffer.as_mut_ptr(), buffer.len()) };
    let text = core::str::from_utf8(&buffer[..n]).expect("text");
    assert_eq!(
        text.lines().count(),
        sift_subsystem::Subsystem::COUNT + 1,
        "{text}"
    );
    assert!(
        text.ends_with('\n') && text.contains("\nattributed "),
        "{text}"
    );
    assert_eq!(unsafe { sift_crash_counters(core::ptr::null_mut(), 64) }, 0);
    let mut small = [0u8; 8];
    let n = unsafe { sift_crash_counters(small.as_mut_ptr(), small.len()) };
    assert!(n == 0 || small[n - 1] == b'\n');
}

/// Every delivery's rows, by identity, in the order they arrived. Travels as the callback's
/// context, so tests running in parallel do not share it.
extern "C" fn collect_windows(
    context: *mut c_void,
    _: SiftObservation,
    _: Generation,
    rows: SiftRows<'_, SiftMessageRow<'_>>,
) {
    // SAFETY: the context is a live `Vec` for the duration of the call that ran the hop,
    // and the rows are live for the duration of the callback.
    let windows = unsafe { &mut *context.cast::<Vec<Vec<u128>>>() };
    windows.push(
        unsafe { rows.as_slice() }
            .iter()
            .map(|r| r.id.to_u128())
            .collect(),
    );
}

#[test]
fn re_observing_for_a_sidebar_row_delivers_that_scope_and_an_empty_one_delivers_nothing() {
    // #249: the sidebar shows another mailbox by cancelling the list's observation and
    // registering one anchored on the account or folder clicked. What arrives has to be
    // that scope's rows and no other's — and a scope holding nothing must deliver nothing,
    // because that is the contract the shell relies on to start a new list from empty
    // rather than leave the last mailbox on screen.
    let app = start(run_inline, ignored_root());
    let name = "mail";
    let mut account = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut account) },
        SiftStatus::Ok
    );
    sync_and_settle(app, name);

    // Folders by role, as a shell picks its icons — never by name or by number.
    let mut listed = SiftRows::<SiftFolder<'static>>::empty();
    assert_eq!(
        unsafe { sift_folders(app, account, &raw mut listed) },
        SiftStatus::Ok
    );
    let folder = |role: &str| {
        unsafe { listed.as_slice() }
            .iter()
            .find(|f| unsafe { f.role.as_str() } == Some(role))
            .map(|f| f.id)
            .unwrap_or_else(|| panic!("the replayed account lists no {role} folder"))
    };
    let (inbox, sent, trash) = (folder("Inbox"), folder("Sent"), folder("Trash"));

    // The newest message, recorded in Sent instead of the Inbox, so the two folders and
    // the account are three different lists.
    let moved: Vec<u8> = {
        let layer = unsafe { layer(app) }.expect("a layer");
        let mut session = layer.session.lock().expect("the session");
        let store = &session.app_mut().account(name).expect("open").store.store;
        let moved: Vec<u8> = store
            .query_row(
                "SELECT id FROM message ORDER BY received_at_millis DESC, id DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .expect("a message");
        store
            .execute(
                "UPDATE message_location SET folder_id = ?1 WHERE message_id = ?2",
                (sent, &moved),
            )
            .expect("move");
        moved
    };
    let moved = u128::from_be_bytes(moved.try_into().expect("sixteen bytes"));

    // Each sidebar row in turn, the way the shell walks them: cancel, then observe.
    let mut windows: Vec<Vec<u128>> = Vec::new();
    let mut observation = SiftObservation::NONE;
    let mut show = |anchor: SiftId, folder: i64| -> Option<Vec<u128>> {
        if observation.is_valid() {
            assert_eq!(
                unsafe { sift_cancel_observation(app, observation) },
                SiftStatus::Ok
            );
        }
        let before = windows.len();
        assert_eq!(
            unsafe {
                sift_observe_messages(
                    app,
                    anchor,
                    folder,
                    500,
                    collect_windows,
                    (&raw mut windows).cast::<c_void>(),
                    &raw mut observation,
                )
            },
            SiftStatus::Ok
        );
        assert!(
            windows.len() <= before + 1,
            "one registration delivered more than once"
        );
        windows.get(before).cloned()
    };

    let unified = show(SiftId::from_u128(0), 0).expect("the unified inbox delivered");
    let whole = show(account, 0).expect("the account delivered");
    assert_eq!(
        whole, unified,
        "one account is the whole of the unified inbox"
    );
    assert!(whole.contains(&moved) && whole.len() > 1);

    let in_inbox = show(account, inbox).expect("the Inbox delivered");
    assert!(
        !in_inbox.contains(&moved),
        "the Inbox lists a message recorded only in Sent"
    );
    assert_eq!(in_inbox.len(), whole.len() - 1);

    assert_eq!(
        show(account, sent),
        Some(vec![moved]),
        "Sent is not exactly the message recorded there"
    );

    // Nothing in the bin, so nothing arrives — the shell, not the layer, empties the list.
    assert_eq!(
        show(account, trash),
        None,
        "an empty folder delivered a window"
    );

    // And back to the whole account after a folder, which is a fresh window rather than a
    // diff against the folder's.
    assert_eq!(show(account, 0), Some(whole));

    let _ = unsafe { sift_shutdown(app) };
}

/// An adapter that stops inside the round trips a test names until the test lets it go —
/// a slow provider, held at the one moment that matters — and otherwise is the account's
/// own.
pub(super) struct Gated {
    inner: sift_app::Live,
    gates: &'static [&'static str],
    entered: std::sync::mpsc::Sender<&'static str>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    /// Answer every write as refused, in the provider's own terms — D-38's case (#316).
    refusing: bool,
}

impl Gated {
    /// Put a gate in front of `account`'s adapter: the receiver hears each gated round trip
    /// begin, and the sender lets one finish.
    pub(super) fn install(
        layer: &Layer,
        account: &str,
        gates: &'static [&'static str],
    ) -> (
        std::sync::mpsc::Receiver<&'static str>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (entered, entering) = std::sync::mpsc::channel();
        let (release, releasing) = std::sync::mpsc::channel();
        let mut session = layer.session.lock().expect("session");
        let open = session.app_mut().account(account).expect("open");
        let inner = open.adapter.take().expect("an adapter");
        open.adapter = Some(Box::new(Self {
            inner,
            gates,
            entered,
            release: std::sync::Mutex::new(releasing),
            refusing: false,
        }));
        (entering, release)
    }

    /// Make `account`'s provider refuse every write it is sent, and answer everything else as
    /// its own adapter does.
    pub(super) fn refuse_writes(layer: &Layer, account: &str) {
        let (entered, _) = std::sync::mpsc::channel();
        let (_, releasing) = std::sync::mpsc::channel();
        let mut session = layer.session.lock().expect("session");
        let open = session.app_mut().account(account).expect("open");
        let inner = open.adapter.take().expect("an adapter");
        open.adapter = Some(Box::new(Self {
            inner,
            gates: &[],
            entered,
            release: std::sync::Mutex::new(releasing),
            refusing: true,
        }));
    }

    fn hold(&self, what: &'static str) {
        if self.gates.contains(&what) {
            let _ = self.entered.send(what);
            // Bounded, so a test that never lets go fails rather than hangs.
            let _ = self
                .release
                .lock()
                .expect("gate")
                .recv_timeout(std::time::Duration::from_secs(30));
        }
    }
}

impl sift_provider::erased::ErasedAdapter for Gated {
    fn capabilities(&self) -> &sift_provider::capability::Capabilities {
        self.inner.capabilities()
    }
    fn enumerate_folders(
        &self,
    ) -> Result<Vec<sift_provider::adapter::RemoteFolder>, sift_provider::erased::ProviderError>
    {
        self.inner.enumerate_folders()
    }
    fn delta(
        &self,
        folder: &sift_provider::adapter::RemoteFolderId,
        cursor: Option<&sift_provider::adapter::Cursor>,
    ) -> Result<sift_provider::adapter::Delta, sift_provider::erased::ProviderError> {
        self.hold("delta");
        self.inner.delta(folder, cursor)
    }
    fn fetch_envelopes(
        &self,
        ids: &[sift_provider::adapter::RemoteMessageId],
    ) -> Result<Vec<sift_provider::adapter::Envelope>, sift_provider::erased::ProviderError> {
        self.inner.fetch_envelopes(ids)
    }
    fn structure(
        &self,
        id: &sift_provider::adapter::RemoteMessageId,
    ) -> Result<Vec<sift_provider::adapter::PartDescriptor>, sift_provider::erased::ProviderError>
    {
        self.inner.structure(id)
    }
    fn fetch_part(
        &self,
        id: &sift_provider::adapter::RemoteMessageId,
        part: &str,
    ) -> Result<Vec<u8>, sift_provider::erased::ProviderError> {
        self.hold("fetch_part");
        self.inner.fetch_part(id, part)
    }
    fn fetch_source(
        &self,
        id: &sift_provider::adapter::RemoteMessageId,
    ) -> Result<Option<Vec<u8>>, sift_provider::erased::ProviderError> {
        self.inner.fetch_source(id)
    }
    fn authentication(
        &self,
        id: &sift_provider::adapter::RemoteMessageId,
    ) -> Result<sift_provider::adapter::AuthenticationReport, sift_provider::erased::ProviderError>
    {
        self.inner.authentication(id)
    }
    fn apply(
        &self,
        batch: &[sift_provider::adapter::WireMutation],
    ) -> Result<Vec<sift_provider::adapter::MutationOutcome>, sift_provider::erased::ProviderError>
    {
        self.hold("apply");
        if self.refusing {
            return Ok(vec![
                sift_provider::adapter::MutationOutcome::Refused;
                batch.len()
            ]);
        }
        self.inner.apply(batch)
    }
    fn watch(
        &self,
        folders: &[sift_provider::adapter::RemoteFolderId],
    ) -> Result<(), sift_provider::erased::ProviderError> {
        self.inner.watch(folders)
    }
    fn search(
        &self,
        terms: &[sift_provider::adapter::SearchTerm],
        limit: usize,
    ) -> Result<Vec<sift_provider::adapter::RemoteMessageId>, sift_provider::erased::ProviderError>
    {
        self.hold("search");
        self.inner.search(terms, limit)
    }
    fn present_credential(&self, secret: &str) {
        self.inner.present_credential(secret);
    }
    fn mailbox_address(&self) -> Result<Option<String>, sift_provider::erased::ProviderError> {
        self.inner.mailbox_address()
    }
    fn wire_bytes(&self) -> (u64, u64) {
        self.inner.wire_bytes()
    }
}

/// Wait for the gated round trip to begin — the worker is inside the provider now.
pub(super) fn entered(entering: &std::sync::mpsc::Receiver<&'static str>, what: &str) {
    assert_eq!(
        entering
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the round trip never began"),
        what
    );
}

/// One call a shell makes on its loop, driven with a message.
pub(super) type LoopCall = fn(*mut SiftApp, SiftId) -> SiftStatus;
