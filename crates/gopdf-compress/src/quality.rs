/// Validated RFC 0008 Phase 2 compression quality (JPEG quality semantics, 1–100).
///
/// Construction is the single validation point: every caller that holds a
/// `Quality` has already passed range checking, so downstream image code
/// never re-checks the range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Quality(u8);

impl Quality {
    /// Parse and validate a user-supplied quality value.
    ///
    /// Returns a typed error for any value outside `1..=100` so the caller can
    /// reject the request before the document is touched (RFC 0008 §4: "Invalid
    /// quality values return a typed error before any PDF mutation").
    pub fn new(value: u8) -> Result<Self, String> {
        if value == 0 || value > 100 {
            return Err(format!(
                "quality must be an integer from 1 through 100, got {value}"
            ));
        }
        Ok(Self(value))
    }

    /// Raw `1..=100` JPEG encode quality.
    pub fn encode_quality(self) -> u8 {
        self.0
    }

    /// Downsampling ceiling, in pixels on the image's longer side, derived
    /// from quality.
    ///
    /// Locked by the `dimension_ceiling_*` unit tests below rather than in the
    /// RFC, per RFC 0008 §3.3 ("Exact DPI ceiling constants must be determined
    /// by benchmark and locked in Rust unit tests before shipping"). A PDF
    /// image XObject's dictionary carries no DPI or print-size metadata on its
    /// own — that depends on the page content stream's placement matrix, which
    /// is out of this milestone's scope — so the ceiling is expressed directly
    /// as a pixel-dimension cap instead of a DPI figure. Three bands give a
    /// coarse but monotonic size/fidelity tradeoff: a low-quality request also
    /// caps resolution harder, a high-quality request leaves large images
    /// alone, with a 2000px middle band covering the default (80).
    pub fn max_dimension_px(self) -> u32 {
        match self.0 {
            1..=50 => 1200,
            51..=85 => 2000,
            86..=100 => 4000,
            _ => unreachable!("Quality is constructed only via new(), which rejects 0"),
        }
    }
}

impl Default for Quality {
    /// RFC 0008 §3.3 default: 80.
    fn default() -> Self {
        Self(80)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero() {
        assert!(Quality::new(0).is_err());
    }

    #[test]
    fn accepts_full_range() {
        assert!(Quality::new(1).is_ok());
        assert!(Quality::new(100).is_ok());
        assert!(Quality::new(80).is_ok());
    }

    #[test]
    fn dimension_ceiling_bands_are_monotonic() {
        let low = Quality::new(10).unwrap().max_dimension_px();
        let mid = Quality::new(80).unwrap().max_dimension_px();
        let high = Quality::new(100).unwrap().max_dimension_px();
        assert!(low < mid);
        assert!(mid < high);
    }

    #[test]
    fn dimension_ceiling_band_boundaries_locked() {
        assert_eq!(Quality::new(1).unwrap().max_dimension_px(), 1200);
        assert_eq!(Quality::new(50).unwrap().max_dimension_px(), 1200);
        assert_eq!(Quality::new(51).unwrap().max_dimension_px(), 2000);
        assert_eq!(Quality::new(85).unwrap().max_dimension_px(), 2000);
        assert_eq!(Quality::new(86).unwrap().max_dimension_px(), 4000);
        assert_eq!(Quality::new(100).unwrap().max_dimension_px(), 4000);
    }

    #[test]
    fn default_is_80() {
        assert_eq!(Quality::default().encode_quality(), 80);
    }
}
