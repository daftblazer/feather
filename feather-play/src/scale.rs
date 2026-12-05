//! Where the game picture goes on the panel, and the scaler that puts it there.
//!
//! The picture fills the screen at the game's shape. The CPU scales it to the final size by
//! area coverage: every output pixel takes the colours of the source pixels it overlaps, in
//! proportion to the overlap. Pixels stay sharp (an output pixel inside one source pixel is an
//! exact copy) and edges do not shimmer when the scale is not a whole number. The display
//! hardware then shows the result 1:1.

use crate::pixfmt::{self, PixFmt};

/// A rectangle in screen pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// The largest rectangle with the game's aspect ratio that fits the screen, centred, rounded
/// to whole pixels.
pub fn target_rect(game: (u32, u32), screen: (u32, u32)) -> Rect {
    let (gw, gh) = (game.0.max(1) as u64, game.1.max(1) as u64);
    let (sw, sh) = (screen.0 as u64, screen.1 as u64);
    let round_div = |a: u64, b: u64| ((a + b / 2) / b) as u32;
    let (w, h) = if sw * gh <= sh * gw {
        (screen.0, round_div(gh * sw, gw).min(screen.1))
    } else {
        (round_div(gw * sh, gh).min(screen.0), screen.1)
    };
    Rect { x: (screen.0 - w) / 2, y: (screen.1 - h) / 2, w, h }
}

/// How one output column or row is made: `w0/256` of source pixel `i0` plus `w1/256` of `i1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tap {
    pub i0: u32,
    pub i1: u32,
    pub w0: u32,
    pub w1: u32,
}

/// The taps for scaling `src` pixels to `dst` pixels along one axis (`dst >= src`: an output
/// pixel spans less than one source pixel, so it crosses at most one pixel boundary).
pub fn taps(src: u32, dst: u32) -> Vec<Tap> {
    let (src, dst) = (src.max(1) as u64, dst.max(1) as u64);
    (0..dst)
        .map(|x| {
            // Work in units of 1/dst source pixels: output pixel x covers [x*src, (x+1)*src),
            // source pixel i covers [i*dst, (i+1)*dst).
            let (start, end) = (x * src, (x + 1) * src);
            let i = start / dst;
            let boundary = (i + 1) * dst;
            if end <= boundary || i + 1 >= src {
                Tap { i0: i as u32, i1: i as u32, w0: 256, w1: 0 }
            } else {
                let w0 = ((boundary - start) * 256 / src) as u32;
                Tap { i0: i as u32, i1: i as u32 + 1, w0, w1: 256 - w0 }
            }
        })
        .collect()
}

/// `a*w/256 + b*(256-w)/256` on the three colour channels at once.
#[inline]
fn blend(a: u32, b: u32, w: u32) -> u32 {
    let rb = ((a & 0xff_00ff) * w + (b & 0xff_00ff) * (256 - w)) >> 8 & 0xff_00ff;
    let g = ((a & 0xff00) * w + (b & 0xff00) * (256 - w)) >> 8 & 0xff00;
    rb | g
}

/// Scales frames of one game size to their place on the screen.
pub struct Scaler {
    game: (u32, u32),
    target: Rect,
    cols: Vec<Tap>,
    rows: Vec<Tap>,
    /// One converted source row.
    line: Vec<u32>,
    /// Every source row, already scaled to the target width.
    mid: Vec<u32>,
}

impl Scaler {
    pub fn new(game: (u32, u32), target: Rect) -> Scaler {
        Scaler {
            game,
            target,
            cols: taps(game.0, target.w),
            rows: taps(game.1, target.h),
            line: vec![0; game.0 as usize],
            mid: vec![0; (game.1 * target.w) as usize],
        }
    }

    pub fn game(&self) -> (u32, u32) {
        self.game
    }

    /// Scales `src` (tightly packed rows of the game's size) into `dst`, whose rows are `pitch`
    /// pixels apart, at the target rectangle. Nothing outside the rectangle is touched.
    pub fn scale(&mut self, fmt: PixFmt, src: &[u8], dst: &mut [u32], pitch: usize) {
        let (gw, tw) = (self.game.0 as usize, self.target.w as usize);
        let src_row = gw * fmt.bytes();
        // Horizontal pass, one source row at a time.
        for (y, mid) in self.mid.chunks_exact_mut(tw).enumerate() {
            pixfmt::row_to_u32(fmt, &src[y * src_row..(y + 1) * src_row], &mut self.line);
            for (o, t) in mid.iter_mut().zip(&self.cols) {
                let a = self.line[t.i0 as usize];
                *o = if t.w0 == 256 { a } else { blend(a, self.line[t.i1 as usize], t.w0) };
            }
        }
        // Vertical pass, straight into the screen buffer.
        for (dy, t) in self.rows.iter().enumerate() {
            let off = (self.target.y as usize + dy) * pitch + self.target.x as usize;
            let out = &mut dst[off..off + tw];
            let a = &self.mid[t.i0 as usize * tw..(t.i0 as usize + 1) * tw];
            if t.w0 == 256 {
                out.copy_from_slice(a);
            } else {
                let b = &self.mid[t.i1 as usize * tw..(t.i1 as usize + 1) * tw];
                for ((o, &p), &q) in out.iter_mut().zip(a).zip(b) {
                    *o = blend(p, q, t.w0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANEL: (u32, u32) = (640, 480);

    #[test]
    fn game_boy_rect() {
        assert_eq!(target_rect((160, 144), PANEL), Rect { x: 53, y: 0, w: 533, h: 480 });
    }

    #[test]
    fn advance_rect() {
        assert_eq!(target_rect((240, 160), PANEL), Rect { x: 0, y: 26, w: 640, h: 427 });
    }

    #[test]
    fn weights_sum_to_256_and_match_coverage() {
        for (src, dst) in [(160, 533), (144, 480), (240, 640), (160, 427)] {
            for (x, t) in taps(src, dst).iter().enumerate() {
                assert_eq!(t.w0 + t.w1, 256, "{src}->{dst} at {x}");
                // The exact left coverage: how much of [x*s, (x+1)*s) lies in pixel i0.
                let s = src as f64 / dst as f64;
                let (a, b) = (x as f64 * s, (x + 1) as f64 * s);
                let left = (b.min((t.i0 + 1) as f64) - a).max(0.0) / s;
                let got = if t.w1 == 0 { 1.0 } else { t.w0 as f64 / 256.0 };
                assert!((left.min(1.0) - got).abs() < 1.5 / 256.0, "{src}->{dst} at {x}: {left} vs {got}");
            }
        }
    }

    #[test]
    fn inside_one_pixel_copies_it() {
        let t = taps(160, 533);
        // Output pixel 0 lies wholly inside source pixel 0.
        assert_eq!(t[0], Tap { i0: 0, i1: 0, w0: 256, w1: 0 });
        // Every source pixel is at least 3 output pixels wide, so some outputs are pure copies.
        assert!(t.iter().filter(|t| t.w1 == 0).count() > 533 / 2);
    }

    #[test]
    fn step_blends_at_most_one_column() {
        let game = (240u32, 160u32);
        let target = target_rect(game, PANEL);
        let (a, b) = (0x20_40_60u32, 0xe0_c0_a0u32);
        // Left half colour a, right half colour b, as XRGB8888.
        let mut src = Vec::new();
        for _ in 0..game.1 {
            for x in 0..game.0 {
                src.extend_from_slice(&(if x < game.0 / 2 { a } else { b }).to_le_bytes());
            }
        }
        let mut dst = vec![0u32; (PANEL.0 * PANEL.1) as usize];
        Scaler::new(game, target).scale(PixFmt::Xrgb8888, &src, &mut dst, PANEL.0 as usize);
        let row = &dst[(target.y as usize + 100) * PANEL.0 as usize..][..PANEL.0 as usize];
        let odd = row.iter().filter(|&&p| p != a && p != b).count();
        assert!(odd <= 1, "{odd} blended columns");
        assert_eq!(row[0], a);
        assert_eq!(row[639], b);
        // Rows outside the rectangle stay untouched.
        assert_eq!(dst[0], 0);
    }
}
