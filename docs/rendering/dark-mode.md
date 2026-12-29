# Dark mode

**Owns:** D-27, D-150, D-153, D-154, D-155, D-157, FR-31, FR-32, NFR-47.

The application shell follows the system light or dark appearance natively — free in both toolkits, no
decision needed. **Message bodies are the hard part**, and this document is about them.

## The problem has no industry-standard answer

Most HTML email hardcodes light-mode colours and ignores the system preference. Rendering it unchanged
inside a dark application is honest and ugly; transforming it is attractive and sometimes destroys logos
and inline imagery. No correct answer exists industry-wide. Sift picks a compromise deliberately and
writes it down here.

## FR-31, FR-32 — The compromise

**FR-31.** An **opt-in, default-off** dark-mode transform for message bodies, with a per-message toggle
and per-sender persistence.

Default-off because the failure mode of transforming is worse than the failure mode of not transforming: a
mangled brand header is a visible defect, while a light message in a dark window is merely unpleasant.

**Amended: the untransformed body is a light message on a light page, not on the dark window.** As first
written, "default-off" left a body's page to whatever the view sat on, and in a dark window that was the
window. Most mail sets dark text and leaves the page to the client, so a sender's dark grey landed on a
dark ground and the merely-unpleasant failure became an unreadable one. FR-31 now owns the page as well as
the transform, under the rule below.

### The canvas

**A body that declares no background of its own is shown on a light page** — white ground, black ink,
light scheme — whenever the transform did not run: not requested, or [refused](#d-150--darkening-is-refused-for-the-work-it-takes-and-the-message-is-shown-light). That is the page
most mail was written for, so it is the sender's appearance shown faithfully rather than an adaptation.
The page is stated by the pipeline's render stage, **ahead of** the sender's own styles and at no greater
weight, so a sender who did declare a page background, on `html` or on `body`,
[keeps it](#d-157--the-page-is-the-senders-as-an-ordinary-browser-would-show-it) wherever their text can be read on it.
The white is the body view's own, beneath the document. The dark page below is the exception: it
[outranks the sender's](#d-153--nothing-of-the-senders-outranks-a-colour-sift-wrote-for-the-dark-page).

Where the sender declared their own dark mode (FR-32), the page **follows the system's scheme** instead,
whether or not the reader asked for dark: the body view evaluates the sender's scheme query against the
system either way, their dark rules expect a dark page under them and their light rules a light one, and
honouring them means giving each the page it was written for.

**The page goes dark only where the reader asked for dark and the result stays legible — the contrast
rule.** When the transform runs, the page becomes the transformed equivalent of the sender's own page
([`body`'s background over `html`'s](#d-157--the-page-is-the-senders-as-an-ordinary-browser-would-show-it), and
white where they declared none), and every foreground the transform produced is checked against the
ground it actually sits on: its own background, else its nearest ancestor's, else the page. Text that
sets no colour of its own is no exception: the colour it inherits — an ancestor's, or the page's — is
checked against every background the transform rewrote beneath it, not only against the page. Each is
repaired as step 5 repairs a pair.

**A colour that shows what is beneath it is checked as what it makes there** (#474). A translucent background is
mixed over its parent's ground, and in the end over the page, so every ground that text is checked on is opaque.
Translucent text is mixed over that ground first. Where the result passes, the text keeps its translucent colour,
and where it does not, the repaired one is opaque. The mix is the engine's, in sRGB, and there is one for each
element, so it adds nothing to [L-58](../limits.md). A ground is never repaired. Text that its sender made fully
transparent stays hidden and is not checked. The check used to read a colour and leave its alpha out, so a faint
black tint under white text counted as black.

**One foreground that cannot be repaired withholds the whole adaptation**, and so does one whose colour or ground is
[a value Sift cannot name](#d-150--darkening-is-refused-for-the-work-it-takes-and-the-message-is-shown-light).
The reader is then shown the light original on the light page. It is the asymmetry above,
applied one level up: a dark page with an unreadable line on it is a defect Sift made, and the light
original is merely the message as sent. A withheld transform is surfaced, not silent, and counts against
NFR-47.

**Rejected: a dark page by default with the sender's text left alone.** It is the defect this amendment
exists to remove. **Rejected: a dark page by default with the transform applied to every message.** It
inverts FR-31's default without its opt-in, and FR-31's reason for that default stands. **Rejected:
withholding only the illegible element.** A page half-transformed around one untransformed line is the
mangled-header failure arriving in a smaller size.

**FR-32.** Where a sender declares their own dark-mode rules, **honour them and do not transform**. A
growing minority of senders do this correctly, and fighting them produces worse results than trusting them.

## Why this is tractable here

A browser extension doing this fights a live style model with script. Sift has neither: email CSS is
static, inline or in style blocks, and there is no script. The transform is therefore a **static Rust pass
over a parsed CSS tree**, which is cheaper and far more testable. It runs last in
[the pipeline](pipeline.md), after sanitization and cosmetic filtering, and is bounded by NFR-41 there.

## D-27 — Resolve the full cascade

**Chosen:** implement CSS parsing, selector matching, specificity, importance, shorthand expansion,
media-query evaluation and inheritance — a real cascade — over the parsed DOM.
**Rejected:** parsing declarations without resolving a cascade; resolving only the colour-bearing subset
of properties.

**Why.** Three consumers need computed style, not declarations, and they are not the same three people
would guess. This transform needs **inherited** colours to build step 3's colour graph at all — a
foreground colour set on a container and relied upon six levels down is the common case in email, not an
edge case. Procedural cosmetic filters in [content blocking](content-blocking.md) match on computed style
by definition. And enumerating CSS fetching positions correctly means knowing which declarations actually
apply, since a blocked background image that was overridden anyway is a false positive in the
[debug view](../runtime/observability.md).

Resolving only colour-bearing properties was the tempting middle path. It fails because specificity and
importance are properties of the cascade as a whole: to know which `color` declaration wins you must
evaluate the selectors that carry every competing declaration, at which point most of the machinery exists
regardless.

**What it costs — and this is the largest single commitment in the rendering pipeline.** A cascade is a
style system in miniature, it is the kind of component whose correctness is measured against a
specification thousands of pages long, and it runs inside NFR-41's 30 ms budget **shared with the
sanitizer and the blocker**. It is comparable in size to the sanitizer itself and should be budgeted as
such rather than as a step in this pass.

What makes it tractable at all is what makes this whole transform tractable: email CSS is static, there is
no script, and nothing recomputes. It is one resolution pass, not a live style model.

**"Nothing recomputes" holds for every input except the viewport, and that exception is not a small one.**
D-27 resolves media queries, and a media query keys on viewport width. So the declarations that apply, the
colour graph built from them, and every override this pass generates are correct at the width they were
computed at and at no other. Resizing the reader pane moves the sender's own colours underneath overrides
that did not move with them, and step 5's contrast repair was checked against the pair that no longer
holds. NFR-47's 95% gate is measured at a single width and cannot see this.

Media queries are ubiquitous in HTML email, so this is the ordinary case rather than a corner.

**Answered: the body view is pinned to a fixed layout width, and the cascade resolves at that same
width.** The width is one constant of the render rather than a property of the window. The body view
MUST lay every body out at exactly that width whatever the reader pane's size — a pane wider than it
shows the column with room around it, a narrower one scrolls it sideways — and the cascade MUST evaluate
media queries at the same value. Resizing the reader moves the column and never reflows the document, so
the sender's colours, the colour graph, and every override stay the ones computed together, and "nothing
recomputes" holds for every input without exception. Magnification that scales the rendered page without
laying it out again is compatible with this; anything that changes the layout width is not.

**A media query is true, false, or unknown** (#475). The queries mail is written with are evaluated exactly: the
media types `all`, `screen` and `print`, a least, greatest or exact width in pixels, `not`, `and`, and a list of
them. Everything else is unknown, and so is every `@supports`, because what the engine supports or was told about
the screen is not Sift's to guess. A `not` before something unknown stays unknown even where the rest is false,
because it may be a mistake and an engine takes a query with a mistake in it for false. The rules of a false query
are skipped. The rules of an unknown one are treated like those with
[a selector Sift cannot evaluate](#d-154--a-colour-that-no-readable-rule-sets-is-still-darkened). Such rules used
to be skipped or applied on a guess, and where the guess was wrong the message was dark with the sender's own text
colour on it.

It was preferred over the other two answers because it is the only one that costs nothing elsewhere.
Recomputing stages 3 through 6 on a debounced resize puts NFR-41's 30 ms budget onto an interactive drag
that no requirement bounds. Dropping media-query evaluation from the cascade weakens D-27's own argument
that a colour-only subset fails because specificity is a property of the cascade as a whole. And the pin
is already [D-50](webview-isolation.md)'s stated retreat for content height, so one mechanism serves both.

**What it costs:** a sender who designed for a narrow viewport sees their wide layout in every pane, and
a reader pane narrower than the pinned width scrolls sideways rather than reflowing. Both are the
sender's layout shown faithfully at one width rather than a broken one; a reader who wants reflow is
asking for the recompute answer and its unbounded drag cost. A narrow pane also hides the body's own
vertical scroll bar: the body view owns its vertical scrolling ([D-50](webview-isolation.md)), so that
bar sits at the pinned column's trailing edge, beyond the visible pane, until the reader scrolls
sideways to it. Wheel, trackpad, and keyboard scrolling still reach the body anywhere it is visible, and
the horizontal bar is always reachable; what is lost is a draggable vertical position indicator. A
native bar that mirrored the body's position would have to read that position, and without script
nothing public exposes it. The value of the width is a hypothesis like
every other number here, and the one property that MUST hold is that the body view and the cascade use
the same one.

**Contestable because:** if NFR-41 is missed, this is the first thing to cut, and the retreat is real —
declarations-only with inheritance approximated for a fixed property list would serve the transform
poorly, procedural filters not at all, and would be a visibly worse product rather than a slower one. A
reader who thinks the budget is unachievable should say so before the cascade is written, not after.

## D-150 — Darkening is refused for the work it takes, and the message is shown light

**Chosen:** every step the cascade and the transform take over a message is counted against one budget,
[L-58](../limits.md), from the first token of its styles to the last colour repaired. A message past it, or
past L-9, is shown whole on the light page with none of the transform applied. Selectors are filed by what an
element must have to match them, so that ordinary mail takes few of the steps.
**Rejected:** a limit on the number of selectors; a time limit; filing the selectors and no limit; the raw
source view, which is what every other parse limit leads to; applying the part of the transform that fit.

**Why.** Every selector may have to be tested against every element. L-9 bounds declarations, but one
declaration can have any number of selectors, and nothing bounded the product. A 253 KB stylesheet over 20,000
paragraphs took 41 seconds. Hostile mail was not the only kind to suffer: a 2 MB thread, each of whose 40
replies quotes its sender's stylesheet, took two minutes, and NFR-41 has 30 ms for a tenth of that.

- **Filing the selectors is what serves ordinary mail.** An element is tested only against the selectors that
  end in its own identifier, class or tag, or in none. Of those, one that could no longer win is passed over,
  and so is one that asks for a name no element above has. None of it changes what a message computes to.
- **It bounds nothing**, because a sender can write every rule for a tag that every element has. So the steps
  are counted as well.
- **A step is one look at one part of a selector for one element**, a few nanoseconds. Everything else is
  weighed against it: a token, an element's names and an attribute's value by their length, a lightness tried
  while repairing contrast.
  Two weights are for memory rather than time. A piece of a selector takes two bytes to write and over a
  hundred to hold, and a colour an element ends up with becomes a declaration that is held until the message
  is shown.
- **It is not a clock**, for [D-149](sanitizer-invariants.md)'s reason: a message that is dark on one day and
  light on the next has no explanation a reader could find.
- **It ends in the light page and not in the source.** The sanitizer has already accepted the message, and it
  is as readable as it is with dark mode off. **L-9 is amended to match.** Its place among the parse limits said
  the raw view, and the application has always shown the light page.
- **L-9 counts style attributes, as it has always said.** Only stylesheets were counted. Mail that styles
  everything in place reaches it, and is then shown light. A newsletter does at about 4 MB. Cells pasted from a
  spreadsheet are denser: with six declarations each they do at about 2 MB, which is 16,700 cells.

**A value that is certainly invalid is dropped, as the body view's engine drops it.** Mail gives old clients a
second value that nothing else accepts, such as `color:#222;color:black\9`. Every engine Sift renders with
shows the first. If the cascade let the second replace it, the element would get no override and no contrast
check, and the view would paint the sender's dark text on the dark page. So the earlier declaration stands,
whether the invalid one is in a rule, a style attribute or a shorthand, and whether or not it is `!important`.

A malformed `rgb()` or `hsl()`, such as `rgb(1,2)` or `rgba(#000,.5)`, is dropped too, where its arguments are
only plain numbers, percentages, dimensions and hex colours. Every form of those that WebKit accepted when it
was tried is one Sift can read. One with a word or a function in it is not certain, because it may be `none`,
`from` or a `calc()`, and counts as a colour Sift cannot name even where WebKit drops it today. So does one with
a number too large for Sift to hold, which WebKit accepts.

**A value that an engine may accept and Sift cannot name withholds the transform.** A `var()`, a newer colour
function, a relative colour, a system colour that varies and a function nobody has heard of are of this kind.
Sift neither drops one nor guesses at it. Where text or its ground has one, or inherits one, no contrast can be
promised for the pair, so the message is shown light under [the contrast rule](#the-canvas), like one with a
pair that cannot be repaired. A border of an unknown colour is left as it is, because no text sits on it. The
cost is that one such colour keeps a whole message light. `inherit`, `initial`, `currentColor`, the page's own
system colours and every named colour are resolved, so that ordinary mail does not pay it.

**An unknown colour given to the page itself is no reason to withhold.** The dark page states its own text and
ground colours over the sender's, so text that only inherits the page's gets a colour Sift chose. That ends
where anything between the page and the text sets the unknown colour. An `!important` on the page's own colour
changes nothing, because [the dark page outranks it](#d-153--nothing-of-the-senders-outranks-a-colour-sift-wrote-for-the-dark-page).

**What the cascade keeps is what its consumers read**, which today is the colours the transform rewrites. This
is not the colour-only subset that D-27 rejects: every selector, importance and media query is resolved whatever
a rule declares, and only the values nobody reads are let go. The procedural filters D-27 names are not built,
and add the properties they match on when they are. A value is held once however many elements it reaches,
because one can be megabytes long.

**Measured** on the [reference rig](../product/reference-environment.md) in a release build, the fastest of five
runs with other work on the machine (load average 6 to 14). *Before* is the commit before this decision. The
first four are generated in the shape of ordinary mail, and the times are of NFR-41's stages 3 through 6 with
dark mode on; the time with it off is what the sanitizer and the rest take.

| Message | Steps | Dark mode off | On, before | On |
|---|---|---|---|---|
| Newsletter, 200 KB, 3,800 elements | 0.9 million | 19 ms | 67 ms | 23 ms |
| Thread of 40 replies, 200 KB, 6,600 elements | 1.9 million | 23 ms | 1.3 s | 31 ms |
| Newsletter, 2 MB | 7.7 million | 0.19 s | 3.0 s | 0.23 s |
| Thread, 2 MB | 17 million | 0.22 s | 125 s | 0.31 s |
| `.a{color:red}` 20,000 times, 20,000 elements without the class | 12 million | 0.07 s | not run | 0.08 s |
| One rule with 100,000 selectors that match nothing, 10,000 elements | 53 million | 0.04 s | not run | 0.06 s |
| `p{color:red}` 20,000 times, 20,000 paragraphs | refused | 0.07 s | not run | 0.83 s |
| 130,000 paragraphs in a pair of colours nothing can repair | accepted, then withheld for contrast | 0.31 s | not run | 1.4 s |

So a 200 KB message is about at NFR-41's 30 ms, and most of it is the sanitizer's. These are fastest times and
not the 95th percentile NFR-41 asks for, on a machine that was not idle, so they do not show it is met. The
corpus's own messages are at most 6 KB, and take under a millisecond. The measurement program's peak memory was
0.49 GB for the message that costs the most of it, 245,000 elements with four colours each, against 0.07 GB with
no message to darken; that includes the parsed document. All but the memory was measured again once values were
read as above and an element's names were counted, at a load average of 9 to 15. The steps moved by under 2%,
and the table has the new ones. The times moved no more than the ones with dark mode off did, so they stand.

**Contestable because:** a message at the bound still takes about a second longer than it does with dark mode
off. L-58 stands eleven times above the heaviest ordinary shape measured, and lowering it trades one for the
other. The weights describe how this code works today, so changing how it matches means measuring them again.

**The body view's own work is not counted, and is kept in proportion to the message instead.** The one exception is
[a rule for a pseudo-element](#d-154--a-colour-that-no-readable-rule-sets-is-still-darkened). The overrides are
one appended stylesheet with a rule for each element, and each rule names its element by the handle the sanitizer
gave it. That handle is an `id`. It was an attribute of Sift's own, and WebKit took time in proportion to the
square of the number of rules. The figures below suggest that it files rules by `id`, and tries one that asks
for that attribute's value on every element. Only those two were measured, and its source was not read.

- **No `id` of the sender's survives**, on any element, so none can be taken for a handle. A rule of theirs that
  names a handle is dropped, so that none can be aimed at one element by it.
- **The `id` is not what makes an override win.** It outranks more of the sender's rules than the attribute did,
  but not all of them. [D-153](#d-153--nothing-of-the-senders-outranks-a-colour-sift-wrote-for-the-dark-page) is
  what settles that.
- **What it costs:** a sender's rule that asks only for the presence of an `id`, or its absence, now finds one on
  every element, where it used to find none. So does one that matches only the part every handle shares, such as
  `[id^="sift-"]`.

Measured in the body view's engine by itself, on the pipeline's own output, from handing over the document to
reading a computed style once it had loaded. Each is the middle of five runs, or of two or three for the slow
ones, at a load average of 8 to 15. The two dark pages differ in nothing but the handle.

| Message | Overrides | Not darkened | By the attribute | By the `id` |
|---|---|---|---|---|
| 5,000 paragraphs | 5,000 | 0.02 s | 0.6 s | 0.04 s |
| 20,000 paragraphs | 20,000 | 0.10 s | 11 s | 0.11 s |
| 40,000 paragraphs | 40,000 | 0.20 s | 194 s, one run | 0.24 s |
| Newsletter, 0.9 MB | 21,004 | 0.10 s | 11 s | 0.13 s |

For the larger ones the darkened page takes a fifth to a third longer than the light one. The steps in the
first table were counted again with the new handle, and did not change.

## D-153 — Nothing of the sender's outranks a colour Sift wrote for the dark page

**Chosen:** the dark page's own colours and every override are `!important` in one cascade layer, declared in
the first stylesheet of the page. Where Sift overrides an element's text or background colour, an `!important`
on that colour in the element's own `style` attribute is taken off, and its value is left.
**Rejected:** more `id`s in the override's selector; writing the override into the `style` attribute; taking
every `!important` out of the message; showing a message light wherever the sender used one.

**Why.** The contrast rule checks the colours Sift wrote. That means something only if those are the colours the
reader gets, and an `!important` of the sender's could put its own there instead: `#222222` text on the `#060606`
page, from a transform that reported it ran. A `style` attribute with `!important` is also an ordinary way for a
sender to stop a mail client recolouring their text, so this was not rare mail.

- **A layer settles it for stylesheets.** Among `!important` rules, one in a layer outranks every one outside a
  layer, whatever the selectors, and the first layer declared outranks the others. More `id`s would only
  have moved the point at which a sender's selector wins.
- **No sender can use it.** [The sanitizer](sanitizer-invariants.md#the-stylesheet-element-classified) lets no
  `@layer` through, so Sift's is the only one on the page and nothing of theirs is in it.
- **A `style` attribute outranks a layer**, so there the mark has to go, from the page's own as from any other
  element's (D-157). Written into the attribute instead, an override could not be told from the sender's own style,
  and the [debug view](../runtime/observability.md) could not show what the transform did.
- **Only a colour that Sift overrides loses its mark.** Any other `!important` may be holding the sender's layout
  against another rule of theirs. A border keeps its mark, and with it the sender's colour: no text sits on it,
  and the same declaration often sets its width and style.
- **The light page is not in the layer.** There the sender's own page is meant to win.

**What it costs.** A message with such a mark is parsed and written once more, by the sanitizer's own parser and
serializer. With 20,000 paragraphs that all have two, the pipeline took 0.20 s with dark mode on, against 0.16 s
before. A message without one costs nothing more. In the body view's engine, 20,000 darkened paragraphs took
0.15 s with the layer and 0.15 s with the same rules outside it. Those are 40,000 overrides, twice the table
above's, so the two are not to be compared. The pipeline's times are the fastest of five runs and the engine's the
middle of five, at a load average of about 10. A second set of five was noisier, and gave 0.21 s for both.

**What it does not cover** is a colour that Sift's cascade cannot read, because there would be no override to win.
[D-154](#d-154--a-colour-that-no-readable-rule-sets-is-still-darkened) sees to those.

**Contestable because:** a sender who marks a colour `!important` has asked for it by name, and this overrules
them. FR-31 is opt-in and has a toggle back to the original, and the other choice is text nobody can read.

## D-154 — A colour that no readable rule sets is still darkened

**Chosen:** the cascade reads the colour attributes the sanitizer lets through, and below them the colours the
body view's engine gives links and `mark` by itself. Where a rule sets a text or a background colour and Sift
cannot evaluate its selector, or the media query or `@supports` around it, every element it could match gets an
override.
**Rejected:** dropping the attributes in the sanitizer; showing a message light wherever it has one of these;
evaluating every pseudo-class; dropping the rules Sift cannot evaluate.

**Why.** The contrast rule can only check colours the cascade knows of. A white `bgcolor` kept its white under
text the dark page had made light, and `<font color>` kept the sender's dark text on the dark page. Mail built
from tables uses both all the time, so showing it all light would leave FR-31 with little to do, and dropping
the attributes would change how the message looks with dark mode off.

- **An attribute is a hint.** HTML gives it the weight of an author's rule with no specificity, ahead of every
  other. So it counts only where no rule and no `style` attribute sets the property.
- **It is read by HTML's rules and not by CSS's.** `fff` is `#0f0f0f` there, `chucknorris` is `#c00000`, and only
  an empty value or `transparent` gives no colour. On 3,020 values, 3,000 of them generated, Sift's reading
  matched the one in the body view's engine on macOS 26 each time. The length of a value counts towards
  [L-58](../limits.md).
- **The list of attributes and the sanitizer's allowlist are held together by a test**, so none that holds a
  colour can be admitted unread. `body`'s `bgcolor` and `text` are on it since D-157, and `body`'s `link` takes the
  place of the engine's colour for a link.
- **A link and a `mark` have colours no sender wrote.** `mark` is black on yellow. In a paragraph with a colour of
  its own, Sift had overridden the text and not the yellow, at a contrast of 2.59. Both are now the lowest rank of
  the cascade, below the attributes.
- **A link that nobody coloured keeps the engine's dark blue where that reads well.** The engine has a second
  colour for links on a dark page, `#9e9eff`. On the usual one its contrast is 8.48, and the light page's blue
  transformed has 4.59. So the check begins from the engine's, and only where that falls short, as on a ground
  that is still light, is it repaired like any other. In a paragraph with a colour of its own a link used to
  take that colour, and now looks like a link there too.

**A selector Sift cannot evaluate may still match**, and used to be taken for one that does not. The engine applied
`p:first-child{color:#222}`, no override was written, and nothing was there to check.

- **What Sift can read of the last part of such a selector narrows it.** `p.note:first-child` could match any
  `p.note`, and `:first-child` alone could match anything. Each element it could match gets an override for the
  colour the rule sets, holding what the element has without that rule. The override outranks the rule under
  [D-153](#d-153--nothing-of-the-senders-outranks-a-colour-sift-wrote-for-the-dark-page), so it no longer matters
  which elements the rule matches. The value the sender gave it is not read.
- **Links are the exception.** `:link` and `:any-link` are links, which Sift can tell, and `:visited` is nothing,
  because the body view [keeps no history](webview-isolation.md). `:root` is `html`.
- **Of a selector in doubt only over a state**, such as `:hover`, all the rest is read, and what is above the element
  narrows it too. Such a rule colours nothing until a pointer or the keyboard is on the element.
- **A pseudo-element is a part of an element**, and an override of the element does not reach it. Where a rule
  colours one, such as `::first-line` or `::marker`, Sift adds a rule that takes the sender's colours off that part
  everywhere, in the same layer. The part is then in its element's ink on its element's ground, which is a pair the
  contrast rule has checked. A selection gets the system's own two colours instead, because without them the reader
  could not see what is selected.
- **One Sift cannot name**, such as `::part(x)`, withholds the transform.
- **A rule in a group that [may or may not apply](#d-27--resolve-the-full-cascade) is treated the same way** (#475).
  It competes with no other rule, and each element its selector matches gets the override. Where the selector is
  one Sift can evaluate, all of it narrows the elements, those above the element included.
- **It is counted like the rest of the cascade.** The rules are filed as [D-150](#d-150--darkening-is-refused-for-the-work-it-takes-and-the-message-is-shown-light)
  has it, each one tried counts towards [L-58](../limits.md), and an element is done with once both its colours
  are known to be overridden.
- **A rule for a pseudo-element is counted for the body view's sake.** One is written for each name the sender
  coloured, and a list of names is cheap to write. The view's engine tries each of them on every element. So each
  name counts towards L-58, and counts again for every element. Past it the message is shown light. Ordinary mail
  colours a handful.

**What it costs:** a colour the sender meant for the first paragraph or every other row is lost on the dark page,
and those take the colours of the ones around them. Evaluating the pseudo-classes about an element's place among
its siblings would keep them, and can be added one at a time. A drop capital loses a colour of its own too.

In time it costs what the overrides it writes cost. In the body view's engine, 20,000 paragraphs under
`p{color:#222}` took 0.16 s before this decision and 0.15 s after it, with 20,000 overrides each time. Under a
`p:first-child` rule for both colours, which now has 40,000 overrides and had none, they took 0.13 s before and
0.18 s after. Each is the middle of five runs, the better of two sets, on a machine so busy (a load average above
300) that they show the size of the cost and no more.

A list of 100,000 pseudo-element names over one paragraph made a page of 9.3 MB, which took the engine 0.32 s
against 0.09 s light. It is now refused, and is the light page. At the bound, 1,000 names over 40,000 paragraphs
take 1.1 s against 0.35 s light. Each is the middle of five runs, at a load average of 15 to 30.

**Contestable because:** the engine's colours are written down here, and an engine that changed them would leave
Sift overriding with a colour made from the old ones. The text would still be readable, since the override is what
is shown and what is checked.

## D-155 — The dark page is made from `body`'s background, whatever `html` has

**Amended by [D-157](#d-157--the-page-is-the-senders-as-an-ordinary-browser-would-show-it) (#473).** The sanitizer now
keeps the page's colours, so this holds only for a message with text that would be lost on its sender's page, and for one
with no colour of the page's. Every other message has the page its sender gave it, light and dark. What follows is the
reasoning as it stood, and it is still why such a message is treated so.

**Chosen:** the dark page is made from `body`'s background over white, and text on the page is checked against that
page and repaired on it. A background that `html` has is no part of the dark page and changes nothing about the
light one, which is Sift's white on `body` as well as `html`.
**Rejected:** making the page from `html`'s background; showing a message light where only `html` has one; letting
`html` show on the light page wherever Sift works out that its text can be read there.

**Why.** Sift took text on the page to be on `html`'s own background, transformed, and gave it a page made from
white. So `html{background-color:#000}` under white text became text made from white on a page made from white, at
a contrast of 1, and the check did not notice.

- **The ground that is checked is the ground that is given.** No override is written for `html` or `body`, so the
  contrast rule takes none into account. Text on the page is checked against the page's own two colours, so it is
  legible there whatever colours the sender chose it for.
- **What only `html` has is not known to be the page.** The sanitizer takes out what a sender gave `body` in an
  attribute, a `style` or a `background` shorthand, and keeps what they gave `html` in a stylesheet. So the black
  behind a white `body` can be all that is left, as it is of
  `<style>html{background-color:#000}</style><body bgcolor="#ffffff">`. Sift cannot tell that message from one
  whose page is black, and a page made from the black would be a light one.
- **Showing such a message light was tried.** It turned dark mode off for ordinary mail with a pale grey `html`,
  which darkens well, and it left white text meant for a black `html` on Sift's white.
- **The light page does not change.** Working out whether `html` could show there was tried too, and it made
  messages harder to read that were fine on white. Where a box lies does not follow from the tree, so Sift cannot
  say what is behind each text without laying the message out.

**What it costs:** a page that its sender made dark or tinted through `html` alone gets the default dark page, and a
sender's border of `html`'s colour around a `body` of another is lost there. With dark mode off, white text meant for
a black `html` is still white on Sift's white, until the sanitizer keeps the colours a sender gave `<body>` (#473).

**Contestable because:** the page is one the sender did not choose, under text whose colours they chose for another.
The repair makes it legible, and not what they designed.

## D-157 — The page is the sender's, as an ordinary browser would show it

**Chosen:** the sanitizer keeps a `body` that has a colour, with nothing on it but its background, text and link
colours, and keeps the colour of a `background` shorthand that is for the page. The page is `body`'s background over
`html`'s over white, with dark mode off and on. **It applies only where every text that can be read without the
sender's page can be read with it, on every ground in the message.** Any other message is shown as
[D-155](#d-155--the-dark-page-is-made-from-bodys-background-whatever-html-has) has it.
**The promise:** no text that can be read without the sender's page may become unreadable because of it, whether or not
the message could be read as it was sent. What is held is the rule above, and that the page is refused where Sift cannot
tell. Sift does not control the engine that draws the message, so it cannot promise that no engine has a way round the
rule. One that is found is a defect, to be fixed. There is one accepted exception, under *White is beneath it all*.
**Rejected:** comparing the message as it was sent with what the sanitizer makes of it; working out what is behind each
text from the tree; keeping the page whatever else was lost; a list of the ways a colour can be lost; keeping the
colour of a table's rows and of a box's shorthand; a container that carries the colours; a stylesheet of Sift's that
repeats them; keeping the shorthand; keeping the sender's class names.

**Why.** The sanitizer took out what a sender gave `body` and kept the colours chosen to go with it. White text for
a black page was left on Sift's white, and `background` was dropped even where it held nothing but a colour, though
that is how most mail writes one.

- **A real `body` needs no imitation.** HTML gives the attributes of a `body` inside a page to the page's own, so the
  colours arrive where the sender put them, with the weight in the cascade they had. A container has edges, and text
  and tables overflow them onto a page of another colour.
- **Colours on `html`'s own `style` go to `body`** where that has none, because no `html` survives.
- **The colours of a visited and of an active link are refused.** One tells a sender something and the other flashes.
- **The shorthand is translated and never copied.** It
  [fetches](sanitizer-invariants.md#growing-the-allowlist-is-how-i2-regresses), so all that is
  written is the longhand with its colour and its `!important`. One that a browser would drop gives nothing. One with
  neither a colour nor an image is transparent, which it has to say, because it takes away what an earlier rule gave.
- **Only the page's shorthand is.** That is one on `body` or `html` itself, and one in a rule whose every selector is
  for them and nothing else. The page is beneath everything, so whatever it is, it covers nothing. A box is not. A
  margin can put one over text that has nothing to do with it, and that text can be read today because the box has no
  ground. Given one, it would be black on black, or gone. No rule about colours can see that, so neither a box's
  shorthand nor a table row's background colour is kept (#487).
- **White is beneath it all.** The body view is transparent, and a sender's page can be too. So the view paints its own
  opaque page under a message, and no rule of Sift's gives `html` or `body` one: on `html` it would cut the sender's
  `body` colour off at that box, and on `body` it would hide `html`'s. A shell owes this of its body view. **The accepted
  exception** is light text on a page its sender made transparent. It could be read only in a dark window, which showed
  through, and never in a light one. On the white it can be read in neither.
- **A sender with their own dark mode** has the system's page, as without this decision. Their rules for a dark system
  expect that page, and which of the two forms suits them turns on a setting that may change while the message is open.

**Two forms of the message are compared, and both are Sift's own.** The *plain* form has no page of its sender's, and is
shown on the view's white. The *kept* form has it. Sift does not keep class names, so `.note{color:#fff}` colours
nothing, and black text on a black page is what is left of a message that was white on black. A class is one way of
many to lose a colour. A list of them was tried, and each reading of it found another. Then the message as it was sent
was compared with what the sanitizer made of it, and a second review found six more. Among them were a box that a class
kept from collapsing, a colour that only a page in quirks mode shows, and an element with a ground of the engine's. All
are about what the sender's markup would have looked like. Sift's own output is what
[D-27](#d-27--resolve-the-full-cascade) can resolve, so that is all that is asked.

**Every text is asked about on every ground.** A float, a margin or a lost height puts text over a box that the tree
does not have it in, and only a layout engine knows which. So nothing is worked out about where anything is. For each
colour of text and each ground in the message, what met the contrast threshold in the plain form has to meet it in the
kept one. A text and a ground that are the same in both are as easy to read as they were.

- **A ground is what a box fills**, with its background or its border, and the page. The page is two: what is behind
  text in `body`'s box, and what is behind text that is moved out of it. A line in the colour of an element's text is
  one as well.
- **A colour under a condition or a selector that Sift does not model** is asked about as every text's, or as a ground
  that any text may be on. It is then no matter which elements it is for, or whether it applies.
- **What Sift cannot say is a no.** That covers a colour it cannot name, a rule in doubt for the page itself, a
  translucent background or border, an element that is partly transparent, a part of an element with a colour of its own,
  a selection among them, and a rule that asks for an attribute of `body`, which only one of the forms has. It covers an
  element that may be made a list's item, whose marker the engine writes, or be left with no box to paint. And it covers
  a border that `html` may have: the white of `body` hides one in the plain form, and nothing does where `body`'s colour
  is the whole page's.
- **A message with no colour of the page's**, and none that a stylesheet gives `html`, has one form. It is not compared.
- **Images are not judged.** One that is transparent, with dark shapes meant for a light page, can be hard to make out
  on the page its sender gave it, as it is in a browser.

It is not the comparison's business what the sanitizer took out. If class names were kept (#481), the same question
would be asked of the same two forms, and nothing here would change.

The plain form is sanitized from what the sender wrote, so [L-35](../limits.md) is counted afresh for it. What the kept
form costs, light and dark, is one [L-58](../limits.md) of its own. A message past it, or past L-9, has the plain form,
and what darkening that may cost is no less for it.

**A dark page is held to the same promise.** The transform makes a dark ground light and a light one dark, and repairs
each text for the box the tree has it in. So the plain form is darkened as it would be without this decision. The kept
form is darkened too, and is the one shown only where both of these hold on every ground:

- What can be read in the plain form darkened can be read in it.
- What can be read in it light can be read in it dark. Where a rule that Sift cannot evaluate gives a colour as soon as
  the message is opened, that is not known.

Otherwise the message is dark without its sender's page. Where the plain form cannot be darkened, the message is light,
on the page it has with dark mode off.

**What it costs.** Mail that colours its text by class gets nothing from this. It looks as it did. Neither does a dark
page around a light card with dark text: that text would be lost if it were on the page, and nothing in its colours says
that it stays on the card. So the page is Sift's white there. Light text on a dark page and dark text on a tinted one
are kept. A grey or a link that only just meets the threshold on white does not on a tint, and one such colour takes the
page from the whole message, as any other loss does. White text on a table's row or on a box with a shorthand is as it
was (#487).

A message with a colour of the page's is sanitized twice, and it has its cascade resolved twice more.

A newsletter of 230 KB and 5,000 elements, most with a `style` of their own, on a page with a colour, took the pipeline
22 ms light and 28 ms dark before this decision, and takes 53 ms and 67 ms now, some 17 ms of it in being
sanitized again. Without a colour on the page it takes about what it took. That is past NFR-41's 30 ms for a body of
200 KB, which this shape was already near with dark mode on. Each is the fastest of forty runs, on a machine at a load
average above 100, so NFR-41 is not judged by them. A message made to spend the whole of L-58 on its page took
1.1 s light, where it had taken 0.1 s.

**Contestable because:** asking about every ground refuses a page that most readers would have been glad of, for the sake
of a layout that few messages have. A rule that knew where text is would keep more, and would need the layout engine's
word for it.

## The pass

1. **Parse all CSS** — style blocks and inline style attributes — into a real tree. Not regular
   expressions; the whole point is operating on structure.
2. **Honour the sender first**, per FR-32. If sender dark rules exist, stop here.
3. **Build a colour graph** — resolved foreground, background, gradient stops, borders, shadows, and
   outlines per element, including inherited values.
4. **Transform in a perceptual colour space.** Invert and compress lightness along a tuned curve, clamp
   chroma to avoid neon artefacts, preserve hue. A perceptual space is chosen over the naive
   hue-saturation-lightness inversion used by browser extensions specifically because that approach
   muddies mid-tones and shifts hues.
5. **Repair contrast.** After transforming, check every text-on-background pair against the contrast
   metric NFR-47 records below, each colour as it shows over what is beneath it, and nudge lightness
   until it passes. **This step is what separates "usable" from "technically inverted".** The threshold
   is raised where the system's increased-contrast preference is set — see
   [UI shell](../architecture/ui-shell.md), which owns the rest of that request.
6. **Classify images, which is where Sift can do better than an extension.** An extension cannot reliably
   sample pixels. Sift decodes in the broker — only when a classification is needed, which is here and
   nowhere else under [D-29](content-blocking.md) — so it can compute a histogram and alpha
   coverage, classify the image — photograph, transparent logo, logo baked onto white, screenshot, pixel —
   and act accordingly: never invert photographs, consider inverting transparent logos, leave or
   light-chip logos baked onto white. The classification is keyed **by content hash** and recorded durably
   in the shared blob index, so a given image is classified once ever rather than once per shed cycle. See
   [cache and blobs](../storage/cache-and-blobs.md).
7. **Provide an escape hatch.** A one-key per-message toggle back to the original, plus per-sender
   persistence.

## NFR-47 — Contrast gate

Transform output MUST meet the contrast threshold for at least 95% of the
[fidelity corpus](../product/reference-environment.md). Failures MUST be surfaced in the
[debug view](../runtime/observability.md) rather than silently shipped.

### The gate's metric, its thresholds, and how they were derived

*Amended to record the values [D-64](../build/verification.md) registered as outstanding. The gate now
blocks.*

**Metric.** The WCAG 2 contrast ratio between a text-bearing element's resolved foreground and
background, after step 4 has transformed both and step 5 has repaired the foreground. A message **meets**
the gate when the transform ran and left no such pair below the threshold — the background being the one
the text sits on, the page's included and a translucent one mixed over what is beneath it, which is what
[the canvas](#the-canvas)'s contrast rule checks, and the gate reads it off the finished page; a
message the rule withheld fails it. The share is taken over the
messages the transform ran on: a message whose sender declared their own dark mode is outside it, because
FR-32 stops the pass before it produces anything to measure, and counting it either way would score Sift
on the sender's palette. A message whose styles were refused counts as a failure — the reader asked for
dark and was given the light original. A corpus on which the transform ran on no message leaves the gate
**unperformed**, which fails rather than passing vacuously.

**Why this metric, and why the word "perceptual" left the requirement.** As first written, NFR-47 and
step 5 asked for a *perceptual* contrast threshold and model, before any metric had been chosen; the
[requirements](../requirements.md) row already read "the contrast threshold". The WCAG 2 ratio is computed
from relative luminance — a photometric quantity weighted to the eye's response, not a perceptually
uniform one — so keeping the word beside it would have claimed a property the metric does not have. It is
chosen anyway because it is the only contrast metric with published, normative thresholds for body text,
which is what lets the gate's numbers be derived rather than chosen; the perceptual lightness-contrast
models publish no settled threshold, and adopting one now would mean picking its pass level here. The
requirement and step 5 are amended to name the recorded metric instead of a model class, and the
perceptual model stays the named way to reopen it, below. The transform itself still works in the
perceptual space of step 4; only the check against it is the ratio.

**Thresholds.** **4.5** ordinarily, and **7** where the system's increased-contrast preference is set.

**How they were derived.** Both are the body-text levels the metric's own definition publishes — the
minimum and the enhanced — so neither is a number chosen here. The alternative was to derive them from the
corpus, as the smallest ratio any corpus text pair has as its sender sent it, on the rule D-64 applies to
NFR-26: the worst thing anybody accepted. It is rejected because the population is wrong. NFR-26's pairs
are ones a person reviewed and agreed; a sender's footer is not an agreement, and low-contrast footers are
part of what step 5 exists to repair. A threshold read off senders' worst pairs would certify the defect.
The corpus's role for these two values is the gate itself — at them, at least 95% of it must pass.

**Measured.** Over the corpus as admitted when this was recorded — seven constructed messages, one per
category and two for CJK — the sender of one declared their own dark mode, the transform ran on the other
six, and all six met both thresholds. **That result discriminates nothing yet, and is recorded as such:**
none of the six resolves an element carrying both a foreground and a background, so step 5 was presented
with no pair to repair at either threshold. Elements keep no class names through sanitization, so
stylesheet rules keyed on them match nothing, and the corpus's declared backgrounds sit on the one message that honours its own dark
mode. Two constructed messages were admitted later for [the canvas](#the-canvas) — one with no colours at
all, one with dark text and no page background — and the transform met both thresholds on both; their
pairs are text on the page, which the contrast rule now checks, so they are the first corpus pairs step 5
is actually presented with. The gate gains evidence as captured messages are admitted beside the constructed ones under
[D-115](../product/reference-environment.md); a failure then is resolved by repairing the transform, not
by moving either threshold, and never in the run that failed.

**What would reopen it.** A contrast metric other than the WCAG 2 ratio — a perceptual lightness-contrast
model is the likely candidate — replaces both numbers with that metric's own, by amendment here.

## Gradients and CSS-drawn decoration

**A gradient is transformed only when every one of its stops is near-neutral** — below a defined chroma
threshold in the perceptual space of step 4. If any stop carries real chroma, the whole gradient is left
alone.

The two failure modes are not symmetric, which is what decides this. Transforming a brand gradient mangles
a header the sender designed, and that is a visible defect the user attributes to Sift. Leaving a neutral
gradient produces a light band in a dark layout, which is merely ugly. FR-31 already resolves that
asymmetry in favour of not transforming, and this rule is the same judgement applied one level down.

Mixed-stop gradients are excluded by construction rather than by a special case: the rule tests every
stop, so a gradient that is half neutral and half brand fails it. The same threshold governs the other
CSS-drawn decoration step 3 enumerates — borders, shadows, and outlines.

A gradient supplied as an **image** is not covered by this rule at all. It reaches step 6's classifier
instead, and is handled as whatever the classifier decides it is.

**The threshold is a chroma of 0.02 in the perceptual space of step 4**, amended from a stated starting
value of 0.04. It is one just-noticeable difference in that space, as CSS Color 4's gamut mapping takes
it: a colour within one such difference of the grey at its own lightness cannot be told from that grey, so
calling it neutral changes nothing a reader could recognise as a brand colour, and anything above it is
visibly tinted and falls to the asymmetry above, which favours leaving it. The move is a consequence of the
derivation, not of a measurement: 0.04 was twice the difference with no reason for the factor, and lowering
it errs in the direction this section already chose.

**The [fidelity corpus](../product/reference-environment.md) falsifies it rather than choosing it.** The
value MUST fall above the chroma of every neutral colour the corpus draws and below that of every brand
colour. When this was recorded, the most tinted neutral was a cool-grey table border at 0.012 and the least
tinted brand colour a green call-to-action ground at 0.089, so the corpus bounds the value without picking
it — 0.04 satisfied it too — and the just-noticeable difference picks it inside the bound. A corpus colour
on the wrong side reopens the derivation rather than moving the number. No gradient, shadow or outline in
the corpus survives sanitization to reach the transform, so the falsifier was performed over plain colours
and borders only; a gradient admitted later is measured against it on arrival.

Legacy word-processor conditional content does **not** reach this pass. It is removed by the sanitizer,
which [sanitizer invariants](sanitizer-invariants.md) now states directly and asserts as a regression
vector rather than leaving as an assumption.
