//! The three pixel formats a libretro core may hand over, and conversion to XRGB8888.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PixFmt {
    /// 0RGB1555, 16 bit
    Xrgb1555,
    /// XRGB8888, 32 bit
    Xrgb8888,
    /// RGB565, 16 bit
    Rgb565,
}

impl PixFmt {
    /// From libretro's `retro_pixel_format` value.
    pub fn from_retro(v: u32) -> Option<PixFmt> {
        match v {
            0 => Some(PixFmt::Xrgb1555),
            1 => Some(PixFmt::Xrgb8888),
            2 => Some(PixFmt::Rgb565),
            _ => None,
        }
    }

    pub fn bytes(self) -> usize {
        match self {
            PixFmt::Xrgb8888 => 4,
            _ => 2,
        }
    }
}

/// One pixel of any format as 0xRRGGBB.
pub fn to_rgb(fmt: PixFmt, px: &[u8]) -> u32 {
    let expand = |v: u32, bits: u32| (v << (8 - bits)) | (v >> (2 * bits - 8));
    match fmt {
        PixFmt::Xrgb8888 => u32::from_le_bytes([px[0], px[1], px[2], 0]),
        PixFmt::Rgb565 => {
            let v = u16::from_le_bytes([px[0], px[1]]) as u32;
            expand(v >> 11, 5) << 16 | expand((v >> 5) & 63, 6) << 8 | expand(v & 31, 5)
        }
        PixFmt::Xrgb1555 => {
            let v = u16::from_le_bytes([px[0], px[1]]) as u32;
            expand((v >> 10) & 31, 5) << 16 | expand((v >> 5) & 31, 5) << 8 | expand(v & 31, 5)
        }
    }
}

/// Converts one row to 0x00RRGGBB words.
pub fn row_to_u32(fmt: PixFmt, src: &[u8], dst: &mut [u32]) {
    let n = fmt.bytes();
    for (s, d) in src.chunks_exact(n).zip(dst.iter_mut()) {
        *d = to_rgb(fmt, s) & 0xff_ffff;
    }
}

/// One pixel as (r, g, b).
pub fn rgb(fmt: PixFmt, px: &[u8]) -> [u8; 3] {
    let v = to_rgb(fmt, px);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb565_extremes() {
        assert_eq!(rgb(PixFmt::Rgb565, &0xffffu16.to_le_bytes()), [255, 255, 255]);
        assert_eq!(rgb(PixFmt::Rgb565, &0xf800u16.to_le_bytes()), [255, 0, 0]);
        assert_eq!(rgb(PixFmt::Rgb565, &0x001fu16.to_le_bytes()), [0, 0, 255]);
    }

    #[test]
    fn xrgb1555_green() {
        assert_eq!(rgb(PixFmt::Xrgb1555, &0x03e0u16.to_le_bytes()), [0, 255, 0]);
    }
}
