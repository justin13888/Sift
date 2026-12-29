//! Colour, in the perceptual space D-27's transform requires.
//!
//! # Why a perceptual space rather than HSL
//!
//! D-27 rejects naive HSL inversion for two named failures: it **muddies mid-tones** and it
//! **shifts hues**. A brand's blue becomes a different blue, which is the visible defect
//! that makes users turn the feature off — and FR-31 defaults it off partly because of
//! exactly that risk.
//!
//! Oklab is used because lightness in it is close to perceived lightness, so "invert and
//! compress the lightness" is an operation on the thing a reader actually sees rather than
//! on a number that correlates with it.

use cssparser::{ParseError, Parser, ParserInput, Token};

/// A colour, in sRGB, with alpha.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

/// Oklab: perceptual lightness, and two opponent axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Oklab {
    /// 0 is black, 1 is white.
    pub l: f64,
    pub a: f64,
    pub b: f64,
}

impl Oklab {
    /// Distance from the neutral axis. **Chroma is what D-27 clamps** to avoid neon
    /// artefacts, and what the gradient rule tests every stop against.
    #[must_use]
    pub fn chroma(self) -> f64 {
        self.a.hypot(self.b)
    }

    /// Hue angle, which the transform **preserves**.
    #[must_use]
    pub fn hue(self) -> f64 {
        self.b.atan2(self.a)
    }

    /// Rebuild from lightness, chroma and hue.
    #[must_use]
    pub fn from_lch(l: f64, chroma: f64, hue: f64) -> Self {
        Self {
            l,
            a: chroma * hue.cos(),
            b: chroma * hue.sin(),
        }
    }
}

fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f64) -> f64 {
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

impl Rgb {
    #[must_use]
    pub fn to_oklab(self) -> Oklab {
        let (r, g, b) = (
            srgb_to_linear(self.r),
            srgb_to_linear(self.g),
            srgb_to_linear(self.b),
        );
        let l = 0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b;
        let m = 0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b;
        let s = 0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b;
        let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
        Oklab {
            l: 0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
            a: 1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
            b: 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
        }
    }

    #[must_use]
    pub fn from_oklab(c: Oklab, alpha: f64) -> Self {
        let l = c.l + 0.396_337_777_4 * c.a + 0.215_803_757_3 * c.b;
        let m = c.l - 0.105_561_345_8 * c.a - 0.063_854_172_8 * c.b;
        let s = c.l - 0.089_484_177_5 * c.a - 1.291_485_548_0 * c.b;
        let (l, m, s) = (l * l * l, m * m * m, s * s * s);
        Self {
            r: linear_to_srgb(4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s)
                .clamp(0.0, 1.0),
            g: linear_to_srgb(-1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s)
                .clamp(0.0, 1.0),
            b: linear_to_srgb(-0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s)
                .clamp(0.0, 1.0),
            a: alpha,
        }
    }

    /// WCAG relative luminance, for the contrast ratio below.
    #[must_use]
    pub fn relative_luminance(self) -> f64 {
        0.2126 * srgb_to_linear(self.r)
            + 0.7152 * srgb_to_linear(self.g)
            + 0.0722 * srgb_to_linear(self.b)
    }

    /// The colour this makes over `beneath`, which is opaque: mixed as an engine paints it, in
    /// sRGB and to whole bytes.
    #[must_use]
    pub fn over(self, beneath: Self) -> Self {
        let mix = |top: f64, under: f64| {
            ((top * self.a + under * (1.0 - self.a)) * 255.0).round() / 255.0
        };
        Self {
            r: mix(self.r, beneath.r),
            g: mix(self.g, beneath.g),
            b: mix(self.b, beneath.b),
            a: 1.0,
        }
    }

    #[must_use]
    pub fn to_css(self) -> String {
        let to_byte = |c: f64| (c * 255.0).round().clamp(0.0, 255.0) as u8;
        if (self.a - 1.0).abs() < f64::EPSILON {
            format!(
                "#{:02x}{:02x}{:02x}",
                to_byte(self.r),
                to_byte(self.g),
                to_byte(self.b)
            )
        } else {
            format!(
                "rgba({},{},{},{})",
                to_byte(self.r),
                to_byte(self.g),
                to_byte(self.b),
                self.a
            )
        }
    }
}

/// The contrast ratio between two colours — NFR-47's metric.
///
/// The WCAG 2 ratio. Its thresholds, [`ACCEPTABLE_CONTRAST`] and
/// [`INCREASED_CONTRAST_THRESHOLD`], and how they were derived are recorded under NFR-47 in
/// [dark mode](../../../../docs/rendering/dark-mode.md).
#[must_use]
pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
    let (x, y) = (a.relative_luminance(), b.relative_luminance());
    let (lighter, darker) = if x > y { (x, y) } else { (y, x) };
    (lighter + 0.05) / (darker + 0.05)
}

/// NFR-47's threshold: the ratio step 5 repairs every text-on-background pair toward.
///
/// **Derived, not chosen:** the metric is the WCAG 2 ratio, and this is the minimum level that
/// ratio's own definition sets for body text. The fidelity corpus is what the gate measures
/// against it, not where it came from — see NFR-47 in
/// [dark mode](../../../../docs/rendering/dark-mode.md). Moving it is an amendment there,
/// never a tuning here.
pub const ACCEPTABLE_CONTRAST: f64 = 4.5;

/// The raised contrast threshold, for a reader whose system asks for increased contrast.
///
/// [The UI shell](../../../../docs/architecture/ui-shell.md) requires the dark transform's
/// repair target to move under that preference — a user who asked the system for more
/// contrast has not asked for it everywhere except inside the message.
///
/// **Derived the same way as [`ACCEPTABLE_CONTRAST`]:** the enhanced level the WCAG 2 ratio's
/// definition sets for body text, recorded under NFR-47 in
/// [dark mode](../../../../docs/rendering/dark-mode.md). It MUST stay above
/// [`ACCEPTABLE_CONTRAST`], or the preference would lower the bar it exists to raise; the
/// build holds that.
pub const INCREASED_CONTRAST_THRESHOLD: f64 = 7.0;

// An amendment that moved either value past the other fails to compile rather than shipping
// a preference that lowers the bar.
const _: () = assert!(INCREASED_CONTRAST_THRESHOLD > ACCEPTABLE_CONTRAST);

/// The threshold step 5 of the dark transform repairs toward.
///
/// One place decides which of the two values applies, so the transform and NFR-47's gate
/// cannot disagree about it.
#[must_use]
pub const fn contrast_threshold(increased_contrast: bool) -> f64 {
    if increased_contrast {
        INCREASED_CONTRAST_THRESHOLD
    } else {
        ACCEPTABLE_CONTRAST
    }
}

/// The chroma below which a colour counts as near-neutral.
///
/// D-27's gradient rule tests **every** stop against this: a gradient is transformed only
/// when all of its stops are below it, so a mixed-stop gradient is excluded by construction
/// rather than by a special case. The same threshold governs borders, shadows and outlines.
///
/// **Derived:** one just-noticeable difference in Oklab — the space step 4 works in — as CSS
/// Color 4's gamut mapping takes it. A colour within one such difference of the grey at its
/// own lightness cannot be told from that grey, so calling it neutral changes nothing a reader
/// could recognise as a brand colour. The fidelity corpus falsifies it rather than choosing
/// it: the value must fall above every neutral decoration colour the corpus draws and below
/// every brand colour, which the tests below hold. Recorded, with the corpus figures, in
/// [dark mode](../../../../docs/rendering/dark-mode.md).
pub const NEAR_NEUTRAL_CHROMA: f64 = 0.02;

/// Parse a CSS colour.
///
/// Returns `None` for anything unrecognised, and the transform then **leaves that
/// declaration alone** — which is the right failure: an untransformed colour is the
/// sender's, and a guessed one is Sift's.
#[must_use]
pub fn parse(value: &str) -> Option<Rgb> {
    let v = value.trim().to_ascii_lowercase();
    if let Some(hex) = v.strip_prefix('#') {
        return parse_hex(hex);
    }
    named(&v).or_else(|| parse_function(&v))
}

/// Parse what follows the `#` of a colour.
pub(crate) fn parse_hex(hex: &str) -> Option<Rgb> {
    // Taken two bytes at a time below, which a character of more than one byte would split.
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let expand = |c: char| u8::from_str_radix(&format!("{c}{c}"), 16).ok();
    let bytes: Vec<u8> = match hex.len() {
        3 | 4 => hex.chars().map(expand).collect::<Option<_>>()?,
        6 | 8 => (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok())
            .collect::<Option<_>>()?,
        _ => return None,
    };
    Some(Rgb {
        r: f64::from(*bytes.first()?) / 255.0,
        g: f64::from(*bytes.get(1)?) / 255.0,
        b: f64::from(*bytes.get(2)?) / 255.0,
        a: bytes.get(3).map_or(1.0, |a| f64::from(*a) / 255.0),
    })
}

/// Parse `rgb()` or `hsl()`, each with or without its older `a`, in lower case.
///
/// Both are written two ways: `rgb(1, 2, 3, 0.5)` and `rgb(1 2 3 / 50%)`. Anything else in
/// the arguments, such as a `calc()` or a `var()`, is not a colour this can name.
fn parse_function(value: &str) -> Option<Rgb> {
    // The parser would close it. The cascade leaves a function open only where the rest of the
    // stylesheet ended up inside it.
    if !value.ends_with(')') {
        return None;
    }
    let mut input = ParserInput::new(value);
    let mut parser = Parser::new(&mut input);
    parser
        .parse_entirely(|p| -> Result<Rgb, ParseError<'_, ()>> {
            let name = p.expect_function()?.clone();
            p.parse_nested_block(|p| {
                match name.as_ref() {
                    "rgb" | "rgba" => arguments(p).and_then(from_rgb),
                    "hsl" | "hsla" => arguments(p).and_then(from_hsl),
                    _ => None,
                }
                .ok_or_else(|| p.new_custom_error(()))
            })
        })
        .ok()
}

/// One argument of a colour function.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Argument {
    Number(f64),
    /// As a fraction: 1 is 100%.
    Percentage(f64),
    Degrees(f64),
    /// `none`, which counts as zero and is allowed only without commas.
    None,
}

/// A colour function's arguments: three components, and the alpha.
struct Arguments {
    components: [Argument; 3],
    alpha: f64,
    commas: bool,
}

fn arguments(parser: &mut Parser<'_, '_>) -> Option<Arguments> {
    let first = argument(parser)?;
    let commas = parser.try_parse(Parser::expect_comma).is_ok();
    let second = argument(parser)?;
    if commas {
        parser.expect_comma().ok()?;
    }
    let third = argument(parser)?;
    let components = [first, second, third];
    if commas && components.contains(&Argument::None) {
        return None;
    }
    let alpha = if parser.is_exhausted() {
        1.0
    } else {
        if commas {
            parser.expect_comma().ok()?;
        } else {
            parser.expect_delim('/').ok()?;
        }
        match argument(parser)? {
            Argument::Number(a) | Argument::Percentage(a) => {
                // The tokenizer's numbers are single precision. Rounded, 0.3 is written back
                // as 0.3 rather than as the nearest such number.
                (a.clamp(0.0, 1.0) * 1e6).round() / 1e6
            }
            Argument::None if !commas => 0.0,
            _ => return None,
        }
    };
    parser.is_exhausted().then_some(Arguments {
        components,
        alpha,
        commas,
    })
}

fn argument(parser: &mut Parser<'_, '_>) -> Option<Argument> {
    let argument = match parser.next().ok()? {
        Token::Number { value, .. } => Argument::Number(f64::from(*value)),
        Token::Percentage { unit_value, .. } => Argument::Percentage(f64::from(*unit_value)),
        Token::Dimension { value, unit, .. } => {
            let value = f64::from(*value);
            Argument::Degrees(match unit.as_ref() {
                "deg" => value,
                "grad" => value * 0.9,
                "rad" => value.to_degrees(),
                "turn" => value * 360.0,
                _ => return None,
            })
        }
        Token::Ident(name) if name.as_ref() == "none" => Argument::None,
        _ => return None,
    };
    Some(argument)
}

fn from_rgb(arguments: Arguments) -> Option<Rgb> {
    let [r, g, b] = arguments.components;
    // With commas the three are all numbers or all percentages.
    if arguments.commas
        && (std::mem::discriminant(&r) != std::mem::discriminant(&g)
            || std::mem::discriminant(&g) != std::mem::discriminant(&b))
    {
        return None;
    }
    let component = |argument| {
        let value = match argument {
            Argument::Number(n) => n / 255.0,
            Argument::Percentage(p) => p,
            Argument::None => 0.0,
            Argument::Degrees(_) => return None,
        };
        Some(value.clamp(0.0, 1.0))
    };
    Some(Rgb {
        r: component(r)?,
        g: component(g)?,
        b: component(b)?,
        a: arguments.alpha,
    })
}

fn from_hsl(arguments: Arguments) -> Option<Rgb> {
    let [hue, saturation, lightness] = arguments.components;
    let hue = match hue {
        Argument::Number(h) | Argument::Degrees(h) if h.is_finite() => h.rem_euclid(360.0),
        Argument::None => 0.0,
        _ => return None,
    };
    let fraction = |argument| {
        let value = match argument {
            Argument::Percentage(p) => p,
            // A number is a percentage without its sign, where there are no commas.
            Argument::Number(n) if !arguments.commas => n / 100.0,
            Argument::None => 0.0,
            _ => return None,
        };
        Some(value.clamp(0.0, 1.0))
    };
    let (saturation, lightness) = (fraction(saturation)?, fraction(lightness)?);

    // CSS Color 4's conversion: each channel is the lightness, moved by how far its own hue is
    // from this one.
    let reach = saturation * lightness.min(1.0 - lightness);
    let channel = |offset: f64| {
        let k = (offset + hue / 30.0) % 12.0;
        lightness - reach * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    Some(Rgb {
        r: channel(0.0),
        g: channel(8.0),
        b: channel(4.0),
        a: arguments.alpha,
    })
}

/// Every colour CSS has a name for.
///
/// All of them, because a name this did not know would be taken for no colour at all. And only
/// them: `black\9` is the name `black` with a tab after it, which an engine does not know.
#[must_use]
pub fn named(name: &str) -> Option<Rgb> {
    let name = name.to_ascii_lowercase();
    let (r, g, b, a) = if name == "transparent" {
        (0, 0, 0, 0.0)
    } else {
        let (r, g, b) = cssparser::color::parse_named_color(&name).ok()?;
        (r, g, b, 1.0)
    };
    let part = |byte| f64::from(byte) / 255.0;
    Some(Rgb {
        r: part(r),
        g: part(g),
        b: part(b),
        a,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(r: u8, g: u8, b: u8) -> Rgb {
        Rgb {
            r: f64::from(r) / 255.0,
            g: f64::from(g) / 255.0,
            b: f64::from(b) / 255.0,
            a: 1.0,
        }
    }

    #[test]
    fn oklab_round_trips() {
        for c in [
            rgb(255, 0, 0),
            rgb(0, 128, 64),
            rgb(255, 255, 255),
            rgb(0, 0, 0),
            rgb(17, 34, 51),
        ] {
            let back = Rgb::from_oklab(c.to_oklab(), 1.0);
            for (a, b) in [(c.r, back.r), (c.g, back.g), (c.b, back.b)] {
                assert!((a - b).abs() < 0.01, "{c:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn lightness_is_ordered_the_way_a_reader_sees_it() {
        // The property the whole choice of space rests on: if lightness in this space did
        // not track perceived lightness, "invert the lightness" would be operating on a
        // number that merely correlates with what a reader sees.
        let black = rgb(0, 0, 0).to_oklab().l;
        let grey = rgb(128, 128, 128).to_oklab().l;
        let white = rgb(255, 255, 255).to_oklab().l;
        assert!(black < grey && grey < white);
        assert!(black < 0.01 && white > 0.99);
    }

    #[test]
    fn a_saturated_colour_has_chroma_and_a_grey_does_not() {
        assert!(rgb(255, 0, 0).to_oklab().chroma() > NEAR_NEUTRAL_CHROMA);
        assert!(rgb(128, 128, 128).to_oklab().chroma() < NEAR_NEUTRAL_CHROMA);
        assert!(rgb(250, 250, 250).to_oklab().chroma() < NEAR_NEUTRAL_CHROMA);
    }

    /// Every document the fidelity corpus's manifest admits, by file name.
    fn corpus_documents() -> Vec<(String, String)> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../sift-sanitize/fixtures/messages");
        let manifest = std::fs::read_to_string(dir.join("manifest.txt"))
            .unwrap_or_else(|e| panic!("cannot read the corpus manifest: {e}"));
        manifest
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|line| {
                let file = line.split('|').next().unwrap_or_default().trim().to_owned();
                let body = std::fs::read_to_string(dir.join(&file))
                    .unwrap_or_else(|e| panic!("manifest names {file}, which cannot be read: {e}"));
                (file, body)
            })
            .collect()
    }

    /// The parts of a document a CSS colour can be written in — `<style>` blocks and the
    /// values of `style`, `bgcolor` and `color` attributes — as declaration text. An
    /// attribute that holds a bare colour becomes a declaration of its own.
    fn style_text(doc: &str) -> String {
        // ASCII lowercasing keeps every byte offset, so offsets found in `lower` index `doc`.
        let lower = doc.to_ascii_lowercase();
        let mut out = String::new();
        let mut from = 0;
        while let Some(open) = lower[from..].find("<style") {
            let tag = from + open;
            let Some(gt) = lower[tag..].find('>') else {
                break;
            };
            let body = tag + gt + 1;
            let end = lower[body..]
                .find("</style")
                .map_or(lower.len(), |e| body + e);
            out.push_str(&doc[body..end]);
            out.push(';');
            from = end;
        }
        for (name, bare) in [("style", false), ("bgcolor", true), ("color", true)] {
            for quote in ['"', '\''] {
                let needle = format!("{name}={quote}");
                let mut from = 0;
                while let Some(found) = lower[from..].find(&needle) {
                    let at = from + found;
                    let start = at + needle.len();
                    let Some(len) = lower[start..].find(quote) else {
                        break;
                    };
                    // `color=` inside `bgcolor=` or `data-color=` is not this attribute.
                    if at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace() {
                        if bare {
                            out.push_str("colour:");
                        }
                        out.push_str(&doc[start..start + len]);
                        out.push(';');
                    }
                    from = start + len + 1;
                }
            }
        }
        out
    }

    /// Every value token in declaration text that [`parse`] reads as a colour, as written.
    fn colours_in(style: &str) -> Vec<(String, Rgb)> {
        let mut found = Vec::new();
        for declaration in style.split(['{', '}', ';']) {
            let Some((_, value)) = declaration.split_once(':') else {
                continue;
            };
            let mut depth = 0_usize;
            let mut token = String::new();
            for ch in value.chars().chain(std::iter::once(' ')) {
                match ch {
                    '(' => {
                        depth += 1;
                        token.push(ch);
                    }
                    ')' => {
                        depth = depth.saturating_sub(1);
                        token.push(ch);
                    }
                    c if depth == 0 && (c.is_whitespace() || c == ',' || c == '!') => {
                        if let Some(colour) = parse(&token) {
                            found.push((token.clone(), colour));
                        }
                        token.clear();
                    }
                    c => token.push(c),
                }
            }
        }
        found
    }

    /// A colour's identity at the precision a corpus can write it in.
    fn hex(c: Rgb) -> String {
        let byte = |v: f64| (v * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
    }

    #[test]
    fn the_near_neutral_threshold_separates_the_fidelity_corpus_neutrals_from_its_brand_colours() {
        // NFR-47's falsifier for the chroma threshold, over every colour the fidelity corpus
        // (`sift-sanitize/fixtures/messages`, as its manifest admits it) writes. The corpus
        // bounds the value; the just-noticeable difference picks it inside the bound. Every
        // colour is a neutral unless it is named below as a brand colour, so a newly admitted
        // colour on the wrong side of the threshold fails here — and reopens the derivation in
        // docs/rendering/dark-mode.md rather than moving the constant.
        const BRAND: [&str; 1] = [
            "#1a5d3a", // marketing-newsletter: the call-to-action ground
        ];
        let mut seen = std::collections::BTreeMap::new();
        for (file, doc) in corpus_documents() {
            for (written, colour) in colours_in(&style_text(&doc)) {
                seen.entry(hex(colour))
                    .or_insert_with(|| (file.clone(), written, colour));
            }
        }

        // The scan's floor: the colours it must find, one from each place colours are written,
        // so a scanner that stopped reading a context cannot pass by measuring nothing.
        for expected in [
            "#d0d7de", // transactional-receipt: a style attribute, the item-row border
            "#cccccc", // mailing-list-reply: `rgb(204,204,204)` and `#ccc`, the quote rules
            "#f4f4f4", // marketing-newsletter: a <style> block and a `bgcolor` attribute
            "#121212", // marketing-newsletter: the sender's own dark-mode rules
            "#555555", // cjk-japanese
        ] {
            assert!(
                seen.contains_key(expected),
                "the corpus scan missed {expected}"
            );
        }
        for brand in BRAND {
            assert!(
                seen.contains_key(brand),
                "{brand} is declared a brand colour, and the corpus no longer draws it"
            );
        }

        for (key, (file, written, colour)) in &seen {
            let chroma = colour.to_oklab().chroma();
            if BRAND.contains(&key.as_str()) {
                assert!(
                    chroma > NEAR_NEUTRAL_CHROMA,
                    "brand colour {written} in {file} has chroma {chroma}, not above the threshold"
                );
            } else {
                assert!(
                    chroma < NEAR_NEUTRAL_CHROMA,
                    "{written} in {file} has chroma {chroma}, not below the threshold: a neutral \
                     there reopens the derivation, and a brand colour belongs in BRAND"
                );
            }
        }
    }

    #[test]
    fn the_increased_contrast_preference_raises_the_bar_rather_than_lowering_it() {
        // The UI shell's requirement: a user who asked the system for more contrast has not
        // asked for it everywhere except inside the message. A value that fell
        // below the ordinary one would invert that request; the ordering itself is held at
        // compile time beside the constant, and this holds the selection.
        assert!(contrast_threshold(true) > contrast_threshold(false));
        assert!((contrast_threshold(false) - ACCEPTABLE_CONTRAST).abs() < f64::EPSILON);
        assert!((contrast_threshold(true) - INCREASED_CONTRAST_THRESHOLD).abs() < f64::EPSILON);
    }

    #[test]
    fn hex_parses_in_every_length_mail_uses() {
        assert_eq!(parse("#f00"), Some(rgb(255, 0, 0)));
        assert_eq!(parse("#ff0000"), Some(rgb(255, 0, 0)));
        assert_eq!(parse("#FF0000"), Some(rgb(255, 0, 0)));
        let with_alpha = parse("#ff000080").expect("8-digit hex");
        assert!((with_alpha.a - 0.5).abs() < 0.01);
    }

    #[test]
    fn functional_and_named_colours_parse() {
        assert_eq!(parse("rgb(255, 0, 0)"), Some(rgb(255, 0, 0)));
        assert_eq!(parse("red"), Some(rgb(255, 0, 0)));
        assert_eq!(parse("  WHITE  "), Some(rgb(255, 255, 255)));
        assert_eq!(parse("transparent").map(|c| c.a), Some(0.0));
        let translucent = parse("rgba(255,0,0,0.5)").expect("rgba");
        assert!((translucent.a - 0.5).abs() < f64::EPSILON);
    }

    /// Whether `written` is the colour given, to the byte a screen shows.
    fn reads_as(written: &str, expected: (u8, u8, u8), alpha: f64) {
        let colour = parse(written).unwrap_or_else(|| panic!("{written} did not parse"));
        let (r, g, b) = expected;
        assert_eq!(hex(colour), format!("#{r:02x}{g:02x}{b:02x}"), "{written}");
        assert!((colour.a - alpha).abs() < f64::EPSILON, "{written}");
    }

    #[test]
    fn rgb_parses_with_commas_or_spaces() {
        for (written, alpha) in [
            ("rgb(51, 102, 255)", 1.0),
            ("rgb(51,102,255,0.3)", 0.3),
            ("RGBA( 51 , 102 , 255 , 30% )", 0.3),
            ("rgb(20%, 40%, 100%)", 1.0),
            ("rgb(51 102 255)", 1.0),
            ("rgb(51 102 255 / 0.3)", 0.3),
            ("rgba(51 102 255/30%)", 0.3),
            ("rgb(20% 102 300)", 1.0),
            ("rgb(51 102 255 / none)", 0.0),
            ("rgb(51 102 255 / 7)", 1.0),
            ("rgb(51,/* a comment */102,255)", 1.0),
        ] {
            reads_as(written, (51, 102, 255), alpha);
        }
        assert_eq!(
            parse("rgb(1 2 3 / 0.3)").map(Rgb::to_css).as_deref(),
            Some("rgba(1,2,3,0.3)")
        );
    }

    #[test]
    fn hsl_parses_to_the_colour_it_names() {
        for (written, expected) in [
            ("hsl(0, 100%, 50%)", (255, 0, 0)),
            ("hsl(60, 100%, 50%)", (255, 255, 0)),
            ("hsl(120, 100%, 25%)", (0, 128, 0)),
            ("hsl(180, 100%, 50%)", (0, 255, 255)),
            ("hsl(240, 100%, 50%)", (0, 0, 255)),
            ("hsl(300, 100%, 50%)", (255, 0, 255)),
            ("hsl(210, 50%, 40%)", (51, 102, 153)),
            ("hsl(77, 0%, 20%)", (51, 51, 51)),
            ("hsl(-150deg 50% 40%)", (51, 102, 153)),
            ("hsl(570 50 40)", (51, 102, 153)),
            ("hsl(0.5turn 100% 50%)", (0, 255, 255)),
            ("hsl(200grad 100% 50%)", (0, 255, 255)),
            ("hsl(3.14159265rad 100% 50%)", (0, 255, 255)),
            ("hsl(none none 100%)", (255, 255, 255)),
            ("hsl(0 200% 50%)", (255, 0, 0)),
        ] {
            reads_as(written, expected, 1.0);
        }
        reads_as("hsla(210, 50%, 40%, 0.5)", (51, 102, 153), 0.5);
        reads_as("hsl(210 50% 40% / 50%)", (51, 102, 153), 0.5);
    }

    #[test]
    fn an_unrecognised_colour_does_not_parse() {
        // The transform then leaves that declaration alone, which is the right failure: an
        // untransformed colour is the sender's, and a guessed one would be Sift's.
        for v in [
            "",
            "#",
            "#12345",
            "notacolour",
            "color-mix(in oklab, red, blue)",
            "var(--brand)",
            // Six bytes that no two-byte step divides.
            "#a\u{e9}aaa",
            "#+f+f+f",
            "rgb()",
            "rgb",
            "rgb(1, 2)",
            "rgb(1, 2, 3",
            "rgb(1, 2, 3, 4, 5)",
            "rgb(1, 2 3)",
            "rgb(1 2, 3)",
            "rgb(1 2 3 0.5)",
            "rgb(1, 2, 3 / 0.5)",
            "rgb(1, 2%, 3)",
            "rgb(1, 2, none)",
            "rgb(1deg 2 3)",
            "rgb(nan, 2, 3)",
            "rgb(calc(1) 2 3)",
            "rgb(from red r g b)",
            "rgb(var(--r), 2, 3)",
            "rgb(1, 2, 3) x",
            "hsl(120, 100, 50)",
            "hsl(120px 100% 50%)",
            "hsl(50% 100% 50%)",
            "hsl(1e99 100% 50%)",
        ] {
            assert_eq!(parse(v), None, "{v} parsed");
        }
    }

    #[test]
    fn contrast_is_symmetric_and_bounded() {
        let (black, white) = (rgb(0, 0, 0), rgb(255, 255, 255));
        assert!((contrast_ratio(black, white) - 21.0).abs() < 0.1);
        assert!((contrast_ratio(white, black) - contrast_ratio(black, white)).abs() < f64::EPSILON);
        assert!((contrast_ratio(white, white) - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn css_output_round_trips_through_the_parser() {
        for c in [rgb(17, 34, 51), rgb(255, 255, 255), rgb(0, 0, 0)] {
            assert_eq!(parse(&c.to_css()), Some(c));
        }
    }
}
