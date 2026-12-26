# Dependency review notes

`deps/approved.txt` records *what* is vendored. This records *why it was allowed*, for
the crates where the third gate's questions had a non-obvious answer.

The questions, from `docs/build/workspace.md`:

1. Is it on a hostile-input path, and if so, is it a thin wrapper over unsafe parsing?
2. Does its licence clear the allowlist in `deny.toml`?
3. Does it raise the toolchain floor?
4. Does it start a thread, arm a timer, or open a socket of its own?

Questions 1 and 4 are the ones a licence checker cannot answer. Question 4 matters because
neither a thread nor a timer is visible in a diff, and NFR-11 counts wakeups while NFR-24
admits no listening socket for any purpose.

---

## `unicode-normalization`, `unicode-segmentation`

**Reached by:** NFR-54's normalizer in `sift-foundation`, which is on the hostile-input
path by construction — every string it touches is a sender-controlled display name,
subject, snippet, folder or tag name, or attachment name. The threat model notes this path
reaches native chrome and that **no sanitizer invariant sees it**, so these two get the
same scrutiny a MIME dependency would.

- **Unsafe.** `unicode-segmentation` is `#![deny(missing_docs, unsafe_code)]` with no
  `allow` sites at all. `unicode-normalization` carries the same crate-level `deny` with
  three narrowly scoped `#[allow(unsafe_code)]` sites, all in Hangul syllable composition
  and decomposition, all `char::from_u32_unchecked` on values derived arithmetically from
  the Hangul block rather than from input. That is not the shape the gate is looking for —
  a thin wrapper over an unsafe parser — and both are table-driven pure Rust.
- **Licence.** `MIT OR Apache-2.0` for both. Clears the allowlist.
- **Floor.** `unicode-segmentation` declares `rust-version = 1.85.0`, which is **exactly**
  Sift's stated floor. It does not raise it, and it is now the crate that pins it: a future
  upgrade that moves its floor moves Sift's, and that is a deliberate change rather than a
  consequence. `unicode-normalization` declares 1.36.
- **Threads, timers, sockets.** None. No `std::net`, no `std::fs`, no `std::process`, no
  `thread::spawn`.

**Why not write the normalization by hand.** The alternative is Sift owning a Unicode
table and its update cadence, in a product that cannot self-update (D-33). D-26 chose to
own the HTML tree builder precisely because no crate did what I2 needed; nothing analogous
applies here — NFC is NFC, and the correctness bar is a published standard rather than a
Sift-specific policy.

## `tinyvec`, `tinyvec_macros`

Transitive, through `unicode-normalization`.

- **Unsafe.** `#![forbid(unsafe_code)]` — being a `SmallVec` alternative that forbids
  unsafe is the crate's entire reason to exist.
- **Licence.** `Zlib OR Apache-2.0 OR MIT`. Clears the allowlist.
- **Floor.** Declares none.
- **Threads, timers, sockets.** None.

---

## `aes-gcm`, `aes`, and the RustCrypto tree beneath them

**Reached by:** `sift-crypto`'s page format. Hostile-input adjacent rather than
hostile-input facing: it decrypts bytes an attacker with filesystem write access may have
altered, and the whole point of authenticating every page is that such bytes fail rather
than parse.

- **Unsafe.** Present, in the AES round functions and in `cpufeatures`' runtime detection.
  This is the one place in the tree where that is expected rather than a finding: a cipher
  that refuses to use AES-NI is a cipher that runs an order of magnitude slower, and the
  RustCrypto AES implementation is the one the Rust ecosystem has standardised on and
  audited. `sift-crypto` is itself one of the four crates permitted unsafe, so the
  dependency does not widen the exception.
- **Licence.** `Apache-2.0 OR MIT` throughout. Clears the allowlist.
- **Floor.** None above Sift's.
- **Threads, timers, sockets.** None.

## `blake3`

**Reached by:** D-23's content address and D-43's keyed derivation, over attacker-supplied
blob bytes.

- **Built with `default-features = false, features = ["std", "pure"]`.** `pure` turns off
  the hand-written SIMD assembly, and the reason is D-23's own: BLAKE3 was chosen "to avoid
  a hardware mandate rather than for speed", and the decision states plainly that **nothing
  hashes at idle** — hashing a body is a rounding error against NFR-3's 80 ms, and hashing
  a large attachment is under 2% of its transfer time. The assembly therefore buys
  throughput the design does not need, in exchange for a C toolchain in the build and an
  unsafe SIMD path on a surface that hashes attacker-influenced bytes. **Verified
  empirically** that no C is compiled: blake3's build script runs, its `out` directory is
  empty, and no `.o` or `libblake3*` is produced anywhere in `target/`.
- **`cc` and `find-msvc-tools` still appear in the approved list.** They are in the
  resolved graph because `cargo metadata` reports the union across platforms and features;
  neither is invoked. The gate being conservative here is the right direction — it reviews
  more than ships, never less.
- **Licence.** `CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception`. Clears the
  allowlist.
- **Floor, threads, timers, sockets.** None.

## `subtle`

Transitive, through `aes-gcm` and `universal-hash` beneath the page format, and through
`rustls`. `sift-imap` names it directly.

Constant-time comparison primitives. `BSD-3-Clause`. No unsafe of consequence, no floor,
no syscalls.

**Why `sift-imap` depends on it directly.** D-148 has the client check the server's SCRAM
signature, a value derived from the password, against the one it computed. It is the one
comparison of secret bytes a Sift crate makes, and an ordinary one stops at the first
difference, which the server can time.

**Why `sift-crypto` does not.** It compares no key, secret or authentication tag of its own.
The one such comparison on its path is the page tag's, and it belongs to the cipher:
`aes-gcm` makes it with this crate, and CryptoKit makes its own on macOS.

## `zeroize`

Transitive, through `rustls`. `sift-imap` names it directly, to wipe the password, the token
and what is derived from them during a sign-in (D-148). `Apache-2.0 OR MIT`. Its unsafe is the
volatile write that is the crate's purpose. No thread, timer or socket.

---

## `rusqlite` and the SQLite tree beneath it

**Reached by:** `sift-store`. D-21 names SQLite explicitly, which is the case
`docs/build/README.md` describes as a dependency named "where the choice **is** the
decision".

- **Unsafe.** Extensive, and expected: this is the C engine's FFI, which is **one of the
  four places `docs/architecture/overview.md` permits unsafe**. It does not widen the
  exception.
- **Is it on a hostile-input path?** No, and D-21 argues this deliberately: the mitigation
  for naming a C dependency is that **the database never parses attacker-controlled bytes**.
  Everything reaching it has already been through the rendering pipeline, and what is stored
  is normalized text and Sift's own identifiers.
- **`bundled`.** The engine is compiled from vendored source rather than linked against the
  platform's. This is the same argument D-15 makes for pinning WebKitGTK under Flatpak:
  version skew in a component that owns the on-disk format is worse than owning the update
  cadence. It also means the store format is Sift's rather than moving with an OS update.
  It does compile C, unlike blake3 — unavoidable, since SQLite *is* C.
- **Licence.** `MIT` for rusqlite; SQLite itself is public domain. Clears the allowlist.
- **Floor.** None above Sift's.
- **Threads, timers, sockets.** No sockets. SQLite's own threading is configured through
  pragmas rather than by spawning; nothing here arms a timer, which is what NFR-11 counts.

---

## `html5ever`

**Reached by:** `sift-sanitize`. **The most hostile-input-facing dependency in the tree** —
every byte it parses was chosen by an unauthenticated sender with unlimited attempts.

- **Why a dependency at all, given D-26.** D-26 rejects adopting an existing
  general-purpose *sanitizer*, for a stated reason: they have no notion of rewriting every
  fetching position to an internal scheme (I2), and no CSS pipeline at all. It does **not**
  reject the tree builder — it requires one, and requires it be *spec-conformant*, because
  I8 needs the parser to implement the same algorithm the rendering engine does and NFR-40's
  dual-parser divergence test needs the same property. Writing a second conformant HTML5
  tree builder would be building the thing whose correctness is hardest to establish and
  whose bugs are exactly the mutation-XSS class I8 exists to close. The allowlist policy
  over it is Sift's own and lives in this crate.
- **Unsafe.** Present, in the string interning and tendril machinery. This is the one place
  in the tree where that deserves ongoing attention rather than a one-time answer, and it is
  the argument for NFR-40 method 4 — fuzzing seeded with the fidelity corpus — being a real
  obligation rather than a nice-to-have.
- **Licence.** `MIT OR Apache-2.0`. Clears the allowlist.
- **Floor, threads, timers, sockets.** No floor above Sift's. No network, no filesystem, no
  threads. The 0.40 line and what it brings in (`markup5ever` 0.40, `web_atoms` 0.3,
  `string_cache` 0.11, `phf` 0.14) all declare `rust-version = 1.85` and `MIT OR Apache-2.0`
  or `MIT`. `phf` 0.14 sits beside the 0.13 `cssparser` still uses; a duplicate version, not a
  new kind of dependency.

**Why the DOM is Sift's own, and not `markup5ever_rcdom`.** The tree the builder writes into
was `markup5ever_rcdom`, a crate the html5ever project publishes for its own tests and calls
unsupported — "has not been fuzzed or tested against arbitrary, malicious, or nontrivial
inputs". It pinned the sanitizer to the builder line it was cut for, and that is how a builder
panic on `<meta http-equiv="Content-Type"content="charset">` (NFR-19), fixed upstream in
0.40, stayed reachable: no rcdom for 0.40 was published. The tree-sink interface is small and
unchanged between the two lines, so the sanitizer now owns its DOM (`sift-sanitize`'s `dom`
module) and takes the builder at the version that carries its fixes. Upgrading the builder is
now a lockfile change reviewed here, not a wait on a test crate.

**A defect found in the old DOM, recorded because the new one is built not to have it.**
rcdom's `Node::drop` was iterative so a deeply nested tree did not overflow the stack, and it
achieved that by **emptying the children of every node it walked** — including nodes still
alive and referenced elsewhere. Code that reparented a subtree and then released the old
parent silently lost that subtree's contents. Sift's DOM descends only into nodes it holds the
last reference to, so a survivor keeps its children; `sanitize.rs` still takes the children
out of an unwrapped element rather than cloning them.

---

## `adblock`

**Reached by:** `sift-block`. D-10 names it: "an established Rust filter engine — the one
powering a shipping browser's native blocker" — as the authority, with rules compiled into
the web engine's own content-rule format as an independent backstop. The `content-blocking`
feature performs that conversion, so **both halves of D-10 come from one source**, which is
what makes a disagreement between them a real signal rather than two parsers differing about
syntax.

- **Licence: MPL-2.0, and it tripped the gate.** That is the gate working, and the
  resolution is recorded in `deny.toml` rather than here: the first version of the allowlist
  treated "copyleft" as a synonym for "incompatible with the store's channel", which is
  wrong for MPL. The distinction that matters is between a licence that restricts *the
  Larger Work's* terms (the GPL family, and LGPL's relinking requirement) and one that
  attaches obligations only to its own files. **This is exactly the shape Q-21 predicted** —
  a vendored crate making the channel decision — and it is worth noting that the crate in
  question is the one D-10 names, so a stricter list would have silently overruled a
  decision the specification already made.
- **Unsafe.** Present. It is a matcher over attacker-supplied URLs rather than a parser of
  attacker-supplied *structure*, which is a materially smaller surface than the HTML tree
  builder — but it is on the hostile-input path and belongs in NFR-40 method 4's fuzzing
  scope.
- **Floor, threads, timers, sockets.** No floor above Sift's. No network of its own: it
  answers questions about URLs and never fetches one, which is the property that lets the
  broker remain the only component in the core that fetches anything.
- **Size.** It is the largest single addition to the tree so far. R-12's warning is about
  what Sift *builds*; this is the other side of that ledger, and the count in
  `deps/approved.txt` is the only place it is visible.

---

## `cssparser`

**Reached by:** `sift-css`; `sift-sanitize`, whose stylesheet filter reads the sender's CSS
with it; and `sift-block`, whose hidden-image check reads an image's inline style. The same
argument D-26 makes for the HTML tree builder, applied to CSS — this is attacker-controlled
input, and the tokenizer has to be the specification's rather than a reading of it.

- **Why a dependency, given D-27.** D-27 commits to *resolving the cascade* — selector
  matching, specificity, importance, shorthand expansion, media-query evaluation,
  inheritance. **None of that is here**; it is `sift-css`, and it is the largest single
  commitment in the pipeline. What this crate supplies is CSS Syntax Level 3 tokenization,
  which is the part where hostile input is dangerous and where a hand-rolled reading would
  differ from the engine rendering the same document beside us.
- **Unsafe.** Present, in tokenizer fast paths. On the hostile-input path, and in NFR-40
  method 4's fuzzing scope alongside the HTML builder.
- **Licence.** `MPL-2.0`, admitted for the reason recorded in `deny.toml`.
- **Floor, threads, timers, sockets.** None.

---

## The toolchain floor, and the crate that moved it

`adblock` raised Sift's floor from **1.85 to 1.88**. It uses let-chains, stabilised in 1.88,
and **declares no `rust-version` of its own** — so nothing announced the change. The
per-change job that builds against the stated floor is the only reason it was caught rather
than discovered by a contributor on an older toolchain.

This is the case `docs/build/workspace.md` anticipates in one sentence: *a vendored
dependency's own floor becomes Sift's on the day it is vendored.* Two things make it worth
recording rather than just fixing:

- **The dependency was not optional.** D-10 names that engine, so declining it would have
  meant declining the decision.
- **The floor moved without a declaration.** A crate that declares its floor makes this a
  visible diff in `deps/approved.txt`; one that does not makes it a build failure somewhere
  else, later, on somebody else's machine.

The rule that a build failing on the floor is a defect rather than an invitation to raise it
still holds — it is about **Sift's own code**. When a vendored dependency genuinely needs
more, the floor moves, deliberately, with the reason written down. This is that.

**1.88 to 1.89, with `rusqlite` 0.41 (#171).** RUSTSEC-2026-0459 is fixed first in
`libsqlite3-sys` 0.39, and the first `rusqlite` built on it, 0.41, declares 1.89. This time the
floor was declared, so it showed up in the resolve rather than as a failed build. Holding the old
floor would have meant keeping an engine with a known advisory under the store, so the floor
moved instead.

The same upgrade brings `rsqlite-vfs` and `sqlite-wasm-rs` into the resolve. Both are
dependencies of `libsqlite3-sys` for wasm targets only, and neither is built for any of D-46's
targets.

`rustls` is no longer held. 0.23.47 cleared all four of its advisories; 0.23.48 deprecates
`crypto::ring::default_provider` and 0.23.49 deprecates `ClientConfig::builder`, both of which
`sift-http` called. #184 moved it to 0.23.49: the config is now built with
`builder_with_provider`, the provider passed in rather than taken from the process default, and
the one deprecated call left is `ring`'s provider itself, off macOS only, admitted below.

## The TLS stack, and the trust store D-30 requires

`rustls`, `ring`, `rustls-platform-verifier` and the platform crates under them arrived with
`sift-http`. There is no way to reach a provider without them and the questions the gate asks
have real answers here rather than shrugs.

**Hostile-input path: yes, entirely.** Everything below `sift-http` parses bytes from
somebody else's computer. That is why the HTTP layer above them is hand-written and bounded
by `docs/limits.md` rather than borrowed: a general-purpose client's limits are its own.

**Sockets and threads: one outbound connect, no threads, no timers.** `sift-http` calls
`TcpStream::connect` and nothing else touches the network stack. NFR-24 is checked by
`cargo xtask invariants` over the source, and the crate states the property in a `const fn`
so it is greppable.

**The crypto provider is the platform's — D-125.** macOS builds `aws-lc-rs`, for the hybrid
X25519MLKEM768 group a server may insist on (#333). Every other target keeps `ring`.

**Why Linux keeps `ring`.** A vendored Flatpak build has no network (D-33), and `aws-lc-sys` has not
been shown to compile in one. A C compiler is not the difference: `ring` and the bundled SQLite
already need one. From 0.23.48 `rustls` deprecates `crypto::ring::default_provider` with the note
"no support for post-quantum algorithms": `ring` has no ML-KEM. Nothing else is wrong with the
provider, and `ring` exposes no other public path to it — the signature algorithm table and the
randomness source behind it are private — so the deprecation cannot be avoided while `ring` is
kept. It is accepted there for these reasons:

- The authentication half is unaffected. Certificate and handshake signatures are verified as
  before; the post-quantum gap is confidentiality against a *future* quantum adversary that
  recorded the traffic today, not an impersonation or downgrade anyone can mount now.
- Every connection still has forward secrecy: X25519 or NIST-curve ECDHE.

`sift-http` names the provider in one function, with one body per platform, and passes it to both
the platform verifier and `ClientConfig::builder_with_provider`, so no process-default provider is
consulted. The deprecation is admitted there with `#[expect(deprecated)]` rather than `allow`, so
the lint reports it when the note is lifted. **Revisit** when `ring` gains a hybrid group, or when
the vendored build is shown to compile `aws-lc-rs` — and if either lands, D-125 changes.

**`webpki-root-certs` and `jni` appear in the resolve graph and compile into nothing Sift
ships.** They are target-conditional dependencies of the platform verifier, for Android and
wasm. The first is a **bundled root store**, which is exactly what D-30 rejects, so its
absence from the shipped targets is now a gate rather than an observation:
`cargo xtask deps` resolves the tree for each of D-46's three targets and fails if either
name appears. Verified to fire by adding `webpki-roots` and watching it.

On macOS the verifier is `security-framework` — the platform's own. On Linux it is
`rustls-native-certs`, which reads the system store. Both are D-30.

## `aws-lc-rs`, `aws-lc-sys`, and what builds them: `cmake`, `dunce`, `jobserver`

**Reached by:** `rustls` in `sift-http`, on macOS only.

- **Hostile-input path: yes, and it is C and assembly.** AWS-LC computes over a server's key shares,
  signatures and records. `rustls` still parses the TLS messages in Rust, but **C now parses three
  inputs the server chose**, each of which `ring` parses in Rust, so this is exposure macOS gains
  with the provider:
  - **Its key share**, X25519 included, alone or inside the hybrid group. `aws-lc-rs` tries the bytes
    as a DER public key in AWS-LC's `EVP_parse_public_key` before it takes them as a raw key. In
    TLS 1.3 this happens **before any certificate is seen**, so anyone who can answer the connection
    reaches it, with no trusted certificate. `rustls` narrows it by shape alone: an X25519 share must
    be 32 bytes, and a NIST-curve share must start with `0x04`, which DER parsing refuses at once.
  - **Its certificate's public key.** An RSA key is always parsed as DER. An EC or ML-DSA key is
    tried as DER before its raw form; an EC key must start as a curve point does, which DER parsing
    refuses at once. `ring` has no ML-DSA, so that key type is new as well.
  - **Its ECDSA signature**, as ASN.1.

  The last two are parsed while the handshake signature is checked, after the platform has accepted
  the certificate, so only a server the platform trusts reaches them. AWS-LC replaces `ring` in the
  macOS build rather than joining it.
- **How it is built.** `.cargo/config.toml` fixes two of `aws-lc-sys`'s choices. Its build script
  otherwise looks for an AWS-LC already on the machine, through `OPENSSL_DIR` or `pkg-config`, and
  links that in place of the source the lockfile pins; that is off. It is also held to the C
  compiler alone, so CMake is never run, though the `cmake` crate is still compiled as part of the
  build script. The bindings are the pregenerated ones, so there is no `bindgen` either.
- **Licence.** `aws-lc-sys` declares a conjunction of ISC, Apache-2.0, MIT, BSD-3-Clause and choices
  among those and MIT-0; `aws-lc-rs` is `ISC AND (Apache-2.0 OR ISC)`. `cmake` and `jobserver` are
  `MIT OR Apache-2.0`, `dunce` is `CC0-1.0 OR MIT-0 OR Apache-2.0`. All clear the allowlist.
- **Floor.** 1.71 for both AWS-LC crates, 1.65 for `cmake`, 1.85 for `jobserver`. None raises Sift's.
- **Threads, timers, sockets.** None that Sift reaches. AWS-LC carries OpenSSL's socket BIOs in its
  source; `rustls` never calls them, and every byte still goes through `sift-http`'s own
  `TcpStream`. `jobserver` and the rest run at build time only.

## `flate2` — and why the decompressed length is capped twice

`accept-encoding: gzip` is worth roughly five times on a JSON change feed, which matters
directly to FR-35 and FR-36 on a metered link. The pure-Rust backend (`miniz_oxide`) is
selected explicitly: the C one would be one more native library to build and to review on a
hostile-input path.

**A client that bounded only the transfer would have admitted a decompression bomb inside
NFR-39's ceiling.** So `sift-http` caps the decompressed output at L-13 as well as the
transferred bytes, and there is a test that builds a 4 MB bomb under 64 KB and watches the
cap refuse it.

## `sha2` and `getrandom` — PKCE, and a sign-in to an IMAP server

The S256 challenge names its hash in the parameter sent to the provider, so the algorithm is
not a choice. RustCrypto is the family `aes-gcm` already brought in under D-76, so this adds
a hash rather than a second cryptographic ecosystem. The implementation is checked against
RFC 7636's own worked example rather than against itself.

`getrandom` generates the verifier and D-36's state parameter. Where it fails, the flow
**refuses** rather than substituting anything: D-71 makes an absent security guarantee a
refusal, and a predictable verifier is a PKCE exchange that proves nothing.

`sift-imap` uses both for SCRAM-SHA-256 (D-148): the hash for the mechanism, and the
randomness for its nonce, with the same refusal. HMAC and PBKDF2 are written over the hash
there rather than vendored. Each is a few lines, and RFC 7677's printed exchange and RFC
4231's vectors check them against something other than themselves.

## `serde_json` and `base64` — the Gmail wire format

Every byte a provider returns is attacker-influenced: a subject, a display name and a snippet
are all written by whoever sent the mail. Parsed with a real parser rather than a hand-rolled
one, for the same reason D-26 chose a spec-conformant HTML tree builder.

`base64` was already in the tree under `adblock`; this is the first direct use.
