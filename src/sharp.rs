//! When zooming the inspector's picture needs more than its preview has.

/// The longest side a picture loaded whole may have.
pub const LARGEST_SIDE: u32 = 8192;

/// The longest side to load a whole picture at, for a renderer whose largest is `max_texture_side`.
pub fn full_side(max_texture_side: usize) -> u32 {
    u32::try_from(max_texture_side).unwrap_or(LARGEST_SIDE).clamp(1, LARGEST_SIDE)
}

/// Whether a picture of `real` pixels, its longest side shown across `shown_points`, would show
/// more if loaded whole than the one that's `have_longest` pixels on its longest side.
pub fn needs_full(real: (u32, u32), shown_points: f32, pixels_per_point: f32, have_longest: u32, full_side: u32) -> bool {
    let longest = real.0.max(real.1);
    // A whole picture has to be larger than the one that's there, and the screen has to have room
    // to show that.
    longest.min(full_side) > have_longest && shown_points * pixels_per_point > have_longest as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_full_picture_is_wanted_only_when_it_would_show_more() {
        // 6000×4000 shown fitted in 500 points on a 2x screen: 1000 pixels, the 1400 preview is enough.
        assert!(!needs_full((6000, 4000), 500.0, 2.0, 1400, 8192));
        // Zoomed so it spans 3000 points: needs more than 1400.
        assert!(needs_full((6000, 4000), 3000.0, 2.0, 1400, 8192));
        // A small picture never needs it, however far it is zoomed.
        assert!(!needs_full((800, 600), 5000.0, 2.0, 1400, 8192));
        // A renderer that can't hold more than the preview gains nothing.
        assert!(!needs_full((6000, 4000), 3000.0, 2.0, 1400, 1024));
    }

    #[test]
    fn the_full_side_is_capped() {
        assert_eq!(full_side(16_384), 8192);
        assert_eq!(full_side(4096), 4096);
        assert_eq!(full_side(0), 1);
    }
}
