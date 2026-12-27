# UI surface

What screens exist, what a window is, and how a user reaches everything.

**Owns:** D-97, D-98, D-101, D-118.

[UI shell](ui-shell.md) argues why the shells are native and states the requirements they must satisfy.
It describes no screen. The set implies more than twenty surfaces, names several of them inside
requirements — FR-3's disclosure, FR-33's ten sections, the blocked-content chrome — and says of none of
them whether it is a window, a sheet, or something reachable with no window at all.

That is not shell polish under [D-56](presentation-layer.md), because every state has a rendering in
every shell that ships: **the inventory is the list of places a state can be rendered**, and it has to
exist before a shell is written or the two will differ in what they can express.

## D-97 — Three window kinds, and everything else is presented within one

**Chosen:** exactly three kinds of top-level window — the **main window**, the **settings window**, and
the **standalone reader** — plus surfaces the always-on presence owns that require no window at all.
Everything else is presented within a window, and a surface that has no window available is either raised
by the always-on presence or deferred until one exists.
**Rejected:** a window per surface; a single window with everything inside it; leaving the question to
each shell.

**Why bound the kinds.** *"Windows are plural"* is normative in [UI shell](ui-shell.md), and
unconstrained that means every surface is a candidate window and the two shells will make different
choices — which is the drift [shell boundary](shell-boundary.md) calls a defect. Three kinds is the
smallest set that covers what the requirements demand: a place to triage, a place to change durable
settings, and the case where a user wants one message on screen beside another application.

**The main window** is the product. It holds an account and folder sidebar, the FR-6 message list, and
the reader — with the reader's body view under [D-90](../rendering/webview-isolation.md) being at most
one per window. Several may be open, each an independent view onto the same
[presentation layer](presentation-layer.md), which is what that document means by *"a window is a view
onto the presentation layer, never an instance of it"*.

**The settings window** is separate rather than a pane inside the main window, because
[D-72](lifecycle.md) restores main windows and their folders, and settings is not a place a user should
be restored into. It is also the surface that must be reachable when the main window is showing something
modal, which a pane cannot be.

**The standalone reader** shows one message with no list. It exists because
[FR-23](ui-shell.md)'s notification activation *"may mean opening a window on a process that has none"*,
and opening the full main window — restoring folders, loading the filter engine, painting a list — to
show one message a user asked for by name is the wrong response to that gesture.

### The surfaces, and where each lives

| Surface | Where | Notes |
|---|---|---|
| Account and folder sidebar, message list, reader | main window | FR-6; the thread reader is [D-54](../rendering/webview-isolation.md)'s native rows over one body view |
| Tags — FR-37's, by account | the sidebar, beneath each account's folders | Nested by the separator the account's adapter declares ([provider model](../mail/provider-model.md)), and flat where it declares none; a name only a nested tag implies is drawn for the tree's shape and is not a destination. Selecting a tag lists the account's messages carrying it, outside Trash and Spam. Collapse state and the sidebar's filter cover these rows as they cover folders |
| Search, with FR-20 operators and FR-21 source labels | main window | Replaces the list's contents rather than opening anything |
| Smart folders — FR-44's saved searches, with their counts | the sidebar, above the accounts | Selecting one runs its query in the search field, as typing it would; renamed, edited, reordered and removed from the row, and saved from the search in front of the user |
| Attachment list, save, and warned open | within the reader | FR-10; the save destination is the platform's own chooser, and NFR-53's final path is shown |
| Blocked-content chrome, and the count and reason | reader chrome, never in the document | [Resource broker](resource-broker.md) requires every affordance be native, because a control inside the document is one a sender can counterfeit |
| Link confirmation, and FR-42's unsubscribe destination | a sheet on the window that raised it | [Link handling](../rendering/link-handling.md) |
| Undo, and FR-16 conflict notices | transient, within the window; and the always-on presence when none is open | [D-86](../mail/mutations.md) puts the record in the layer for exactly this reason. On Linux undo needs a window, an exception [D-144](ui-shell.md#d-144--on-linux-the-always-on-surface-is-three-places-the-desktop-already-has) records with its reason |
| Permanent-delete confirmation | a sheet | [Mutations](../mail/mutations.md) makes this the one intent that is confirmed rather than optimistic |
| Add account, provider choice, FR-3's disclosure, manual configuration | a sheet on the window that started it; a window of its own on first run | See below |
| D-53 backfill progress | the sidebar, beside the account | It can run for a long time and must not be modal |
| Account settings, and installation settings | settings window | Enumerated in D-101 |
| FR-33 per-message debug view, FR-34 runtime panel | separate windows | Preference-gated and off by default; they are inspection surfaces, not part of the reading flow |
| The annunciator — D-49 conditions, D-71 process conditions | main window chrome, and the always-on presence | Reaches the user with no window open, which is D-49's own requirement |
| Re-authentication prompt, FR-26 restart prompt, quarantined intents | always-on presence, opening the relevant surface | The three [D-67](view-protocol.md) host callbacks that must work with no window. D-144 says where each is on Linux |

**Nothing in this table is modal to the application.** A sheet attaches to the window that raised it and
leaves every other window usable, which matters because Sift is an application a user leaves open —
blocking the whole application on a confirmation in one window is a behaviour a resident application
cannot afford.

### Navigation, and what "reachable" means

**Every surface above is reachable from the main window's keyboard model**, which is
[FR-24](ui-shell.md)'s requirement and is what D-98 makes concrete. Surfaces raised by the always-on
presence are additionally reachable from it, because a process with no window has no keyboard model.

**Opening a surface never destroys state in another.** A sheet does not discard the list's selection, and
the settings window does not close main windows — which reads as obvious and is the thing a shell gets
wrong when settings is implemented as a mode of the main window.

**First run has no main window until an account exists.** [UI shell](ui-shell.md) rules that the
account-less state *"is the add-account flow"* rather than an empty inbox, so the add-account surface is
the first window, and the main window opens behind it once an account is added. Adding a *second* account
later is a sheet on an existing window, which is the same flow in a different frame rather than a second
implementation.

**What it costs:** three window kinds is three restoration paths under [D-72](lifecycle.md), three
keyboard scopes, and a rule about sheets that both toolkits express differently.

**Contestable because:** the standalone reader earns its place on one gesture — notification activation —
and a simpler design would open the main window and select the message. That is defensible, and it is
rejected because the gesture is the one a user makes most often when Sift has no window at all, which is
precisely when opening the full window is most expensive.

## D-98 — Actions are a register, and the register is what FR-24 and the test harness both use

**Chosen:** every user-initiated Sift operation is a **named action** with a stable identifier, a scope,
and an enablement rule (the platform's own standard commands sit beside the register, not in it — D-118); the set is enumerated here; the command palette is a view of it; and the shell test
harness invokes actions by identifier. Default bindings are per platform and are **not** user-rebindable
in the first release.
**Rejected:** actions defined per shell; a palette with its own list; rebindable bindings now.

**Why a register.** [FR-24](ui-shell.md) requires every action be keyboard-reachable including a command
palette, and then says something stronger that nothing followed up on: *"it is also what makes the app
testable without UI automation."* That is a claim that a test can drive the application through its
action vocabulary — which is only true if the vocabulary is a real surface with stable names, reachable
across the boundary. **The action set is therefore an ABI surface**, not shell polish, and it is enumerated
here for the same reason [limits](../limits.md) is enumerated in one place: three consumers must agree on
it, and one of them is a test.

It is also what makes [provider model](../mail/provider-model.md)'s affordance rule mechanical. That
document requires that *"if an account declares no tag support, the tag affordance is absent for that
account"*, and a palette built from its own list would have to reimplement that check. A palette that is
a **view of the register filtered by enablement** gets it for free, in both shells, from one rule.

### What an action carries

| Field | Meaning |
|---|---|
| Identifier | Stable, never reused. It appears in tests, in the palette's own ordering, and in bindings |
| Scope | Application, window, list selection, or open message — which determines what must exist for it to apply |
| Enablement | A function of the current selection, the account's declared capabilities, and the account condition. An action that is not enabled is **absent from the palette**, not shown disabled |
| Default binding | Per platform, following that platform's idiom; the identifier is shared and the key is not |

**Enablement hides rather than disables**, which is the opposite of the usual convention and follows
[provider model](../mail/provider-model.md)'s rule that an unsupported affordance is *absent, not
approximated*. A greyed-out "add tag" on an account that has no tags tells the user their mail has a
feature they cannot reach; its absence tells them the truth.

### The actions

**Message and selection** — archive, delete to trash, permanently delete, move to folder, flag, unflag,
mark read, mark unread, add tag, remove tag, report junk, report not junk. These are exactly
[FR-13](../mail/mutations.md)'s intent set, and the correspondence is deliberate: **the action set MUST
NOT contain a mutation that is not an intent**, or the closed set FR-13 describes has a second door.

**Flag and unflag are two actions, not one toggle.** An identifier names one intent, and over a selection
of mixed state a toggle would have to guess which it meant. Unflag's enablement includes the selection's
state: it is **absent where nothing selected reads as flagged**, through the overlay, because there it
would change nothing. Flag is offered either way. Without unflag, a message that arrived flagged, or one
whose undo had been superseded by a later gesture, could not be unflagged from Sift at all.

**Reading** — open message, open in standalone reader, next and previous message, next and previous
unread, expand and collapse thread, show plain text, show raw source, toggle the dark transform for this
message, allow remote content for this sender, find in message, reply, reply all, forward.

**Navigation** — next and previous folder, next and previous account, go to unified inbox, focus list,
focus reader, focus sidebar, focus search.

**Search** — begin search, clear search, narrow to this account, narrow to this folder, save this search,
edit the selected saved search, remove the selected saved search.

**Application** — new main window, close window, quit, pause sync, resume sync, add account, remove
account, discard and refill the shared file store, open settings, open the per-message debug view, open the
runtime panel, and the palette itself.

**Remove account is not a mutation in the sense above**, and so carries no intent: it changes nothing in
any mailbox. It is [FR-4](../mail/accounts.md)'s erasure of what this installation holds — the queue that
every mailbox change passes through among it — and it is confirmed before it happens, in the terms
[D-89](../mail/accounts.md) requires: the per-account decisions that are lost, and any queued change that
has not reached the provider and so cannot be restored by a resync.

**Discard and refill carries no intent either.** It replaces the per-installation secret, which discards
the blob store that secret addresses ([D-43](../storage/encryption.md)). It is confirmed before it happens,
and the confirmation says what is discarded, that it is downloaded again, and that accounts, settings and
unsent changes are kept. **A shell MUST NOT call it a rotation**: that word tells the user neither that
files go nor that the network is used to bring them back.

**Undo** — undo the last reversible gesture, which acts over [D-85](../mail/mutations.md)'s undo group
rather than over a message, so a bulk operation reverses as the one gesture
[FR-17](../mail/mutations.md) promises.

**Reply, reply-all and forward are actions like any other**, and they hand off under
[FR-41](../product/scope.md). They are in this list rather than omitted because FR-41 makes the handoff a
requirement rather than a permission, and because an action set with no reply in it is the one a reviewer
would assume was an oversight.

### Bindings are fixed in the first release, and the register is the seam

**Bindings are not user-rebindable**, and this is a deferral rather than a refusal. A rebinding scheme is
durable policy with a storage entity, a conflict model, a reset path, and a permanent format — and once
users have rebound keys, changing any of that is a break. Shipping without it costs nothing that cannot be
added, because the register already gives the mechanism a rebinding surface would need: stable identifiers
to bind to. That is the [seam](../glossary.md) [scope](../product/scope.md) requires of anything deferred.

**The default set follows each platform's idiom rather than being shared.** A shared key map would be
wrong on at least one platform, and the thing that must be identical across shells is the action set, not
the keys. This is [D-17](shell-boundary.md)'s rule applied precisely: *what a shell can do* is the
boundary's business, and *how a user asks for it* is not.

**What it costs:** a register that must be kept in step with three consumers, and an enumeration that will
be incomplete the first time somebody adds a feature without adding its action.

**Contestable because:** hiding disabled actions makes the interface change shape between accounts, and a
user with a Gmail account and an IMAP account will find that the same keystroke does nothing in one of
them with no visible reason. Showing them disabled would explain it — at the cost of advertising
capabilities the account does not have, which provider-model chose against for the affordance and this
follows for the action.

## D-118 — The register governs Sift's actions; each shell supplies its platform's standard commands beside them

**Chosen:** a shell's menus carry the register's actions **and**, alongside them, the commands its platform
gives every application — the clipboard (cut, copy, paste, select all), hiding and showing the
application, the platform's services, minimizing, zooming and arranging windows, the open-window list, the
help menu, and the application's about panel. Those commands are **not register actions**: they carry no
identifier, are absent from the palette and the test harness, and are dispatched to whatever the platform
says has focus rather than to the layer. **About is one of them**, not an action.
**Rejected:** reimplementing the platform's commands as register actions; leaving them out of a menu built
from the register; making about a register action so every shell gets it from one list.

**Why they are not actions.** D-98 names every user-initiated *Sift* operation, because the palette, FR-24
and the test harness must agree on one vocabulary. Copy, paste, hide and minimize are not Sift operations.
They are the platform's own, identical in every application, delivered to the focused text field, web view
or window by the platform's dispatch, with no enablement rule Sift decides — whether copy applies is a
question only the focused control can answer. Registering them would have the layer decide something it
cannot see, and a register that differs per platform is the "actions defined per shell" D-98 rejects,
arriving from the other direction.

**Why they must be present anyway.** On at least one platform the clipboard's keystrokes reach a text
field only through the menu's standard items, so a menu built from the register alone leaves an address
that cannot be pasted into the add-account sheet and a message whose text cannot be copied. The open-window
list, hide and minimize are what a user of that platform reaches for without reading anything, and
[FR-24](ui-shell.md)'s keyboard reachability does not stop at Sift's own verbs.

**About is the borderline case, and it is the platform's.** It is application-scoped, which argues for the
register, but it performs nothing in the layer: it shows the version and build the package carries,
[D-62](../build/packaging.md)'s source revision where the build records one, and the licence. Each
platform has a standard about surface that a user already knows where to find, and each shell presents
it. The cost is that a shell can forget it, which the register would have prevented; the answer is that
no platform's conventions omit it, so its absence is visible in a way a missing Sift action is not.

**Two rules keep the two sets apart.**

- **A platform command never takes a register binding.** A default key the platform assigns to one of its
  commands is not given to an action, and an action's default is not given to a platform command; each
  shell checks this at launch in its development build, as it checks the register against its menus.
- **Enablement follows the owner.** A register action that is unavailable is absent, as D-98 requires; a
  platform command follows its platform's convention, which on most platforms is to be shown disabled.
  The two conventions sit in one menu deliberately, because each is what its owner's users expect.

**Contestable because:** one menu now mixes items that disappear with items that grey out, and a
reviewer reading the menu cannot tell from it which is which; and the platform commands are untested by
the harness, so a shell that drops one is caught by a user rather than a test.

## D-101 — Settings are enumerated with their defaults, and shown by topic with the scope inside each

**Chosen:** the settings surface is enumerated here, and every setting has a stated default. The window
shows them under **topic tabs** — General, Accounts, Reading, Privacy and Network — and inside each tab
keeps the **scope** [data model](../storage/data-model.md) already stores a setting at: the installation's
settings first, then one group per account, headed by the account's name. The *Tab* column below assigns
every setting, so both shells place it the same way.
**Rejected:** one scrolling list grouped by scope alone, which is what this decision chose until #282;
leaving the grouping or the defaults to each shell; a settings surface that accretes per feature.

**Why enumerate at all.** Roughly a dozen settings are named in passing across this set — *"the budget is
user-configurable"*, *"the dwell is configurable, including off"*, *"list subscriptions and custom rules
MUST be user-manageable"* — and several have no value anywhere. Under [D-56](presentation-layer.md) the
surface is written twice, in Swift and in GTK, so a settings model that accretes per feature ends up
shaped differently in each, which is *"a capability that exists for one shell and not the other"* by
another route.

**Why topic first.** People look for a setting by what it does, and scope is a storage concept: a user does
not know what an installation is, and a window that leads with it reads as a specification rather than a
settings page. Topic tabs are also what every Mac application's settings window is, so the window is
navigable the way the platform's own are.

**Why scope survives inside each tab.** It is the split that decides behaviour: an account setting
disappears with [FR-4](../mail/accounts.md)'s removal and an installation setting does not. So no tab
mixes the two in one group — an account's settings sit under that account's name, with a line saying
they go with the account when it is removed — and the cache budget (General) is never beside the
per-sender allowlist (Privacy, under each account), which look related and have opposite lifetimes. The
allowlist is the one that matters, because [data model](../storage/data-model.md) says it *"is security
state, not a preference, and MUST be treated as such"*.

**The window speaks in words, not identifiers.** The *Owner* column is for this specification. A shell shows
no requirement or decision identifier and no stable key; each label says what the setting does, and every
control carries that label for a screen reader.

### Installation settings

| Setting | Default | Tab | Owner |
|---|---|---|---|
| Cache budget for bodies, attachments and blobs | 90 days or 2 GB, whichever binds first | General | [NFR-14](../storage/cache-and-blobs.md) |
| Envelope and index budget | L-20 | General | [NFR-52](../storage/cache-and-blobs.md) |
| Single-fetch ceiling before confirmation | L-13 | Network | [NFR-39](../runtime/network-conditions.md) |
| Filter-list subscriptions and custom rules | the standard public blocking and privacy lists, plus the bundled email list, all enabled | Privacy | [FR-27](../rendering/content-blocking.md) |
| Random delay before a message's images are asked for | **off** | Privacy | [D-134](resource-broker.md) |
| Dark transform | **off** | Reading | [FR-31](../rendering/dark-mode.md), which makes it opt-in by name |
| Mark-read dwell | L-21, and it may be set to off | Reading | [D-52](../mail/mutations.md) |
| Data cap, and the accounting window | no cap; a 30-day rolling window | Network | [FR-36](../runtime/network-conditions.md) |
| Proxy for images, with its login beside it | **none** | Network | [D-135](resource-broker.md); the login is a [credential item](../security/credentials.md) and not a setting, so it can be entered or removed here and never shown |
| Per-network overrides | none; detection decides | Network | [FR-35](../runtime/network-conditions.md) |
| Quiet mode, and notification defaults for new accounts | quiet off; notify on new mail in the inbox only | General | [FR-23](ui-shell.md) |
| Debug view and runtime panel | **off** | General | [FR-33, FR-34](../runtime/observability.md), preference-gated by their own decision |
| Start at login — **Linux only**; on macOS the choice is in the menu-bar item and has no row here | **off** | General | [D-119](process-model.md#d-119-on-linux-settings-holds-the-choice-and-sift-cannot-read-it-back). Shown with the last answer the system gave, and, after a refusal, with the way to try again |

### Account settings

| Setting | Default | Tab | Owner |
|---|---|---|---|
| Watched folder set | the inbox and the account's special-use folders | Accounts | [FR-43](../runtime/scheduling.md) |
| Per-folder notification rules | inherited from the installation default at account creation | Accounts | [FR-23](ui-shell.md) |
| Paused | not paused, including for an account added while others are paused | Accounts | [D-95](../runtime/network-conditions.md) |
| Write authorisation | **off** — the account is watched and not written to | — | [D-110](../mail/mutations.md), and the control is beside the queue it releases rather than here |
| Per-sender remote-content allowlist | empty | Privacy | [FR-8](../rendering/pipeline.md) — **security state**, and presented as such rather than as a preference list |
| Per-sender dark-mode choices | empty | Reading | [FR-31](../rendering/dark-mode.md) |

The Accounts tab also holds each account's [FR-4](../mail/accounts.md) removal, beside the settings it
erases. The Privacy tab also holds the discard-and-refill of the shared file store, with the installation's
settings and above any account's: it is an action, not a setting, so it has no row and no default.
A setting the layer reports that no row here assigns is a defect in this table; until it is fixed, a shell
shows it under General rather than not at all.

**A new setting is recorded in these two tables, in the change that adds it**: its row, with its default
and its tab, and nowhere else in this set. Every shell that ships then gives it a tab and a label in the
same change. A shell that does not ship yet owes it from the row, as
[D-151](ui-shell.md#d-151--a-shell-draws-words-and-reports-and-the-core-decides) has it.

**The two per-sender lists are shown but are not edited like preferences.** They are records of decisions
the user made in context — allowing a sender's images, keeping a sender's own dark styling — and the
settings surface's job is to make them **reviewable and revocable**, not to invite bulk editing of a
security-relevant list in a screen away from any message.

**Every default above is a decision that ships**, which is why they are here rather than in each shell. A
default chosen independently by two shells is two products, and the ones that matter most are the ones
that look least like decisions: dark transform off, debug off, no cap, allowlist empty.

**What it costs:** a surface that must grow deliberately, and two tables that go stale the first time
somebody adds a preference without adding a row.

**Contestable because:** the tab assignment is a judgement the layer does not carry — each shell maps a key
to its tab from the *Tab* column, so a new setting needs a line in every shell that ships as well as its
row here — and a topic tab can still hold settings with opposite lifetimes, separated only by the account
headings inside it. The defence is that lifetime is still shown wherever it differs, and that a shell that
*invents* a setting, ships a different default, or places a setting in another tab is the failure this
exists to prevent.

## Related

- [UI shell](ui-shell.md) — D-1, FR-6, FR-22, FR-23, FR-24, and why the shells are native
- [Presentation layer](presentation-layer.md) — what the shells bind to rather than decide
- [State register](state-register.md) — the states these surfaces render
- [Lifecycle](lifecycle.md) — D-72, which restores some of these windows and deliberately not others
