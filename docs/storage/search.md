# Search

**Owns:** D-5, D-79, D-80, D-81, D-130, FR-19, FR-20, FR-21, FR-44, NFR-5.

## D-5 — Local full-text search via the embedded database's FTS extension

**Chosen:** the embedded database's built-in full-text index, with diacritic-insensitive Unicode
tokenization, plus a trigram index if substring matching proves necessary.
**Rejected:** a dedicated embedded search engine.

**Why.** A second index is a second consistency problem and a second memory budget, in a process whose
primary requirement is idle footprint. Keeping the index inside the same transactional store as the
messages means it cannot drift from them, which removes an entire class of "search says it exists but it
doesn't" bug.

**What it costs.** Weaker ranking, and clumsier phrase and wildcard handling.

**Contestable because:** ranking quality is the product here — a search that returns the right message
fourth is a worse product than one that returns it first. Revisit **only on measured ranking failure**
against the [relevance corpus](../product/reference-environment.md), not on preference — and note that
this condition could not fire until that corpus was named, because neither the scale nor the fidelity
corpus can measure whether the right message came back first.

## FR-19 — Local search

Full-text search across cached mail, incremental as the user types, with sub-second results.

**Search is scoped to every account by default**, narrowable to one account or one folder. This is the
scope NFR-5 already assumes without saying so: its 500,000 messages are the whole
[scale corpus](../product/reference-environment.md) across five accounts, not one account's share of it,
so the target is a statement about the merged case — five separate indexes, each behind
[D-42](encryption.md)'s page-decryption layer, merged in the
[presentation layer](../architecture/presentation-layer.md) on every keystroke.

Stating the default matters because the number means different things at different scopes, and a
per-folder default would let NFR-5 be met by a build that never does the hard thing. It also matters for
the product: a user searching for a message rarely knows which account it arrived in, which is the same
observation [D-4](../architecture/presentation-layer.md) makes about the unified inbox.

**No keystroke's search is made on the shell's loop** (#464). It is asked for, made in steps on a lane of
its own, and given up when the next key asks for another
([D-158](../architecture/view-protocol.md#d-158--a-search-is-asked-and-the-latest-one-wins)). A slow search
then delays its own results and not the typing.

## D-80 — The index stores its own copy of the text it indexes

**Chosen:** the full-text index is **content-storing**: it holds its own copy of the text it indexes and
does not reference a row or a blob for it.
**Rejected:** an index over an external content table; a contentless index that stores only postings.

**Why the alternatives are not merely cheaper.** [Cache and blobs](cache-and-blobs.md) states that *"a
body evicted for space leaves its indexed text in place, which is what keeps a message findable after its
body is gone"*. Taken with eviction, that means **after a body is evicted the index is the only copy of
that text on the machine**. An external-content or contentless index would at that moment be pointing at
content that no longer exists, and three things break at once:

- **Reindexing becomes impossible.** [D-32](data-model.md) explicitly rejects *"dropping and rebuilding
  derived state on schema change"* and NFR-18 forbids requiring a resynchronization, so a tokenizer
  change, an index-format change, or the [D-44](data-model.md) normalization change that document calls
  *"a reindex of one column"* would have no source to reindex from.
- **Snippets and highlighting lose their source**, in a search feature whose result rows are the product.
- **The index silently degrades**, because an entry whose content is gone is not an error anywhere — it
  is a match that cannot be shown.

Content-storing makes the index self-sufficient: it is both the search structure and the retained text,
so anything that can be recomputed from text can be recomputed from it.

**What it costs, and why the cost is smaller than it looks.** Body text is stored twice while the body is
cached. But the two live under different budgets on purpose — bodies under
[NFR-14](cache-and-blobs.md)'s cache budget, the index under
[NFR-52](cache-and-blobs.md)'s envelope budget — and NFR-14's is the one that evicts first and hardest.
The duplication therefore exists only while the body is hot, which is exactly when the extra copy is
least likely to be the thing that pushes disk over.

**Contestable because:** it is the most expensive of the three options in the dimension the design is
most sensitive to, and NFR-52's budget has to absorb it. If that budget turns out to be dominated by
stored text rather than by postings and envelopes, the retreat is not an external-content index — that
one is foreclosed by the argument above — but indexing less body text per message, which is a smaller
promise rather than a broken one.

## D-81 — What enters the index, when, and how it is tokenized

**Chosen:** envelope fields are indexed at ingest and body text at first fetch, from the **extracted
text** of the selected part rather than from its markup. Tokenization is Unicode word segmentation with
diacritic folding over a normalization form fixed to match [NFR-54](../architecture/presentation-layer.md),
and a trigram index covers scripts that word segmentation cannot segment.
**Rejected:** indexing raw markup; indexing at ingest only; leaving the trigram index conditional.

**When each field enters, and why the split is forced.** [D-53](../mail/sync-engine.md)'s backfill
deliberately does not fetch bodies — *"a backfill that fetches body text for half a million messages to
fill one column is a different product"* — so at ingest there is no body text to index and there will not
be one until the user opens the message. Subject, sender and recipients arrive with the envelope and are
indexed then; body text is indexed when a body is first fetched, and re-indexed if the body is fetched
again after eviction.

**This is what [D-73](cache-and-blobs.md)'s best-effort offline model looks like in search**, and it
should be read together with it: local search covers every message's envelope and only the bodies the
user has read. FR-21's server-side fallback is therefore not a tail in the usual sense — it is how a
query reaches the body text of mail nobody has opened — and the provenance labelling FR-21 requires is
what makes that visible rather than mysterious.

**Why extracted text rather than markup.** Indexing raw HTML indexes class names, inline styles, tracking
URLs and base64 fragments, all of which are attacker-chosen and none of which any user searches for. It
would let a sender inflate their own relevance, pad the index, and match queries about words they never
displayed. The text is taken **after sanitization**, from the tree the pipeline already produced, so what
is searchable is what was renderable — which is also the only definition a user can predict.

Attachment filenames are indexed, because users look for mail by them. Folder and tag names are not:
FR-20's operators address those directly, and indexing them as free text would make every message in a
folder match its name.

**The tokenizer, and the cliff D-5 left in it.** D-5 specifies *"diacritic-insensitive Unicode
tokenization, plus a trigram index if substring matching proves necessary"*. Word segmentation is
correct for space-delimited scripts and returns nothing usable for Chinese, Japanese or Thai, where words
are not delimited — so for those scripts the conditional clause is not an enhancement, it is the
difference between search working and search returning nothing. **The trigram index is therefore required
rather than conditional**, and it is scoped to text in the scripts that need it so that its cost is not
paid by every message.

**The normalization form is fixed and MUST be the same one NFR-54 applies.** If the index normalizes
differently from the layer that produces display text, a user can search for exactly the string they are
looking at and not find it — the two forms are visually identical and compare unequal. This is one
setting agreeing across two documents, and it fails invisibly if it does not.

**The reading of text is versioned, and a change to it rebuilds the index from its own text.** The index
keeps the tokens each entry produced when it was written and reads every query with the running build,
so a change to segmentation, folding, the trigram scripts or the normalization form would leave every
existing entry matched one way and every query read another — the silent degradation D-80 names. The
tokenizer therefore carries a version, bumped with any change to its output and held to that output by
test, and each account's store records the version its index was built with. An account whose record is
behind the running build is rebuilt from the text the index stores, which is D-80's reason for storing
it: on the scheduler's next fire for that account, off the shell's loop, with no resynchronization
(NFR-18) and nothing derived dropped (D-32). Until the rebuild finishes, a search that asks that
account's index for text says the index is being rebuilt rather than returning a quietly partial answer.

**Amended (#339): the rebuild runs in bounded steps, into a second index swapped in whole.** Its length
grows with the account's text, and the application is held across every store call, so a rebuild done in
one piece would stall every shell action for as long as it lasted. Each step re-reads at most
[L-44](../limits.md) entries and is its own hold, so a shell action waits for one step rather than the
rebuild, and a reader waiting on a body is served between steps. The live index cannot be rewritten
piecewise, because the engine removes an entry's old tokens by re-reading its text with the running
reading and so removes the wrong ones; the steps therefore fill a second index from the live one's
stored text in entry order, and the step that copies the last entry swaps it in, in the same transaction
that records the running version. Writes made meanwhile — an arrival, an envelope update, a deletion, a
body written at first fetch — are carried into the entries the rebuild has already passed, and the rest
are read when it reaches them. The second index and how far it has reached are in the store, so a
rebuild resumes across a quit, and one begun for a reading that is no longer the running one is begun
again. The live index answers every query until the swap, with the rebuilding caveat above.

**Amended (#495): the index a rebuild replaces is discarded in steps as well.** The engine drops an index
by reading all of it, so the step that swapped the new one in and dropped the old was the longest of the
rebuild, and grew with the account. The swap now only renames the old index out of the way. The steps after
it, each its own hold and transaction as before, delete at most L-44 of its rows at a time, and the last
removes it. A second index begun for another reading is discarded the same way, before the rebuild begins
again. What that has to keep:

- **Searches read the new index from the swap on.** Nothing asks the old one a question again, so the
  caveat ends at the swap and not at the last step.
- **The rebuild is owed until nothing is left.** What remains is in the store, so a discard that a quit, a
  crash or a full disk stopped goes on at the scheduler's next fire for the account. An index small enough
  for one step goes with the swap, so an empty account is finished by the step that creates its index.
- **A deleted message's text goes with the rest.** A message deleted while the old index is being
  discarded leaves the new one at once, and its text in the old one until the discard reaches it.
- **There are never more than two indexes.** A discard is finished before another rebuild begins, so the
  most room a rebuild takes is what it was: the index held twice. The account's envelope budget is not
  acted on until the discard is done, for the same reason as before.

**Which step was the long one, measured.** Each part of a step was timed on the reference rig over a sealed
account of 100,000 messages with every body indexed, declared as builds before #380 declared it. The old
and new builds ran in turn, with the machine doing other work at a load average of 7 to 34. Dropping the old
index took 1.8 seconds at the median of eight runs, from 1.7 to 3.6. With the discard in steps, over nine
runs, the whole step that swaps took 12 to 25 ms, the median discarding step about 3 ms and the longest 41,
and the rebuild as a whole took as long as before, about three quarters of a minute to a little over a
minute. An earlier run, not among the nine and made at a load average above 100, had a discarding step of
56 ms, most of it a wait for the disk, and a swapping step of 28.

What is left is the copying. The longest step of a run was 0.26 seconds at the median of five runs. It is
the entries themselves, the engine's merges of the index being filled, the commit and the checkpoint, in
like amounts. The most any step wrote was 1,401 pages against a mean of about 740, part-way through the
rebuild and not at its end, so the merges come and go rather than growing, and their settings were left
alone. The checkpoint waits for the disk, and once kept a step for over a second. No step size bounds that,
and any write of the store can meet it. **Rejected:** discarding in larger steps, which saved about two
seconds of the whole and held the application for longer at a time; and halving L-44, for the reason
[its row](../limits.md) gives. Every figure is a hypothesis under the
[reference environment](../product/reference-environment.md).

**Amended (#380): the index keeps prefix lists of one and two characters, and received order is kept
with each message's index entry in it.** #350 rejected the prefix lists: counted in sealed blocks, they
halved the one- and two-character keystrokes and left the 95th percentile almost where it was. It named
what would reopen that, a reading on the reference environment in which short prefixes breach NFR-5 on
their own, and #380 was that reading. The time was not in the blocks. It was in the engine merging every
word a prefix could begin, once for each field D-79 credits, and then in naming every match so that the
walk of D-55's order could recognise it. Four things were changed, and none of them moves a result:

- **One reading of the index answers for every term and every field.** An entry says which fields the
  term is in, so D-79's credit is read with the match and not asked for again. A message that lacks any
  term of the query is passed over inside the index.
- **A one- or two-character prefix has a list of its own.** Longer prefixes still merge, over far fewer
  words.
- **The walk knows a match as it passes it.** Received order is held a second time with each message's
  index entry beside it, kept by the store in the transaction of whatever changed the message, so a match
  is named only when the walk reaches it.
- **Few messages named by an operator are asked for one at a time**, where the heaviest matches they
  leave would not fill a page. Knowing that those are all there are otherwise means walking to the end of
  the mailbox.

What the index is declared with is fixed when it is created, so an account an earlier build wrote is
declared again by the stepped rebuild above, which enters its received order in the same steps. Opening
the account waits for none of it. Until the rebuild finishes, a search of that account reads the old way
and returns the same results in the same order, more slowly, so it does not say the index is being
rebuilt: that caveat is about matches that may be missing, and none is.

**What it costs.** The account files grow by about a fifth, inside the envelope and index budget
([L-20](../limits.md)), so an account at its budget keeps fewer envelopes. The index stops keeping each
field's length, which only the engine's own scoring reads, and that pays back a little of it. Each write
of a message keeps two more structures current. An account that is declared again also keeps the space of
its old index inside its file, unused, until new mail fills it; L-20 counts what is used. **Rejected:**
remembering one keystroke's matches for the next, a cache with its own budget and its own way of being
wrong when mail arrives between the two; searching the accounts side by side, which holds several
processors at once for the same work, on every key; a larger page cache (L-42), because reading and
decrypting pages was about a tenth of the time.

Declaring all five accounts of the scale corpus again took 68 seconds on the reference rig, in steps whose
median was about 7 ms and whose longest was 244 ms. With every body of 100,000 messages indexed, timed in
turn under both declarations, a rebuild takes about a quarter longer than it did, and its longest step is
usually longer too: 1.8 seconds at the median of seven runs, against 1.0 of six under the earlier one,
each ranging from 0.2 to about 2. Those runs dropped the old index whole in the last step, which #495 found
to be the long one and divided, as above.

**Why an operator with a word read twice the word (#353).** A keystroke combining `is:unread` or `in:` with
text keeps only the matches the operator also names. Which of a match's weight tiers are looked up row by
row, and which are found by one walk of D-55's order index, was decided on each tier's size among every
match, before that narrowing. A heavy tier large enough to walk for could therefore keep only a few
hundred members, spread across the whole mailbox, and completing it walked most of the order index. That
walk was the doubling, not the narrowing threshold or how `in:` is resolved per account. The tier's size
is now decided again once it is narrowed. Counted the way #350 counted, at the full scale corpus on the
development machine, `is:unread b` fell from about 9,300 sealed blocks
to about 6,400 against 6,100 for `b` alone. `in:inbox qu` fell from about 9,200 to about 6,100 against
5,500 for `qu`, and the harness's 95th percentile fell from about 7,700 to about 6,700. What remains on
`in:inbox` is the primary account, whose 50,000-message inbox is above the narrowing threshold, so its
walk asks each member where it is filed. That threshold was placed where listing and asking cost the same
in time, and it has not been measured in blocks (#355). Every figure here is a hypothesis under the
[reference environment](../product/reference-environment.md).

**Amended (#355): the narrowing threshold is placed where listing and asking read the same blocks.** An
operator's source is listed from its own index only where it names few enough messages; above that, the
walk asks each member it passes instead. Listing reads blocks in proportion to the source, about one per
hundred messages, and asking reads about two per member passed, which a common source keeps few, so where
the two meet follows the source's size more than its share of the mailbox. They were counted at the full scale corpus on the
development machine, from a fresh launch per query, for every account's archive and the primary inbox —
sources of 17,000 to 68,000 messages — with and without listing. Listing read fewer blocks for every
source up to 57,000 messages: the primary account's `in:inbox quarterly` fell from about 2,800 to
2,400 on its own and from about 34,900 to 31,100 typed a character at a time, and `is:read in:inbox` from
about 2,100 to 1,000. At 51,000 messages, half its account, it gained a few percent. At 68,000, also half
its account, it read more on six of seven queries, about 3,300 blocks more over their typing. The two
meet near 60,000 for a source half its account; the primary archive, 57,000 messages and a third of its
account, still gained, so a smaller share moves the meeting only a little later. The threshold moved
from 20,000 to 60,000. A rule on the mailbox's size was not taken: no index gives an account's count
without reading it, and the crossover followed the source's size more than its share. Only folder
sources were counted; the unread listing is held to the same threshold because it reads only its
partial index where a folder's also reads each location row, and asking it reads each passed message's
row where asking a folder reads two index entries, so its crossover lies no earlier. What a keystroke
holds while it narrows grows with the threshold: each listing of up to 60,000 identities is a table of
about 2.2 MB, the set so far is narrowed in place beside the listing being read, and the peak is about
5.6 MB, freed when the keystroke returns. The figures are block counts, not times, and the threshold is a
hypothesis like every other.

**The ranking function is stated where it is used, not here.** Within one account the index's own scoring
orders results; across accounts D-79 above ranks on corpus-independent features, and that boundary is
where the choice of scoring function stops mattering.

**What it costs:** two index paths rather than one, a trigram index whose disk sits inside NFR-52's
budget with everything else, and a coupling to NFR-54 that must be asserted by test rather than assumed.

**Contestable because:** indexing body text only for read messages means local search quality varies with
reading habits in a way users will not predict, and the honest alternative — index bodies during
backfill — is the one D-53 refuses on cost. That refusal is the load-bearing one, and if it is ever
revisited, this decision changes with it.

## FR-20 — Structured operators

The query grammar MUST support at minimum: sender, recipient, subject, attachment presence, unread state,
location, before and after dates, and quoted phrases.

The recipient operator asks about every recipient a message visibly names — To and Cc alike — because
the mail one was copied on is as much one's own as the mail addressed to one. Both are the message's
recipient text in the local index, so a message found only through its Cc is a local result rather than
one that needs its server.

Operators are part of the contract because they are how a triage-oriented client is actually driven — and
they are how [bulk operations over search results](../mail/mutations.md) become useful rather than
dangerous.

**The grammar is visible as it is typed.** A query is never rejected — a term the parser does not
understand is searched as text — so a mistyped operator and a search that found nothing look the same
from the results alone. The presentation layer therefore lends a shell two things from the parser itself:
the operator vocabulary, with the closed value set or value shape each operator takes, so completion can
offer only what parses; and how each token of the query in the field will be read, so a token that will
be searched as text is named beside the field before the search runs. Both are identified states rather
than sentences ([D-56](../architecture/presentation-layer.md)); the shell supplies the words.

## FR-21 — Hybrid search and provenance

Local results MUST be merged with server-side search for the uncached tail, and results MUST be
**labelled by source**.

Provenance is not a nicety. The cache is bounded, so some mail is inevitably unsearchable locally. Showing
which results came from where makes "why didn't it find that" an answerable question instead of a trust
failure. What a given account can delegate to the server is a declared capability — see
[provider model](../mail/provider-model.md).

Server-side search is a network operation and is therefore subject to the active policy tier in
[network conditions](../runtime/network-conditions.md).

## D-79 — The merge ranks on comparable features, not on scores from different corpora

**Chosen:** the presentation layer orders merged results by a **relevance signal it computes itself**
from features that do not depend on any one index's corpus statistics; each index's own score is used
only to order results *within* one account. Where a query carries no relevance signal at all, the order
falls back to [D-55](../architecture/presentation-layer.md)'s list order.
**Rejected:** merging on the per-index relevance scores directly; normalizing scores across indexes;
ordering everything by received time.

**Why the obvious merge is wrong.** FR-19 above scopes search to every account by default and describes
the mechanism — *"five separate indexes … merged in the
[presentation layer](../architecture/presentation-layer.md) on every keystroke"*. A full-text relevance
score is computed against the statistics of the corpus it came from: how rare a term is *in that index*.
Five accounts are five different corpora, so the same document scores differently depending only on which
account it landed in, and a term that is rare in a small work account and common in a large personal one
produces scores that cannot be compared at all. Sorting by them looks like ranking and is closer to
sorting by account size.

Normalizing them is worse, because it looks principled. There is no shared distribution to normalize
against, and a per-index rescaling makes the top result of a three-message account outrank a genuinely
better match in a half-million-message one.

**What the layer computes instead.** Features that mean the same thing in every account: which field
matched, whether the match was a phrase or scattered terms, how many of the query's terms are present,
and recency. None of them consults corpus statistics, so all of them are comparable across accounts by
construction. The per-index score is not discarded — it is the right tool for its own scope, and it
orders results within one account where the corpus *is* shared.

**Why this is D-5's weak point being made explicit rather than repaired.** D-5 concedes that ranking
quality is where that choice is weakest and that *"a search that returns the right
message fourth is a worse product than one that returns it first"*. This decision does not fix that. It
makes sure the merge does not *add* a second, larger ranking error on top of it — and it is the thing the
[relevance corpus](../product/reference-environment.md) will actually be measuring, since that corpus is
defined over real queries against a known mailbox rather than over one account's share of it.

**Server results interleave by the same features, and are labelled.** FR-21's server-side results arrive
ranked by somebody else's algorithm and usually carry no score at all, so they cannot join a score-based
merge under any scheme. They can join a feature-based one, because the features are computed from the
message rather than from the index that found it. Provenance labelling under FR-21 stays exactly as it
is, and is what lets a user see that the ordering mixed two sources.

**The no-relevance case is not an edge case.** A query of pure structured operators — unread mail in a
folder, everything with an attachment before a date — has no terms to be relevant about, and a ranking
built from term features would order it arbitrarily. Falling back to the list order means such a query
returns the same order the folder would, which is what a user issuing it expects and is already the
order they read in.

**What it costs:** a second ranking implementation beside the index's own, which must be cheap enough to
run on every keystroke inside NFR-5's 100 ms over the merged set, and which is one more thing that can be
wrong about relevance.

**Contestable because:** a hand-built feature ranking is a worse ranker than a well-tuned corpus-aware one
within a single account, so this trades peak quality for cross-account coherence. If measurement against
the relevance corpus shows the merged ranking is materially worse than the per-account one, the honest
retreat is not to normalize scores but to reconsider [D-6](data-model.md)'s per-account databases — which
is the revisit D-6 already names, arriving from the search side.

## FR-44 — Saved searches

A search MUST be keepable under a name the user gives it, and shown in the sidebar as a **smart folder**
that lists, beside its name, how many messages it matches. A smart folder can be renamed, its query and
scope edited, moved within the smart folders' order, and removed; removing one changes nothing in any
mailbox.

**What is retained** is exactly what the user chose to keep: the query text as written, the name, and the
scope — every account, one account, or one folder of one account, the same scopes FR-19 gives a typed
search. An account is named by its identity, never its label, so a rename does not retarget the search;
and a search scoped to an account is part of that account's policy, erased with it under
[FR-4](../mail/accounts.md). Nothing else about a search is kept: not its results, not when it was run, not
what was typed before it was saved.

**Retaining it is the user's explicit act, and the one exception** to
[privacy](../security/privacy.md)'s rule that queries are not retained. The exception is drawn by the act
rather than by the query: a query the user typed and did not save is forgotten as it always was, and no
history of queries is derived from the saved ones. The saved query is installation policy, held in the
sealed registry beside the other installation-scoped decisions in
[data model](data-model.md) — encrypted at rest like them, never a credential-store item, never written to
the diagnostic log, and never sent anywhere.

**Selecting a smart folder runs its query** with FR-20's grammar, FR-21's provenance and D-79's order, and
the same scope — the search the user would have got by typing it, in the field where they can see and
change it. The grammar is applied when the search runs rather than when it was saved, so a later build
that reads an operator more fully reads a kept query more fully too. **Its server half runs only on
selection**: FR-21's delegation is something a person asked for by opening the folder, and is never run
for a count or in the background.

## D-130 — A smart folder runs on selection, and its count rides a refresh that already happens

**Chosen:** a smart folder runs its query when it is selected, and only then reaches a server. Its count is
the **local** search alone, read to at most L-43 in [limits](../limits.md), and computed on the refresh
that already redraws the folders' unread counts — which a wheel fire under
[D-25](../runtime/scheduling.md) or a gesture causes. With no window open nothing draws a sidebar, so
nothing counts.

**Amended (#460): the count is made off the shell's loop, and the last one is kept to draw from.** Under
[D-152](../architecture/view-protocol.md) a shell asks for the counts and is answered when they are made,
and what it lists meanwhile carries the count last made. One number is held for each smart folder,
replaced by the next refresh and gone when the search is edited or removed, so it is the size of the
sidebar and needs no budget. It is not the declared cache weighed below: nothing is served from it in
place of a refresh.
**Rejected:** a timer per saved search; re-evaluating every saved search on each sync whether or not
anything shows it; keeping result sets in memory, or a count in place of making it again; storing the search on the
provider as a server-side saved search or filter.

**Why no timer of its own.** Every periodic task goes through the one coalesced scheduler, and a smart
folder's count changes only when the mail under it does — which is a sync the wheel already fires, or a
gesture the user made. A count refreshed on its own schedule would be a per-search loop by another name,
and would add wakeups at idle in exact proportion to how organised a person is.

**Why not the provider's saved searches.** Not every provider has them, and none of them speaks FR-20's
grammar. Planning against them would put provider names above the
adapter layer, give the same smart folder different results by account, and send the user's kept query to
a server — a disclosure the local rule exists to avoid.

**Why the count is bounded and local.** A count is drawn for every smart folder at once, on a refresh a
person did not ask for. A server round trip per smart folder per refresh is a network cost nobody chose,
under any [policy tier](../runtime/network-conditions.md); an unbounded local count is a refresh whose cost
grows with the mailbox. Past L-43 the count says *more* rather than a number.

**What it costs:** the count covers only what the local index can answer, so a smart folder whose matches
are mostly in bodies nobody has opened (D-81 above)
shows fewer than selecting it finds; and every refresh with a sidebar drawn re-runs one bounded local
search per smart folder.

**Contestable because:** a person with many smart folders over a large mailbox pays that refresh cost on
every sync with a window open. If the reference environment shows the refresh visible, the retreat is a
count kept between refreshes as a declared cache under [memory pressure](../runtime/memory-pressure.md),
invalidated by the changes that already trigger the refresh — not a timer.

## NFR-5 — Latency

Keystroke to results under 100 ms at p95 over 500,000 messages, measured on the
[reference environment](../product/reference-environment.md) with a dedicated benchmark harness.

**The harness.** It builds the scale corpus itself, deterministically from a seed: five accounts, one
50,000-message inbox, the envelope population a first sync produces, and a stated share — a tenth, a
hypothesis — of messages whose bodies have been opened and so indexed under D-81, with a share of
subjects and bodies in scripts the index trigrams. Account files are sealed under keys drawn from the
seed, so [D-42](encryption.md)'s page decryption sits under every read, and nothing touches the
credential store or the network, so the harness runs unattended. It then types queries one character at a
time against the application's own search over every account (FR-19), in classes — single words,
several words, phrases, operator-only, operators mixed with words, one narrowed to the largest folder
(FR-20), CJK text, and words only an opened body carries — and reports p50, p95 and p99 per class and
overall. It follows the reference environment's protocol: five launches, each replaying the whole set,
with each launch's first search and each first keystroke after the L2 shed reported apart as the two
cold paths D-42 names. It fails when the overall p95, or either cold path's, exceeds 100 ms, naming the
class that breached. A run at a hundredth of the size is a per-change gate; the full size is a
continuous-tier one, which under [D-63](../build/verification.md) reports a series rather than a
verdict wherever it runs but the reference rig. A figure from any other machine is that machine's, and
says so; it neither confirms NFR-5 nor moves its number. A breach also names the keystrokes behind it, by
their median over the launches. Relevance is not measured here — that is the
[relevance corpus](../product/relevance-corpus.md)'s.

**What is timed is the search a shell gets, less the wait for its turn.** The harness runs the same steps
one after another, without letting anyone in between them. A shell's search also waits for the step in
progress when it is asked and for the turn of the loop that draws it, which the figure leaves out.

**On the reference rig a keystroke is inside the bound, and the first one of a cold launch is not, so NFR-5
is not yet met** (#380, #494). The full size ran three times, five launches each, on 29 December 2026.
The bound stands: it is a target the product misses, not one to move. The harness's machine line reads
*macos aarch64, 12 logical CPUs, Apple M3 Pro, 36 GiB, release build*, and its corpus line *5 accounts,
500000 messages, a 50000-message inbox, 10% of bodies opened, seed 22*. The first run, the slowest of the
three, in milliseconds:

| Class | Keystrokes | p50 | p95 | p99 | Max |
|---|---:|---:|---:|---:|---:|
| word | 160 | 25 | 62 | 101 | 124 |
| multi-word | 265 | 42 | 90 | 159 | 183 |
| phrase | 130 | 38 | 79 | 87 | 120 |
| operator | 245 | 9 | 104 | 140 | 144 |
| mixed | 300 | 36 | 149 | 238 | 278 |
| folder | 170 | 24 | 55 | 77 | 81 |
| cjk | 50 | 15 | 34 | 41 | 41 |
| body | 135 | 7 | 61 | 68 | 75 |
| **overall** | 1455 | 26 | **90** | 167 | 278 |
| **cold launch** | 5 | 55 | **317** | 317 | 317 |
| **after L2** | 5 | 42 | **47** | 47 | 47 |

And each run's 95th percentiles, with the load average before and after its corpus was built and replayed:

| Run | Load | Overall | Cold launch | After L2 |
|---|---|---:|---:|---:|
| first | 13 to 9 | 90 | 317 | 47 |
| second | 9 to 7 | 76 | 109 | 38 |
| third | 13 to 7 | 81 | 163 | 41 |

- **Before #380 the overall figure was 387, the cold launch 268 and after L2 293**, in the better of two runs
  on 24 December. Those ran at a lowered priority and these did not, so the two are not a fair pair. The
  fair one is the two builds run in turn over the same messages, a launch each. The overall figure was 362
  before and 61 after at a load average of about 6, and 406 and 121 beside another build. In a third pair
  the load average rose to 184 and there was nothing between them, 721 and 714: on a machine with no
  processor to spare, both wait for one. Counted in processor time, which leaves that waiting out, it was
  333 and 58. Every keystroke was answered with the same messages in the same order by both, before the index was
  declared again and after.
- **The time was the engine's merging and the naming of matches**, not the disk and not the encryption. In a
  sampled profile of the old build, 70 to 87% of a keystroke was the index's statements and 10 to 21% was
  looking up which message each match was. Reading and decrypting pages was about a tenth.
- **The cold launch is what is left, and it is most likely the disk's.** Its median launch is inside the bound
  in every run, and with five launches the 95th percentile is the slowest of them. The first keystroke
  begins with no pages in memory and reads about 3,100, half of what it did. That takes about 50
  milliseconds while the system still has the files cached, and several hundred when it does not.
- **The slowest keystrokes now combine an operator with a very common prefix.** `is:unread b` is over the
  bound at its median in all three runs, and `is:unread i` and `is:read in:archive` in two.
- **The account files are 1,034 MB, where they were 842.** That is the prefix lists and the second received
  order.

The index's memory use is a declared, budgeted cache like any other — see
[memory pressure](../runtime/memory-pressure.md). Its pages share each account's database page cache,
whose budget is L-42 in [limits](../limits.md). Its use of **disk** is bounded by NFR-52 in
[cache and blobs](cache-and-blobs.md), together with the envelopes it indexes; an index entry is evicted
with its message row and never on its own, which is what preserves D-5's no-drift argument.
