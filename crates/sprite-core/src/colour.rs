//! Colours as the sheet stores them, and how close a pixel may be to one and still count as it.

/// A colour in the sheet's byte order: blue, green, red, alpha.
///
/// The alpha is part of the colour, so fully transparent black is not the black of a sprite's outline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Colour(pub [u8; 4]);

impl Colour {
    /// An opaque colour from its red, green and blue.
    pub const fn rgb(red: u8, green: u8, blue: u8) -> Self {
        Self([blue, green, red, 255])
    }

    /// `#RRGGBB`, the three colours a person reads it by.
    pub fn hex(&self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0[2], self.0[1], self.0[0])
    }

    /// The channels packed into one number, blue first.
    pub(crate) fn packed(self) -> u32 {
        u32::from_be_bytes(self.0)
    }

    /// The colour with the channels of [`Self::packed`].
    pub(crate) fn unpack(packed: u32) -> Self {
        Self(packed.to_be_bytes())
    }
}

/// Whether a pixel counts as a colour: each of its channels lies within `tolerance` of the colour's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Matcher {
    pub colour: Colour,
    pub tolerance: u8,
}

impl Matcher {
    pub const fn new(colour: Colour, tolerance: u8) -> Self {
        Self { colour, tolerance }
    }

    /// Whether the pixel `bgra` is this colour, as far as the tolerance goes.
    pub fn matches(self, bgra: [u8; 4]) -> bool {
        let near = |mine: u8, theirs: u8| {
            mine >= theirs && mine - theirs <= self.tolerance
                || theirs > mine && theirs - mine <= self.tolerance
        };
        let mine = self.colour.0;
        near(mine[0], bgra[0])
            && near(mine[1], bgra[1])
            && near(mine[2], bgra[2])
            && near(mine[3], bgra[3])
    }

    /// The lowest and the highest pixel that matches, channel by channel: what a mask is cut between.
    pub fn bounds(self) -> ([u8; 4], [u8; 4]) {
        let low = |channel: u8| channel.saturating_sub(self.tolerance);
        let high = |channel: u8| channel.saturating_add(self.tolerance);
        let mine = self.colour.0;
        (
            [low(mine[0]), low(mine[1]), low(mine[2]), low(mine[3])],
            [high(mine[0]), high(mine[1]), high(mine[2]), high(mine[3])],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Colour, Matcher};

    const BLACK: Colour = Colour([0, 0, 0, 255]);
    const CLEAR: Colour = Colour([0, 0, 0, 0]);

    #[test]
    fn a_pixel_matches_within_the_tolerance_on_every_channel() {
        let exact = Matcher::new(Colour::rgb(0x66, 0xFF, 0x66), 0);
        assert!(exact.matches([0x66, 0xFF, 0x66, 255]));
        assert!(
            !exact.matches([0x67, 0xFF, 0x66, 255]),
            "one step off is another colour"
        );

        let loose = Matcher::new(Colour::rgb(0x66, 0xFF, 0x66), 2);
        assert!(loose.matches([0x66, 0xFD, 0x64, 255]));
        assert!(
            !loose.matches([0x63, 0x00, 0x66, 255]),
            "one channel too far is enough"
        );
        assert!(
            !loose.matches([0x66, 0xFF, 0x66, 250]),
            "the alpha is a channel like the rest"
        );
    }

    #[test]
    fn transparent_black_is_not_the_black_of_an_outline() {
        let paper = Matcher::new(CLEAR, 0);
        assert!(paper.matches([0, 0, 0, 0]));
        assert!(!paper.matches([0, 0, 0, 255]));
        assert_ne!(CLEAR, BLACK);
    }

    #[test]
    fn hex_reads_red_green_blue_and_bounds_stay_in_range() {
        assert_eq!(Colour::rgb(0x66, 0xFF, 0x66).hex(), "#66FF66");
        assert_eq!(Colour::rgb(1, 2, 3).hex(), "#010203");
        // Blue, green, red: 0x80, 0xFE, 0x10. A low channel's low end and a high channel's high end stop at 0 and 255.
        let (low, high) = Matcher::new(Colour::rgb(0x10, 0xFE, 0x80), 32).bounds();
        assert_eq!(low, [0x80 - 32, 0xFE - 32, 0, 255 - 32]);
        assert_eq!(high, [0x80 + 32, 255, 0x10 + 32, 255]);
    }
}
