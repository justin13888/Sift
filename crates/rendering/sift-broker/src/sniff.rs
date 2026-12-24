//! D-29's bounded structural validation: a raster format from its leading bytes, and the
//! dimensions its header states. Reached through [`crate::stream`], which re-exports it.

/// The raster formats the broker passes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Gif,
    Jpeg,
    Webp,
}

impl Format {
    /// The media type the engine is told, **from the bytes rather than from the server**. A
    /// server's `Content-Type` is the sender's word, and the engine sniffing past it is the
    /// behaviour this validation exists to take away.
    #[must_use]
    pub const fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Gif => "image/gif",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }
}

/// What the leading bytes say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniff {
    /// Not enough bytes yet to tell.
    Need,
    /// A format the broker passes through, and the dimensions its header states.
    Is {
        format: Format,
        width: u32,
        height: u32,
    },
    /// Refused, with why.
    Refused(&'static str),
}

/// Identify a raster image from its leading bytes and read its stated dimensions.
///
/// Reads headers only and decodes nothing, which is the whole of "bounded" here: the cost is
/// a few comparisons for every format but JPEG, and a walk over segment lengths for JPEG that
/// [`SNIFF_BOUND`](crate::stream::SNIFF_BOUND) caps.
#[must_use]
pub fn sniff(b: &[u8]) -> Sniff {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    if b.starts_with(PNG) {
        if b.len() < 24 {
            return Sniff::Need;
        }
        if &b[12..16] != b"IHDR" {
            return Sniff::Refused("a PNG whose first chunk is not its header");
        }
        return is(Format::Png, be32(&b[16..20]), be32(&b[20..24]));
    }
    if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        if b.len() < 10 {
            return Sniff::Need;
        }
        return is(
            Format::Gif,
            u32::from(le16(&b[6..8])),
            u32::from(le16(&b[8..10])),
        );
    }
    if b.starts_with(b"\xff\xd8\xff") {
        return jpeg(b);
    }
    if b.len() >= 12 && b.starts_with(b"RIFF") && &b[8..12] == b"WEBP" {
        return webp(b);
    }
    if b.len() < 12 {
        return Sniff::Need;
    }
    Sniff::Refused("not a raster format the broker passes through")
}

fn is(format: Format, width: u32, height: u32) -> Sniff {
    if width == 0 || height == 0 {
        return Sniff::Refused("an image header that describes no area");
    }
    Sniff::Is {
        format,
        width,
        height,
    }
}

fn webp(b: &[u8]) -> Sniff {
    if b.len() < 16 {
        return Sniff::Need;
    }
    match &b[12..16] {
        b"VP8 " => {
            if b.len() < 30 {
                return Sniff::Need;
            }
            if b[23..26] != [0x9d, 0x01, 0x2a] {
                return Sniff::Refused("a WebP frame without its start code");
            }
            is(
                Format::Webp,
                u32::from(le16(&b[26..28]) & 0x3fff),
                u32::from(le16(&b[28..30]) & 0x3fff),
            )
        }
        b"VP8L" => {
            if b.len() < 25 {
                return Sniff::Need;
            }
            if b[20] != 0x2f {
                return Sniff::Refused("a lossless WebP without its signature");
            }
            let bits = u32::from_le_bytes([b[21], b[22], b[23], b[24]]);
            is(
                Format::Webp,
                (bits & 0x3fff) + 1,
                ((bits >> 14) & 0x3fff) + 1,
            )
        }
        b"VP8X" => {
            if b.len() < 30 {
                return Sniff::Need;
            }
            is(Format::Webp, le24(&b[24..27]) + 1, le24(&b[27..30]) + 1)
        }
        _ => Sniff::Refused("a WebP container holding no known image"),
    }
}

/// Walk a JPEG's segments to its frame header.
fn jpeg(b: &[u8]) -> Sniff {
    let mut i = 2;
    loop {
        if i >= b.len() {
            return Sniff::Need;
        }
        if b[i] != 0xff {
            return Sniff::Refused("a JPEG segment that does not begin with a marker");
        }
        // Fill bytes: any number of 0xFF may precede a marker.
        while i < b.len() && b[i] == 0xff {
            i += 1;
        }
        if i >= b.len() {
            return Sniff::Need;
        }
        let marker = b[i];
        i += 1;
        match marker {
            // Standalone markers carry no length.
            0x01 | 0xd0..=0xd8 => continue,
            0xd9 | 0xda => return Sniff::Refused("a JPEG with no frame header before its data"),
            _ => {}
        }
        if i + 2 > b.len() {
            return Sniff::Need;
        }
        let length = usize::from(be16(&b[i..i + 2]));
        if length < 2 {
            return Sniff::Refused("a JPEG segment shorter than its own length field");
        }
        // Every start-of-frame marker but the three that share its range and mean otherwise.
        if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            if i + 7 > b.len() {
                return Sniff::Need;
            }
            let height = u32::from(be16(&b[i + 3..i + 5]));
            let width = u32::from(be16(&b[i + 5..i + 7]));
            return is(Format::Jpeg, width, height);
        }
        i += length;
    }
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn le24(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], 0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::tests::png;

    #[test]
    fn every_passed_format_states_its_dimensions() {
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[0x20, 0x03, 0x58, 0x02]);
        assert_eq!(
            sniff(&gif),
            Sniff::Is {
                format: Format::Gif,
                width: 800,
                height: 600
            }
        );

        // A JPEG with an application segment before its frame header, as nearly all have.
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0x00, 0x04, 0x00, 0x00];
        jpeg.extend_from_slice(&[0xff, 0xc0, 0x00, 0x11, 0x08, 0x01, 0x90, 0x02, 0x58]);
        assert_eq!(
            sniff(&jpeg),
            Sniff::Is {
                format: Format::Jpeg,
                width: 600,
                height: 400
            }
        );

        let mut vp8x = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec();
        vp8x.extend_from_slice(&[0x1f, 0x03, 0x00, 0x57, 0x02, 0x00]);
        assert_eq!(
            sniff(&vp8x),
            Sniff::Is {
                format: Format::Webp,
                width: 800,
                height: 600
            }
        );

        let mut vp8 = b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0\0\0\0\x9d\x01\x2a".to_vec();
        vp8.extend_from_slice(&[0x20, 0x03, 0x58, 0x02]);
        assert_eq!(
            sniff(&vp8),
            Sniff::Is {
                format: Format::Webp,
                width: 800,
                height: 600
            }
        );

        let bits: u32 = 799 | (599 << 14);
        let mut vp8l = b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f".to_vec();
        vp8l.extend_from_slice(&bits.to_le_bytes());
        assert_eq!(
            sniff(&vp8l),
            Sniff::Is {
                format: Format::Webp,
                width: 800,
                height: 600
            }
        );
    }

    #[test]
    fn a_short_prefix_asks_for_more_rather_than_deciding() {
        assert_eq!(sniff(b""), Sniff::Need);
        assert_eq!(sniff(b"\x89PNG"), Sniff::Need);
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0, 0x10, 0x00]), Sniff::Need);
    }

    #[test]
    fn a_header_that_describes_no_image_is_refused() {
        assert!(matches!(sniff(&png(0, 10)), Sniff::Refused(_)));
        assert!(matches!(
            sniff(&[0xff, 0xd8, 0xff, 0xda, 0x00, 0x02]),
            Sniff::Refused(_)
        ));
        assert!(matches!(
            sniff(b"<html><body>hi</body></html>"),
            Sniff::Refused(_)
        ));
    }
}
