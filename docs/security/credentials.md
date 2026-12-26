# Credentials

**Owns:** D-36, D-88, D-146, D-147, FR-2, NFR-23.

## FR-2 — Authentication

OAuth 2.0 with PKCE, conducted through the **system browser**, returning through a registered URI scheme
handler (D-36). Refresh tokens live in the OS credential store only. Refresh MUST be silent; failure MUST
produce an explicit re-auth prompt rather than a silent sync stall.

The system browser rather than an embedded view is not a convenience choice: an embedded authentication
view sees the user's password, defeats the provider's own phishing protections, and is increasingly
refused by providers outright.

### Password and hybrid authentication

**A generic IMAP account and a JMAP account authenticate with a password, and Sift MUST NOT try to know
what kind it is.** An application-specific password, a device password and an ordinary one are
indistinguishable at the protocol, and a client that guesses gets it wrong for some provider. It is a
secret the user supplied, it goes in the credential store under NFR-23 like every other, and the
provider's own guidance is what tells the user which to generate.

**Such an account is added by a server address, a user name and a password, and needs no OAuth client.**
A self-hosted server has no fixed host and usually no client registration to offer, so the address is the
person's to type, and it is recorded per account so a restart reconnects to it. The address and the user
name are not secrets and live in the account registry; the password is an item in the credential store and
nowhere else, and FR-4's erasure destroys it by the same enumeration as every other item. The address is
HTTPS only, verified through the OS trust store (D-30): a plain `http` address is refused rather than
upgraded. A connection may be made to it on the person's own machine or network, because the person typed
it rather than a sender choosing it ([D-123](../mail/providers/jmap.md)); the only other such address is
the image proxy's ([D-135](../architecture/resource-broker.md)). An IMAP server's address is a host and a
port rather than a URL, and it is held to the same rule: TLS always, and the password only after the
certificate is verified. [D-148](../mail/providers/imap.md) says how the password is proved or sent, and
which refusals are about the password at all.

**Adding such an account asks the server first, and saves nothing until it answers yes.** What was typed
is read and refused where it cannot be used; then, off the main thread, Sift discovers the server's session
as that user. Only once the server has accepted the password is the account created and the password
written to the credential store, so a sign-in that fails leaves no account and no stored password. The add
screen waits for the answer and stays open on a failure, saying which of a small set it was — the name did
not resolve, no connection could be made, the certificate is not trusted, what answered is not a server of
the kind chosen, the password was refused — in the shell's words (D-56). An account added without asking
looked added and then failed every poll in silence, which is the defect this exists to prevent. The account
starts read-only like every other (D-110).

**Where a provider offers OAuth over IMAP, Sift uses it rather than a password.**
[D-7](../mail/providers/gmail.md)'s Gmail design needs exactly this — it holds an IMAP connection as a
doorbell beside an API delta, and that connection authenticates with the same OAuth grant rather than a
second credential. The bearer mechanism is the one [D-148](../mail/providers/imap.md) names; what matters here is that
**one account has one grant**, so a refresh under D-88 re-authenticates both paths and a revocation
removes both.

**A rejected password is classified the way a rejected refresh is.** D-88's rule applies unchanged: the
account enters *needs authentication* only on an explicit server-side rejection of the credential, and
never on a transport failure or an unparseable response, for the captive-portal reason that decision
gives. A password changed on the server is therefore indistinguishable from a password revoked, which is
correct — both need the user, and Sift does not need to know which.

**A refused password stops the account asking.** A password is refused again on every attempt, and a
server that counts failed sign-ins locks the account out for them, so once the server has refused it
nothing more is sent until the person enters a new one. The new password replaces the stored item and the
account is repaired in place: unlike a grant, there is nothing to replace, so no new account is added.
A password account whose stored password is missing is in the same state, so FR-2's prompt asks for one
rather than leaving removal as the only repair.

**The refusal is held for the life of the process, not across a restart.** A launch presents the stored
password once more, on its first sync, and latches again if it is refused. The password may have been
changed back, or the server's lockout lifted, in the meantime, and a prompt carried across launches for an
account that now works is a prompt the person learns to dismiss; the cost is one refused attempt per
launch rather than one a minute.

### Credential items

**One item per account per credential kind**, named by a stable scheme combining the service name, the
account's own identity under [D-89](../mail/accounts.md), and the kind. The **scheme** is permanent —
[platform baseline](../product/platform-baseline.md) records that the service and access-group names are
*"published in the Cask zap stanza, so a change breaks zap cleanup for existing users"*, and a naming
scheme that cannot be enumerated cannot be uninstalled. Individual items are not permanent; they come and
go with accounts.

Keying on the account's identity rather than on its address is what makes an item survive the address
changing, and is why D-89 exists. An item whose account no longer exists is recognisable by that key
alone, so **FR-4's erasure can be asserted by enumeration** rather than believed.

**The installation has items of its own under the same scheme**, keyed on a reserved identity that no account
can have: its secret (D-43), and the login for the image proxy where the user saved one
([D-135](../architecture/resource-broker.md)). The proxy login is one item of its own kind. It holds the
address it was entered for beside the user name and password, so it is never sent to another proxy. The
address without the login is an ordinary setting. The item is read only when an image is fetched, is
written and removed only when the user asks, and appears in no database, log or crash report, as NFR-23
requires of every other. Removing an account does not touch it, and on macOS uninstalling with cleanup
removes it with the rest, because that deletes by service name rather than by kind. On Linux nothing does:
[D-146](#d-146--on-linux-credentials-are-items-in-the-secret-service) says what an uninstall leaves.

### When the credential store goes away mid-session

[Failure model](../runtime/failure-model.md) covers the store being unavailable **at launch**. It can also
become unavailable while Sift is running — a session lock policy, a keyring service that exits, a user
who locks their keyring deliberately.

**Material already read stays usable, and Sift MUST NOT tear down working accounts.** The account keys
and tokens in memory are what the process is already using; discarding them would convert a recoverable
condition into an interactive re-authentication of every account, which is the cascade NFR-34 warns
about, arriving from the credential store instead of the network. **An account enters *storage
unavailable* only when it needs material it does not hold** — a refresh that must write, or an account
opened for the first time this session.

**In-memory credential material lives for the life of the process** and is released on the shutdown path
[D-70](../architecture/lifecycle.md) defines. [Privacy](privacy.md) already concedes this material is in
memory and that its absence from a crash dump is *"unverifiable in principle"*; what is stated here is
that it is not re-read per use, because a design that re-read on every request would put the credential
store on the hot path and would still not shorten the window that matters.

See [accounts](../mail/accounts.md).

Because Sift stays resident with no window (see [process model](../architecture/process-model.md)), a
failed refresh may occur when there is nothing on screen to prompt. The re-auth prompt MUST therefore be
raised through the always-on surface in [UI shell](../architecture/ui-shell.md), and the affected account
MUST show as needing attention rather than merely stalling. *Needs authentication* is the
highest-precedence condition in [failure model](../runtime/failure-model.md), which owns how it composes
with everything else that can be wrong with an account.

## D-88 — The flow, in the detail that decides whether an account survives it

**Chosen:** Sift is a **public** client with no embedded secret; the scope set per provider is fixed
before the client is verified and is permanent; a refresh is **single-flight** per account; a rotated
token pair is written to the credential store **before** it is used and the previous pair is retained
until the new one has succeeded once; and a refresh failure is non-transient **only** when the provider
returns a well-formed error explicitly denying the grant.
**Rejected:** an embedded client secret; per-request refresh; treating any refresh failure as
authoritative; discarding the previous token pair on receipt of a new one.

FR-2 gives the shape — OAuth 2.0, PKCE, system browser, silent refresh — and each of the five points
below is a place where the obvious implementation loses the user's account rather than degrading.

**Public client, no embedded secret.** A secret shipped in a binary distributed through
[three channels](../product/platforms-and-distribution.md) is not a secret, and treating it as one would
make every security property that rested on it false. PKCE is what replaces it, which is why FR-2 names
it rather than treating it as an option.

**The scope set is permanent, and it is smaller than it looks.** A scope string is baked into the
verified client and into every existing user's grant, so widening it later forces the entire install base
through re-consent. Each provider document records its own set. Two rules hold across all of them: the
set is the minimum for read, search, the FR-13 intent set, and reading the address of the mailbox the
grant reaches ([D-89](../mail/accounts.md)), and **no scope is ever requested for
sending or composing, and none wider than that minimum** — so a scope whose addition over the minimum
is a submission path is refused, however its name reads.

**Where a provider's minimum itself authorizes sending, the constraint moves to the code, and the
provider document says so.** This rule once also promised that [the no-send constraint](../product/scope.md)
would be checkable against an authorization screen. That promise was false for
[Gmail](../mail/providers/gmail.md): no scope there reads content and applies labels without also
authorizing send, so the narrowest scope that delivers FR-13 is a submission capability on the consent
screen. The alternative — the read-only scope, with archive, label and trash absent — gives up the
triage the product exists for, and the no-send constraint is written about code paths, not grants. So
for such a provider the check a reviewer makes is the [D-13](../mail/provider-model.md) committed
endpoint list: every send method in the published schema is absent from it, a test fails if one is
added, and no submission protocol is spoken. A scope wider than the minimum is still refused even
where the minimum can send, because it adds a path that list cannot bound — a mail protocol with its
own submission channel.

**Refresh is single-flight per account.** Push, delta, body fetch and queue flush run concurrently under
[D-19](../architecture/overview.md), so an expired token produces several simultaneous refusals and, with
no coordination, several simultaneous refreshes. Against a provider that rotates refresh tokens, the
second refresh presents a token the first has already spent, and the provider's correct response is to
invalidate the grant — **so the uncoordinated implementation logs the user out by trying too hard.** One
refresh at a time per account, with the others awaiting its result.

**A token is refreshed when the provider refuses it, and the refused work is tried once more.** An access
token lives about an hour and Sift runs for days, so refreshing only when an account is reconnected — at
launch or sign-in — left every poll after the first hour failing until a restart (#240). The trigger is
the provider's own refusal of the access token, not a clock: Sift keeps no expiry beside the token, and a
refusal is the one signal that is right whichever way the provider's lifetime and the machine's clock
disagree. A sync whose token is refused asks the broker for one refresh and, given a new token, walks
again **once** — a second refusal after a fresh credential is not about the credential. The sync is the
one place this happens because it is the one job every account runs every poll: a flush or a body fetch
refused in between fails as it would have, and finds the renewed token after the next sync renews it. The refresh's request to the
token endpoint is made with the application let go of, as every other round trip is
([D-122](../architecture/lifecycle.md)); taking the single-flight slot, reading the refresh token and
storing the new pair are held. A refresh that fails transiently latches nothing and is tried again on the
next refusal; a denial latches *needs authentication*, after which the account's refusals stop asking
the token endpoint until a person signs in again. A pair granted for an account removed while the
request was out is discarded, never stored, because removal has already erased its credentials. That holds
for every request for a pair, a reconnect's included, and whichever of the two finishes first;
[D-147](#d-147--a-refused-removal-leaves-the-account-listed-and-the-keys-go-last) says what becomes of it
where the removal is refused.

**The write precedes the use, and the old pair is kept until the new one works.** The dangerous window is
between receiving a rotated pair and durably storing it: a crash there leaves the provider having retired
the old refresh token and Sift having lost the new one, which is a total lockout requiring interactive
re-authentication. So the new pair is written first and used second, and the previous pair is retained —
marked superseded — until the new one has completed one request. Providers commonly tolerate the old
token briefly, which is exactly the window this exploits, and retaining it costs one extra credential
item for seconds.

**A pair the credential store refuses to hold is kept in memory until it is stored, and is not used before.**
The provider may have retired the old refresh token already, so dropping the new pair would lock the account
out over a store that was only locked. The account enters *storage unavailable*, and the kept pair is written
before the stored one is next read, at a reconnect as much as at a refresh. While the store still refuses it
nothing is sent, so the retired token is never presented. If the stored pair is no longer the one the kept
pair replaces, the account was signed in to again meanwhile, and the kept pair is dropped instead: it MUST
NOT overwrite a newer one. **Quitting before the store takes it loses it**, and where the provider had retired
the old token the person signs in again. There is nowhere else it could be written, under NFR-23.

**A token the store refuses to read is not a token that is gone.** The superseded token stands in only for one
that is gone. Presenting it because the current one could not be read would present a retired token as current,
and calling the pair absent would ask for a sign-in the account does not need.

**A refresh failure is non-transient only when the provider says so.**
[Failure model](../runtime/failure-model.md) enters *needs authentication* on a refresh *"that failed
non-transitively"* and never defined the term. The classification is narrow deliberately: only a
well-formed provider error explicitly denying the grant counts. A transport failure, a 5xx, a timeout, a
throttling response under [D-87](../mail/provider-model.md), and **anything that is not a well-formed
provider error response** are all transient.

That last clause is doing specific work. [NFR-34](../runtime/network-conditions.md) warns that a captive
portal returns *"plausible-looking HTTP responses"* and must not *"cascade into re-prompting for
credentials on every account at once"* — which is precisely what a lenient classifier produces the moment
a user opens a laptop on hotel wifi. **A response that does not parse as the provider's own error
document is evidence about the network, not about the grant.**

**Removal revokes, best-effort, and never blocks.** [FR-4](../mail/accounts.md) makes removal *"provably
erase"* local state, and most users will assume that includes Sift's access to their mailbox — an
assumption that is wrong unless the grant is revoked at the provider. So removal attempts revocation. It
**MUST NOT** block on it, because a user removing an account while offline, or after the credential has
already expired, must still be able to remove it; the local erasure FR-4 specifies is what is provable,
and revocation is best-effort on top.

**Revocation is withheld while another account may be on the same mailbox.** A grant belongs to a
client and a person, not to a Sift account, and a provider that revokes a token revokes the grant it came
from — so revoking on removal would sign out any other account on the same mailbox. That is exactly the
state re-authentication produces under [D-89](../mail/accounts.md): the new sign-in is a second account on
the mailbox, and the old one is removed after it. Each sign-in records the address the provider says the
mailbox answers to, so removal revokes when every other account of the same provider is known to be a
*different* mailbox, and withholds otherwise. Where either address is unknown — a provider that cannot
say, or an account added before addresses were recorded — it takes the conservative answer. The cost is a
grant left standing in that case; the person can still revoke it from the provider's own console, whereas
an account signed out behind their back is a silent failure of the kind FR-2 exists to prevent.

**The in-flight flow's secrets are held in memory and nowhere else.** The PKCE verifier and the state
parameter exist before the account does, so they cannot live in an account store, and they are worthless
afterwards, so they MUST NOT live in the credential store either. They are held for the duration of one
authorization, bounded by a timeout, and discarded. **Concurrent authorizations correlate by their state
parameter** — which is the work D-36 below already says that parameter is doing against a forged callback,
serving a second purpose here — and a callback whose state matches no flow in progress is discarded
without comment.

**What it costs:** a refresh path with a coordination primitive, a transient credential item, and a
classifier whose default answer is "try again", which means a genuinely revoked grant takes longer to
surface than it would under a lenient rule.

**Contestable because:** the conservative classifier delays the *needs authentication* prompt for a user
whose access really was revoked, and FR-2's whole point is that a silent sync stall is unacceptable. The
answer is the asymmetry: a late prompt is an annoyance, and a prompt raised on every account because a
hotel router answered a refresh with a login page is an application that appears to have lost the user's
credentials.

## D-36 — Authorization returns through a URI scheme, not a socket

**Chosen:** register an application URI scheme and receive the authorization code through the operating
system's handler.
**Rejected:** a loopback HTTP redirect on an ephemeral port; the device authorization flow.

**Why.** The loopback redirect is the pattern providers recommend for desktop applications, and it
**contradicts NFR-24** — it opens a listening socket, which that requirement prohibits for any purpose.
That contradiction sat unremarked in this documentation set while NFR-24 was stated absolutely.

It could have been resolved with a carve-out: a listener bound to loopback, on an ephemeral port, open
only during an interactive flow. A scheme handler resolves it better, by removing the socket rather than
excusing it. NFR-24 then stays absolute and unqualified, which is a far cheaper property to test and to
audit than a bounded exception — and combined with [D-2](../architecture/process-model.md) removing the
IPC socket, it makes "Sift never listens" literally true.

The device authorization flow also avoids a socket, and was rejected on experience: entering a code in
another window is a markedly worse first run, and support for it across the mail scopes Sift needs is
inconsistent.

**What it costs:** a registered scheme per platform, and its Flatpak counterpart. A scheme handler is also
a surface any local application can invoke, so the authorization state parameter is doing real work
against a forged callback rather than being ceremony.

**A registration that did not install is checked before a flow starts, not discovered after one.**
[D-71](../architecture/lifecycle.md) makes it a process-scoped refusal: Sift MUST NOT begin an
authorization whose callback has nowhere to arrive, because the user then experiences a working
credential entry followed by silence, and concludes their credentials were rejected. The check is cheap
and the alternative is the diagnosis problem below, met by every affected user.

**A shell reports what its bundle claims; the core decides what that means.** The rule above was stated
and then not enforced, because the boundary asked a shell for the conclusion — *is the scheme
registered?* — and a shell answered it with a constant. The distinction that makes the refusal real is
that only a bundle can say which schemes it registers, and only the core knows which scheme a given
client requires. So the shell states the client it was configured with and the schemes it claims, and
every judgement about them is made once, in the core, for both shells.

**Where the client identifier enters the core.** At initialization, alongside the schemes, and nowhere
else. It is configuration rather than a secret — a public client's identifier appears in every
authorization URL it generates, which is why PKCE exists — but it is needed in three places that must
agree: the scheme derivation, the authorization being begun, and the refresh that reconnects an account a
previous run left in the container. A shell repeating it at each call is a shell that can disagree with
the bundle it is running out of.

**The return route is the platform's, and the declared redirect is unchanged.** What D-36 settles is that
the authorization code comes back through a registered URI scheme and never through a socket, and that
holds. *How* the running process is handed the callback is not the same question, and asking the
operating system to route it — a browser following a server redirect into a custom scheme, the launch
services database resolving it, and the application being alive to receive it — makes three things that
can each fail after the user has granted consent. The last cannot succeed at all when the process has
changed, because the PKCE verifier exists only in the process that began the flow.

So where the platform offers an authentication session that opens the system browser and returns the
callback to the caller directly, that is what a flow started inside Sift uses. It is the same browser
with the same cookies, and Sift still never sees the password, which is the whole reason an embedded view
was refused above. The scheme remains registered, because a provider may still return out of band and a
callback arriving that way should be answered rather than dropped.

**Contestable because:** providers document and test the loopback path most thoroughly, and a scheme
registration that fails to install is a first-run failure with no obvious diagnosis. ~~If a provider
refuses scheme redirects for the scopes Sift needs, NFR-24 gets its carve-out after all.~~ **Amended:** that
case has arrived, for Google on Linux, and the provider is left out there instead of NFR-24 being relaxed
([below](#google-is-not-offered-on-linux)). The
authentication session is also a platform affordance rather than a portable one, so a platform without an
equivalent falls back to the operating system's routing and inherits its failure modes. Linux is that
platform.

### D-36 on Linux: the desktop delivers the callback, and Sift tests that first

**Chosen:** the browser hands the callback to the desktop, and the desktop hands it to Sift over the
[session bus name](../architecture/process-model.md) D-145 gives it. Before a browser opens, Sift sends itself an
address by the same route and goes on only if it comes back. Microsoft signs in this way. **Google is not offered
on Linux.**
**Rejected:** a loopback listener for the providers that recommend one; Google's iOS/macOS client type on Linux;
keeping the PKCE verifier on disk so that a restarted Sift could finish; trusting the package's own claim to the
scheme; pasting the address back by hand.

**Neither provider has been tried on Linux.** The Linux work is deferred, and what follows was read on 2026-12-25
from the providers' published pages and the desktop projects' source. Each statement about their behaviour is a
hypothesis until a real sign-in shows it. #432 holds those sign-ins, and they need a person with accounts.

| Provider | On Linux | Tried |
|---|---|---|
| Microsoft | Offered, returning on Sift's own scheme, with the redirect and the client registration macOS uses | **Not tried** |
| Google | Not offered: no return Google documents for a Linux application is open to Sift. Provisional | **Not tried** |
| A server address and a password | Unaffected. Nothing returns from a browser | Not part of this question |

#### Before the browser opens

Three things are established when the person asks to sign in, in this order. If one fails, no browser opens.

1. **The package claims the scheme.** The shell reads the installed desktop entry and reports the schemes in it. As
   on macOS, the core decides whether the one this client needs is among them.
2. **The desktop knows a handler for it.** The desktop's
   [link portal](https://github.com/flatpak/xdg-desktop-portal/blob/383383e02538af1487e14b9e2acda7a3684bc410/data/org.freedesktop.portal.OpenURI.xml)
   answers this without opening anything. Its answer is yes or no and never *which* application, so a yes does not
   settle the question. An older portal has no such call, and then the third step decides alone.
3. **The handler is this Sift.** Sift asks the portal to open an address on its own scheme that carries one random
   value, and waits a short, bounded time for that value to arrive on its bus name. This is the only check that
   tests the route itself. The address is not a callback: it holds nothing about an account, is never matched
   against a sign-in, and is worthless once it has arrived or the wait has ended.

The first two are cheap and open nothing, so they also run at launch and raise
[D-71](../architecture/lifecycle.md)'s condition. The third can start another application, so it runs only when a
person has asked to sign in.

**What the person is told** names the fault and what to do, and never suggests that a password was refused:

| What failed | What Sift says |
|---|---|
| The package does not claim the scheme | This copy of Sift cannot receive sign-in replies. Reinstall it |
| The desktop knows no handler | The desktop does not list Sift for its sign-in links yet. Log out and in again, and reinstall Sift if that does not help |
| The address did not come back | Sign-in links on this computer do not reach Sift, and another application may be receiving them. Choose Sift for them, then try again. Sift cannot name the other application, because the desktop does not tell it |

**What the test cannot see.** Where more than one application claims the scheme, the portal
[asks the person which to use](https://github.com/flatpak/xdg-desktop-portal/blob/383383e02538af1487e14b9e2acda7a3684bc410/desktop-portal/open-uri.c),
and a browser outside a sandbox need not go through the portal at all. So a passing test can still be followed by a
callback that goes elsewhere. The application that receives it cannot redeem the code, because the verifier never
left Sift, and the sign-in ends at its time limit.

#### When the callback arrives

**Sift is running.** The desktop passes the address to the running process, whether or not it has a window. It is
matched by its state parameter as D-88 says. A match completes the sign-in and brings the window forward. Anything
else is discarded without comment and raises nothing, because any program of the same user can send one.

**Sift is not running.** The desktop starts it, and the sign-in cannot be finished: the verifier went with the
process that began it, and D-88 keeps it nowhere else. The code is not redeemed, stored or logged. This is an
ordinary launch that opens the window, which says **a sign-in did not finish because Sift had closed, and to start
it again**. It is the one exception to discarding without comment. The person has just given consent, and silence
would read as a refused password. The sentence is fixed and takes nothing from the address, so a program that forges
one gains only the power to show it, once per launch.

**If the callback never arrives,** nothing tells Sift that the browser was closed, which macOS's authentication
session does. The sign-in stays on screen with a way to cancel it, and says that it timed out when D-88's limit is
reached. A callback that comes later is discarded like any other.

**Quitting ends a sign-in in progress.** Where [D-119](../architecture/process-model.md#d-119-on-linux-settings-holds-the-choice-and-sift-cannot-read-it-back) makes closing the last
window a quit, the notice it already shows says that this ends the sign-in too.

#### Google is not offered on Linux

Every return Google documents for an installed application was checked against Sift's constraints:

| Return | Why not |
|---|---|
| Loopback, with the desktop client type. The one Google [recommends for Linux](https://developers.google.com/identity/protocols/oauth2/native-app) | It is a listening socket. NFR-24 has no exception |
| A URI scheme, with the iOS client type, as on macOS | Google documents that type for [iOS and macOS](https://developers.google.com/identity/sign-in/ios/start-integrating). Its [policy](https://developers.google.com/identity/protocols/oauth2/policies) requires a separate client for each platform an application runs on, of the type that best matches the platform. For Linux that is the desktop type |
| The device flow | [Its permitted scopes](https://developers.google.com/identity/protocols/oauth2/limited-input-device) include none that reads mail, so D-36's rejection of it stands here for a second reason |
| Copying a code by hand | No longer supported |

**This is a limit of the Linux build, not a stage of it.** The iOS client type might well work on Linux. That is
not the question that decides it: Sift must put its Gmail access through Google's verification (R-1), and using a
client type against the published policy risks that access for the macOS users who already have it.

So a Linux build is configured with no Google client, and Gmail is absent from the add-account choices, which say
that Google offers no sign-in Sift can use on Linux. It is the exception recorded for
[the Linux release](../product/platforms-and-distribution.md#go-to-release), and it stops no other provider.

**It is provisional on Google's own words, and reopens if they change**: if Google documents a return for Linux
that needs no listener, or states in writing that the iOS type may be used there. A sign-in that merely succeeds
does not reopen it. Relaxing NFR-24 would also answer it, and that is the owner's to decide.

**What it costs:** Linux users with Gmail cannot add it. Everyone else gets a sign-in with more ways to fail than
macOS has, and one extra round trip through the desktop before each.

**Contestable because:** Gmail is the largest provider, and a loopback listener open for one sign-in is what most
Linux mail clients use. The self-test can also open a chooser, or another application, before the browser appears.

## D-146 — On Linux, credentials are items in the Secret Service

**Chosen:** on Linux the OS credential store is the desktop's **Secret Service**, reached over the session bus.
Every credential kind is an item of its own there, exactly as on macOS. The Flatpak asks for that one bus name.
Sift never asks for a password prompt unless the person has just asked for something that needs one, and it
refuses when there is no store to use.
**Rejected:** the desktop's Secret portal; using the portal when sandboxed and the Secret Service otherwise; a
file, a database or a collection that lasts only for the session as a fallback; amending NFR-23.

**The Linux work is deferred and none of this has been run.** What follows was read on 2026-12-25 from the
projects' own source and specifications. Each statement about a desktop's behaviour is a hypothesis until the
packaged application shows it. So [D-9](../product/platforms-and-distribution.md#go-to-build)'s question about
storing credentials has a designed answer, and still needs a demonstrated one.

**The portal is not a credential store.**
[It returns one secret per application](https://github.com/flatpak/xdg-desktop-portal/blob/9c77482c56ae02e64b7838c2b21432b7275f9b82/data/org.freedesktop.portal.Secret.xml),
"used for encrypting confidential data inside the sandbox", and stores nothing else. Refresh tokens and passwords
would then sit in a file Sift writes, which NFR-23 forbids however well the file is encrypted. It would weaken
FR-4 too. Removing one account would delete a record from a file while the key that opens every old copy of that
file lived on, and that is the shape [the key lifecycle](../storage/encryption.md#key-lifecycle) already refuses
for account keys. On GNOME the portal keeps its one secret
[in the same keyring](https://gitlab.gnome.org/GNOME/gnome-keyring/-/blob/a353b46ae578590201ae0681170142adc7763d86/daemon/dbus/gkd-secret-portal.c),
so it does not avoid depending on one either.

**A client library must not make this choice.** At least one maintained library switches to the portal and a file
of its own whenever it finds itself in a sandbox, without being asked. Whatever Sift links speaks to the Secret
Service only, and its file storage is absent from the build, not merely unused.

### What an item carries

[The specification](https://specifications.freedesktop.org/secret-service/latest/) says attributes are not secret
and are probably stored unencrypted. So an item is found by three: Sift's application identifier, the account's
own identity under [D-89](../mail/accounts.md) or the reserved installation identity, and the kind. **No address,
user name or server appears in an attribute or in the label** a person sees in their keyring application. The
kinds are the ones macOS has:

| Kept under | Kinds |
|---|---|
| An account | the access and refresh tokens; the superseded pair D-88 keeps; the password; the database key; the retiring database key |
| The installation | its secret and, during a rotation, the retiring one, in the same two database-key kinds; the image proxy's login |

The macOS attributes in [platform baseline](../product/platform-baseline.md#credential-storage-attributes) have no
exact counterpart:

| On macOS | On Linux |
|---|---|
| An access group: only Sift's signature opens the item | **Nothing.** While the keyring is unlocked, any program that can reach the service can read any item. The attributes find an item and protect nothing |
| Available after first unlock | The keyring's own state. It can also be locked again at any time, which that macOS class rules out, so [the mid-session rule](#when-the-credential-store-goes-away-mid-session) is the ordinary case here |
| Never synchronizable | No such attribute exists. Sift asks for no synchronization, and cannot stop a person or a keyring that copies its file elsewhere |
| Not device-only | Holds: a keyring moved with the home directory still opens |

**New items go in the person's default collection**, and never in one the service holds only until logout: a
database key kept there would leave every database unreadable the next day. An item that already exists is
replaced where it is, so changing the default does not leave two.

### A locked item exists

**A read answers *not there* only when the service was searched and the default collection is unlocked.** A match
that is locked, a locked default collection, a service that does not answer and a prompt that was dismissed are
all *unavailable*. The difference is not cosmetic. An account key that reads as absent is minted afresh and
written, so one locked keyring reported as empty would replace the keys to every database Sift holds.

### Locked, or missing, when Sift starts

A login normally unlocks the keyring, but a login without a typed password — automatic, or by fingerprint — may
not, and
[D-119](../architecture/process-model.md#d-119-on-linux-settings-holds-the-choice-and-sift-cannot-read-it-back)
can start Sift before the person has done anything.

- **Sift asks for nothing at a launch.** It reads the lock state, which needs no prompt. If the keyring is locked,
  every account enters *storage unavailable*, and [D-144](../architecture/ui-shell.md)'s status line and one
  notification say so. A password prompt that appears with no window and nobody asking is one people learn to
  type into, so it is never raised that way.
- **Pressing the notification opens the window, which says the keyring is locked and offers to unlock it.** That
  action raises the keyring's own prompt. Sift never sees the password. Dismissing it changes nothing, and Sift
  does not ask again until the person does.
- **It recovers without polling.** The service announces a change of lock state, and the bus announces a service
  that appears. Each announcement is worth one attempt, and so is the person's own retry. Nothing runs on a timer.
- **With no Secret Service in the session, Sift says that instead**: this desktop provides no keyring, so accounts
  cannot be opened or added. There is nothing to unlock and no fallback to offer. The supported desktop has one,
  so this is a desktop [D-142](../product/platform-baseline.md) does not support, or a broken session.

**Adding an account checks first.** If the store cannot be written, Sift says so before a browser opens or a
password is typed, for the reason [D-36](#d-36--authorization-returns-through-a-uri-scheme-not-a-socket) checks
its scheme first. If the keyring is locked, this is a gesture that may raise the prompt. If the person has no
default collection at all, which automatic login can leave, it is also the one gesture that may ask the service to
create one, again through the service's own prompt.

### Erasure

FR-4 is met by the same enumeration, with three differences the service forces:

- **Every match is deleted, in every collection.** Unlike macOS, the service allows two items with the same
  attributes.
- **Removal then searches again for the account's identity, of any kind, and succeeds only if nothing is found,
  locked or not.** That search is what a test asserts.
- **A locked keyring refuses the removal.** A locked item cannot be deleted. Removing an account is a gesture, so
  it may raise the prompt; if that is dismissed,
  [D-147](#d-147--a-refused-removal-leaves-the-account-listed-and-the-keys-go-last) says what the person sees.

A backup of the keyring made before the removal still holds the item, as a backup of a macOS keychain does.

### What it costs

- **Sift's permission reaches every secret in the person's keyring, not only its own.** The service has no
  narrower grant. Code running as Sift could read them all, where on macOS it could reach only Sift's. The
  permission also belongs to the whole Flatpak, so what keeps the body view's process away from the bus is the
  engine's own sandbox, which [D-140](../rendering/webview-isolation.md) says needs its own check inside Flatpak.
- **Another program of the same user can read Sift's items while the keyring is unlocked**, which is a weaker
  boundary than the one the [threat model](threat-model.md) describes on macOS.
- **Uninstalling the Flatpak leaves the items behind.** Removing each account first erases its own. The
  installation's own items stay until the person deletes them in their keyring application.
- **The keyring's protection is the desktop's.** A person who gave their keyring an empty password has chosen a
  store that is not encrypted, and Sift cannot tell.
- **Flathub may object to the permission.**
  [Its linter](https://github.com/flathub-infra/flatpak-builder-lint/blob/618d508dc3e7c1bd8dc0cbdb70138515125677b5/flatpak_builder_lint/checks/finish_args.py)
  has no rule against it and names the correct spelling. Whether a reviewer does was not established.

**Contestable because:** the portal needs no permission, cannot expose another application's secrets, and leaves
its file inside the application's own data, where an uninstall can delete it. On isolation it is the better
design. It loses because it makes Sift the keeper of the credentials, which is the one thing NFR-23 exists to
prevent. If the portal gains storage of its own, or Flathub refuses the permission, this decision reopens, and
relaxing NFR-23 would be the owner's to decide.

## D-147 — A refused removal leaves the account listed, and the keys go last

**Chosen:** an account's sign-in is erased first and its database keys last. Between the two, the registry
records that the account is being removed. If the credential store or the registry refuses at any point, the
account goes back in the list and Sift says the removal did not finish. It never reports an erasure it could
not make, on any platform.

**What a refusal leaves depends on which side of that record it falls.** Before it, the keys and the mail are
untouched: the account may have to sign in again, it is otherwise as it was, and nothing more happens to it
unless the person asks. After it, a key may already be gone, so the next launch finishes the removal before it
opens the account. If the store refuses there too, Sift erases the account's files, keeps the account listed
with nothing in it, and tries again at the launch after that.

**Why the record exists.** An account whose key is gone and whose files are not cannot be opened, and a launch
refuses an installation holding a file it cannot open. Without the record, a refusal or a crash part-way
through removing one account would cost the person every account they have.

**While it is being removed, an account is out of the list but its name is not free**, and work already out for
it still has somewhere to return to. A request that comes back gives up the account, and an answer to a sent
change is still recorded, so an account that goes back in the list is neither busy for ever nor unsure what it
sent. What its provider was found to support is written down only once it is listed again.

**A token pair granted once the erasure has begun is held in memory, and stored only if the account comes
back.** Storing it at once could leave it in the credential store after the account has gone. Discarding it at
once could lock out an account whose removal was then refused, because a provider that rotates refresh tokens
has already retired the one it replaces. A pair kept because the credential store had refused it is treated the
same way: it goes with the account, or comes back with it.

**What it costs.** A person who changes their mind after the record is made cannot keep the account. Revocation
reads the grant before the sign-in is erased, so a removal that finishes on a later attempt may have no grant
left to revoke.

**Rejected:** deleting the keys first, which makes the mail unreadable soonest but turns a refusal into the
loss above; keeping the account in the list throughout, which lets a person triage mail that is being erased;
and finishing every refused removal at the next launch, which would erase an account nothing had yet touched
after telling the person it was not removed.

## NFR-23 — Storage boundary

**Credentials MUST exist only in the OS credential store — never in a database, never in logs, never in
crash dumps.**

The reason is mundane and decisive: databases get backed up, synced between machines, copied for
debugging, and attached to bug reports. A credential in the database travels with all of that. See
[encryption](../storage/encryption.md).

Credential access MUST be brokered in one place, so that "which code can read a token" has a single,
reviewable answer. That broker sits in the core; no shell code reaches it.

Crash reports are scrubbed and opt-in — see [privacy](privacy.md).

## The Gmail verification blocker

**This is a business-level blocker, not a technical one, and it is the top risk in the entire project.**
It is now an *answered* one: the requirements, the cost and the timeline below are what the
[roadmap](../product/roadmap.md)'s P0 spike asked for, and the decision they feed is recorded at the end of
this section. The spike passed by becoming answerable, not by being granted.

Gmail access — both API and IMAP-over-OAuth — requires **restricted** scopes. The one scope Sift requests
([Gmail](../mail/providers/gmail.md)) is on the provider's restricted list, as is every scope that reads
message content. Restricted scopes require the provider's verification process. Without it, users see an
unverified-application warning and the client is capped at a small number of users. Every serious
third-party Gmail client has had to solve this.

The P0 gate required this answered before the adapter was written. The adapter was written first, under
an approved plan that builds all four adapters; this section records that the code was never the thing
blocking Gmail, and that what blocks it is the decision below.

### What verification requires

Everything here is the provider's published policy as read in September 2026. It is the provider's to
change, and the section is re-read against the provider's pages before an application is filed.

- **Brand verification first.** A verified home-page domain owned by the applicant, an application home
  page on it, and a privacy policy on the same domain that discloses how Google user data is accessed,
  used, stored and shared. Sift's [privacy](privacy.md) position — no server, no telemetry, no endpoint —
  makes that policy short, but it still has to exist and be hosted.
- **A permitted application type.** Restricted Gmail scopes are granted only to application types the
  provider's user-data policy permits, and a mail client whose user reads their own mail is the central
  one. The application states the type and the user-facing feature each scope serves.
- **Least privilege, argued per scope.** Each requested scope is justified as the narrowest that delivers
  the feature. D-88's one-scope set is that argument, and it is settled before filing, because
  verification is what makes it permanent.
- **A demonstration video** showing a user initiating and granting consent, and then the use of the
  granted scope in the product, in detail.
- **Compliance with the provider's limited-use terms**: no transfer of user data except to deliver the
  user-facing feature, no advertising use, no human reading of mail. Sift's architecture satisfies these
  by construction rather than by policy, because no data leaves the device except to the provider it came
  from.
- **A security assessment — conditionally.** The provider requires one of every application that "has the
  ability to access data from or through a third-party server". Sift has no server: mail travels between
  the device and the provider and nowhere else, and [D-111](../rendering/content-blocking.md)
  removed the last Sift-operated endpoint. On the policy's own wording the assessment does not apply. The
  provider, not Sift, makes that determination during review, so the budget below prices both branches
  rather than assuming the favourable one.
- **Annual reverification.** Access to a verified restricted scope is kept only by reverifying at least
  every twelve months — and, where an assessment applied, by repeating it on the same cycle.

### What it costs

Every figure is a hypothesis in the sense [the specification's conventions](../README.md) use the word: observed list prices, not
quotes obtained.

| Branch | First year | Every year after |
|---|---|---|
| **No assessment** (the no-server reading holds) | A registered domain, its hosting, and the time to write the privacy policy and record the video. No fee is paid to the provider | The domain, and the reverification's time |
| **Lab-verified assessment** (the provider's middle tier: a scan the applicant runs, validated by an authorised lab) | Of the order of US$500–2,000 at the provider's preferred lab; other authorised labs list higher | The same, because the assessment repeats |
| **Lab-conducted assessment** (the top tier: a penetration test run by the lab) | Of the order of US$4,500–8,000 or more | The same |

**Sift does not choose the row.** The provider decides during review both whether an assessment applies
and, if one does, which tier it assigns; the applicant cannot elect the cheaper tier. Every row is
therefore a branch the budget must be able to absorb, and the top tier is its ceiling.

The historical figure that made this "expensive" — tens of thousands a year for a bespoke audit — predates
the provider's standardised assessment framework and is not the current price. The residual cost that no
branch avoids is **engineering time**: a reviewer's questions, a re-recorded video, and a reverification
every year for as long as Gmail is supported.

### How long it takes

| Step | Stated duration |
|---|---|
| Brand verification | A few business days |
| Restricted-scope review | "Several weeks", in the provider's words |
| Assessment, where it applies | One to four weeks at the middle tier; two to six at the top |

End to end, a first application is planned at **one to three months**, most of it waiting on review
rounds. Filing is the critical path, not engineering, so the application is filed well ahead of the
release that depends on it.

### What an unverified client can do meanwhile

An unverified client is not blocked; it is **capped and warned**. Two publishing states exist, and they
fail differently:

- **Testing.** Only accounts on an explicit test-user list, up to one hundred, can grant consent, and
  every grant's refresh token **expires after seven days**. Under D-88 that expiry is a well-formed denial,
  so the account correctly enters the [needs-authentication](../runtime/failure-model.md) state weekly —
  expected behaviour on this state, not a defect.
- **Production, unverified.** Any account can consent through the unverified-application warning, up to
  one hundred new users over the project's lifetime, and refresh tokens do not carry the seven-day expiry.

### The escape hatches, read against D-33

The escape hatches each reshape the product rather than merely delaying it, and each one collides with a
decision made elsewhere. Reading them against that decision is what turns this from a list of options into
a single question.

**Requiring each user to supply their own OAuth client identifier is not a first run the non-technical
user completes.** [D-33](../product/platforms-and-distribution.md) names the App Store as where "everyone
else" looks — the non-technical half, explicitly — and that audience does not create a cloud project and
paste a client identifier. D-33 as amended defers the App Store, so every channel that ships today could
carry this hatch; what it cannot do is reach the audience the App Store is deferred *for*, so it remains a
hatch for the technical user rather than an answer.

**Restricting Gmail support to organizational tenants** gives up the consumer Gmail user, who is the
largest single population this product could serve.

What is left is not an engineering choice between three options. It is: **fund verification, or ship a
client whose largest provider is capped at a hundred users.** That is a budget question rather than a
design one, and the figures above make it an answerable one.

### The decision

**Release candidate: unverified, on test users.** The release candidate — the build that exists for its
own maintainer's QA — uses Sift's own client in the testing state, with the QA accounts on its test-user
list. The weekly re-consent above is accepted as the cost; none of the hundred-user cap is reached. No
application is filed and nothing is paid.

**General availability: the assessment decision is deferred to it.** Before a build is offered to users
who are not on a test-user list, verification is filed, and the budget is the whole table above: nothing
paid to the provider if it accepts the no-server reading, and otherwise whichever tier it assigns — of the
order of US$500–2,000 a year at the middle tier, and US$4,500–8,000 or more a year at the top. The
top-tier figure is the one the general-availability budget must be able to carry, because the provider,
not Sift, selects the tier. Because the
application takes one to three months, the filing date is set from the intended release date rather than
after it.

Tracked in [open questions](../open-questions.md) as R-1, now answered by this section.
