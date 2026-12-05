//! The panel through KMS: one dumb buffer drawn on the CPU (messages and the hardware test), and the early panel switch-on handed to the player.

use drm::buffer::DrmFourcc;
use drm::control::{dumbbuffer::DumbBuffer, Device as _, connector, crtc, framebuffer};
use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, BorrowedFd};

use crate::Status;

struct Card(File);
impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Card {}
impl drm::control::Device for Card {}

pub struct Screen {
    card: Card,
    buf: DumbBuffer,
    _fb: framebuffer::Handle,
    width: usize,
    height: usize,
    pitch: usize,
}

/// The display wake() opened; handed out at once, while its own thread may still be switching
/// the panel on (DRM serialises that with whatever the new owner does next).
static WOKEN: std::sync::Mutex<Option<File>> = std::sync::Mutex::new(None);

/// Opens the display and switches the panel on (black) in the background: its power-up delays
/// then overlap the rest of the boot instead of the player's first mode-set.
pub fn wake() {
    let Ok(f) = OpenOptions::new().read(true).write(true).open("/dev/dri/card0") else { return };
    let Ok(dup) = f.try_clone() else { return };
    *WOKEN.lock().unwrap() = Some(f);
    // The same DRM file through a second descriptor, closed once the panel is on.
    std::thread::spawn(move || {
        let _ = Screen::setup(Card(dup));
    });
}

/// The display wake() opened (DRM master), without waiting for the panel; None if taken.
pub fn take_woken() -> Option<File> {
    WOKEN.lock().unwrap().take()
}

impl Screen {
    /// The display wake() switched on if still unused, else the first DRM card with a
    /// connected output (the GPU node has none).
    pub fn open() -> Result<Screen, String> {
        if let Some(f) = take_woken() {
            if let Ok(s) = Self::setup(Card(f)) {
                return Ok(s);
            }
        }
        Self::open_card()
    }

    fn open_card() -> Result<Screen, String> {
        let mut last = String::from("no /dev/dri/card*");
        for i in 0..4 {
            let path = format!("/dev/dri/card{i}");
            let Ok(f) = OpenOptions::new().read(true).write(true).open(&path) else { continue };
            match Self::setup(Card(f)) {
                Ok(s) => return Ok(s),
                Err(e) => last = format!("{path}: {e}"),
            }
        }
        Err(last)
    }

    fn setup(card: Card) -> Result<Screen, String> {
        let res = card.resource_handles().map_err(|e| format!("resources: {e}"))?;
        let (conn, mode) = res
            .connectors()
            .iter()
            .filter_map(|&c| card.get_connector(c, false).ok())
            .find(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
            .map(|c| (c.handle(), c.modes()[0]))
            .ok_or("no connected output")?;
        let crtc: crtc::Handle = {
            let info = card.get_connector(conn, false).map_err(|e| e.to_string())?;
            let enc = info
                .current_encoder()
                .or_else(|| info.encoders().first().copied())
                .ok_or("no encoder")?;
            let enc = card.get_encoder(enc).map_err(|e| e.to_string())?;
            *res.filter_crtcs(enc.possible_crtcs()).first().ok_or("no crtc")?
        };
        let (w, h) = mode.size();
        let buf = card
            .create_dumb_buffer((w as u32, h as u32), DrmFourcc::Xrgb8888, 32)
            .map_err(|e| format!("dumb buffer: {e}"))?;
        let fb = card.add_framebuffer(&buf, 24, 32).map_err(|e| format!("framebuffer: {e}"))?;
        card.set_crtc(crtc, Some(fb), (0, 0), &[conn], Some(mode)).map_err(|e| format!("set crtc: {e}"))?;
        let pitch = drm::buffer::Buffer::pitch(&buf) as usize / 4;
        Ok(Screen { card, buf, _fb: fb, width: w as usize, height: h as usize, pitch })
    }

    pub fn draw(&mut self, st: &Status) {
        let (w, h, pitch) = (self.width, self.height, self.pitch);
        let Ok(mut map) = self.card.map_dumb_buffer(&mut self.buf) else { return };
        let px: &mut [u32] = unsafe {
            let bytes = map.as_mut();
            std::slice::from_raw_parts_mut(bytes.as_mut_ptr() as *mut u32, bytes.len() / 4)
        };
        let mut c = Canvas { px, w, h, pitch };

        // Colour bars across the top third, a grey ramp under them, a white frame round the edge.
        const BARS: [u32; 8] = [0xffffff, 0xffff00, 0x00ffff, 0x00ff00, 0xff00ff, 0xff0000, 0x0000ff, 0x000000];
        let bar_h = h / 3;
        for x in 0..w {
            c.vline(x, 0, bar_h, BARS[x * 8 / w]);
            let g = (x * 255 / (w - 1)) as u32;
            c.vline(x, bar_h, bar_h + 24, g << 16 | g << 8 | g);
        }
        c.rect(0, bar_h + 24, w, h - bar_h - 24, 0x101418);
        c.rect(0, 0, w, 1, 0xffffff);
        c.rect(0, h - 1, w, 1, 0xffffff);
        c.rect(0, 0, 1, h, 0xffffff);
        c.rect(w - 1, 0, 1, h, 0xffffff);

        let mut y = bar_h + 36;
        let lines = [
            format!("FEATHER  {}x{}", w, h),
            format!("init {:.2}s  frame {:.2}s", st.boot, st.first_frame),
            format!("sound: {}", st.sound),
            format!("pressed: {}", st.last.join(" ")),
        ];
        let cols = (w - 24) / 16;
        for l in &lines {
            let chars: Vec<char> = l.chars().collect();
            for part in chars.chunks(cols) {
                c.text(12, y, &part.iter().collect::<String>(), 2, 0xe0e0e0);
                y += 22;
            }
        }
        let axes: Vec<String> = st.axes.iter().map(|(n, v)| format!("{n}:{v}")).collect();
        for chunk in axes.chunks(4) {
            c.text(12, y, &chunk.join("  "), 2, 0x80c0ff);
            y += 22;
        }
        c.text(12, h - 24, "SELECT+START: power off", 2, 0x808080);
    }

    /// A full-screen message: a large title, then detail lines (wrapped), and the power-off hint.
    pub fn message(&mut self, title: &str, lines: &[String]) {
        let (w, h, pitch) = (self.width, self.height, self.pitch);
        let Ok(mut map) = self.card.map_dumb_buffer(&mut self.buf) else { return };
        let px: &mut [u32] = unsafe {
            let bytes = map.as_mut();
            std::slice::from_raw_parts_mut(bytes.as_mut_ptr() as *mut u32, bytes.len() / 4)
        };
        let mut c = Canvas { px, w, h, pitch };
        c.rect(0, 0, w, h, 0x101418);
        let mut y = 24;
        for part in wrap(title, (w - 24) / 24) {
            c.text(12, y, &part, 3, 0xffd060);
            y += 32;
        }
        y += 16;
        for l in lines {
            for part in wrap(l, (w - 24) / 16) {
                if y + 16 > h - 32 {
                    break;
                }
                c.text(12, y, &part, 2, 0xe0e0e0);
                y += 22;
            }
        }
        c.text(12, h - 24, "SELECT+START: power off", 2, 0x808080);
    }
}

/// Cuts a line into pieces of at most `cols` characters.
fn wrap(s: &str, cols: usize) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    chars.chunks(cols.max(1)).map(|c| c.iter().collect()).collect()
}

struct Canvas<'a> {
    px: &'a mut [u32],
    w: usize,
    h: usize,
    pitch: usize,
}

impl Canvas<'_> {
    fn rect(&mut self, x: usize, y: usize, rw: usize, rh: usize, col: u32) {
        for yy in y..(y + rh).min(self.h) {
            let row = yy * self.pitch;
            for xx in x..(x + rw).min(self.w) {
                self.px[row + xx] = col;
            }
        }
    }

    fn vline(&mut self, x: usize, y0: usize, y1: usize, col: u32) {
        self.rect(x, y0, 1, y1 - y0, col);
    }

    /// 8x8 bitmap text, scaled; long lines are cut at the screen edge.
    fn text(&mut self, x: usize, y: usize, s: &str, scale: usize, col: u32) {
        use font8x8::UnicodeFonts;
        let step = 8 * scale;
        self.rect(x, y, self.w.saturating_sub(x + 4), step, 0x101418);
        for (i, ch) in s.chars().enumerate() {
            let cx = x + i * step;
            if cx + step > self.w {
                break;
            }
            let Some(glyph) = font8x8::BASIC_FONTS.get(ch) else { continue };
            for (row, bits) in glyph.iter().enumerate() {
                for bit in 0..8 {
                    if bits >> bit & 1 == 1 {
                        self.rect(cx + bit * scale, y + row * scale, scale, scale, col);
                    }
                }
            }
        }
    }
}
