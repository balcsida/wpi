//! Rectangles, sizes and colours, without any toolkit.

/// A rectangle in pixels: the top left corner and the size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Rect {
    /// From the left.
    pub x: i32,
    /// From the top.
    pub y: i32,
    /// The width.
    pub w: i32,
    /// The height.
    pub h: i32,
}

impl Rect {
    /// A rectangle.
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }

    /// The right edge, which is not part of the rectangle.
    pub const fn right(&self) -> i32 {
        self.x + self.w
    }

    /// The bottom edge, which is not part of the rectangle.
    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }

    /// Whether the two share at least one pixel.
    pub fn overlaps(&self, other: &Rect) -> bool {
        self.w > 0
            && self.h > 0
            && other.w > 0
            && other.h > 0
            && self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    /// Whether `other` lies completely inside.
    pub fn contains(&self, other: &Rect) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    /// The same rectangle moved.
    pub const fn offset(&self, dx: i32, dy: i32) -> Self {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    /// The rectangle made smaller by `by` on every side.
    pub fn inset(&self, by: i32) -> Self {
        Rect::new(
            self.x + by,
            self.y + by,
            (self.w - 2 * by).max(0),
            (self.h - 2 * by).max(0),
        )
    }
}

/// A width and a height in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Size {
    /// The width.
    pub w: i32,
    /// The height.
    pub h: i32,
}

impl Size {
    /// A size.
    pub const fn new(w: i32, h: i32) -> Self {
        Size { w, h }
    }
}

/// A colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// The colour as Windows writes it: `0x00BBGGRR`.
    pub const fn colorref(self) -> u32 {
        (self.0 as u32) | ((self.1 as u32) << 8) | ((self.2 as u32) << 16)
    }

    /// The colour that Windows wrote as `0x00BBGGRR`.
    pub const fn from_colorref(value: u32) -> Self {
        Rgb(
            (value & 0xff) as u8,
            ((value >> 8) & 0xff) as u8,
            ((value >> 16) & 0xff) as u8,
        )
    }
}

/// Converts a length in pixels at 96 DPI to pixels at `dpi`.
pub fn scale(length: i32, dpi: u32) -> i32 {
    let dpi = i64::from(dpi.max(1));
    ((i64::from(length) * dpi + 48) / 96) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangles_that_touch_do_not_overlap() {
        let a = Rect::new(0, 0, 10, 10);
        assert!(!a.overlaps(&Rect::new(10, 0, 5, 5)));
        assert!(!a.overlaps(&Rect::new(0, 10, 5, 5)));
        assert!(a.overlaps(&Rect::new(9, 9, 5, 5)));
        assert!(!a.overlaps(&Rect::new(2, 2, 0, 5)), "an empty one");
    }

    #[test]
    fn colours_round_trip() {
        let colour = Rgb(0x12, 0x34, 0x56);
        assert_eq!(colour.colorref(), 0x0056_3412);
        assert_eq!(Rgb::from_colorref(colour.colorref()), colour);
    }

    #[test]
    fn lengths_scale_with_the_dpi() {
        assert_eq!(scale(12, 96), 12);
        assert_eq!(scale(12, 144), 18);
        assert_eq!(scale(7, 120), 9);
    }
}
