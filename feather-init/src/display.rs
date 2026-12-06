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
/// The panel power-up wake() started, and the backlights it switched off again.
static WAKING: std::sync::Mutex<Option<std::thread::JoinHandle<Vec<String>>>> = std::sync::Mutex::new(None);
static DARK: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

const BACKLIGHTS: &str = "/sys/class/backlight";

/// Opens the display and switches the panel on (black) in the background: its power-up delays
/// then overlap the rest of the boot instead of the player's first mode-set. Its backlight, which
/// powering the panel up switches on, goes off again: the screen lights with the first game frame
/// (the player switches it on), and on the RG DS both screens light together for a DS game.
pub fn wake() {
    let Ok(f) = OpenOptions::new().read(true).write(true).open("/dev/dri/card0") else { return };
    let Ok(dup) = f.try_clone() else { return };
    *WOKEN.lock().unwrap() = Some(f);
    // Enabling the panel switches its backlight on, so the level goes to 0 first (a PWM backlight
    // at 0 is dark even when on) and comes back once the backlight is switched off again: nothing
    // lights up until the player shows a frame (an early version flickered the top screen).
    let levels = hold_dark();
    // The same DRM file through a second descriptor, closed once the panel is on.
    let t = std::thread::spawn(move || {
        let _ = Screen::setup(Card(dup));
        let lit: Vec<String> = backlight_names().into_iter().filter(|n| bl_power(n) == Some(0)).collect();
        for n in &lit {
            set_bl_power(n, false);
        }
        restore_levels(&levels);
        lit
    });
    *WAKING.lock().unwrap() = Some(t);
}

/// Each backlight's level, then every level set to 0.
fn hold_dark() -> Vec<(String, String)> {
    let levels: Vec<(String, String)> = backlight_names()
        .into_iter()
        .filter_map(|n| std::fs::read_to_string(format!("{BACKLIGHTS}/{n}/brightness")).ok().map(|l| (n, l.trim().to_string())))
        .collect();
    for (n, _) in &levels {
        let _ = std::fs::write(format!("{BACKLIGHTS}/{n}/brightness"), "0");
    }
    levels
}

fn restore_levels(levels: &[(String, String)]) {
    for (n, l) in levels {
        let _ = std::fs::write(format!("{BACKLIGHTS}/{n}/brightness"), l);
    }
}

/// The backlights wake() switched off, comma-separated (for the player's FEATHER_BACKLIGHTS),
/// once the panel power-up has finished. Waits for it; anything that sets a backlight level
/// calls this first, so it cannot light the screen in the middle of the power-up.
pub fn dark_backlights() -> String {
    // Held across the join: a second caller waits for the result instead of reading it early.
    let mut waking = WAKING.lock().unwrap();
    if let Some(t) = waking.take() {
        if let Ok(v) = t.join() {
            *DARK.lock().unwrap() = v;
        }
    }
    drop(waking);
    DARK.lock().unwrap().join(",")
}

/// Lights what wake() darkened (for feather-init's own screens).
pub fn light_dark() {
    for n in dark_backlights().split(',').filter(|n| !n.is_empty()) {
        set_bl_power(n, true);
    }
}

fn backlight_names() -> Vec<String> {
    std::fs::read_dir(BACKLIGHTS)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

fn bl_power(name: &str) -> Option<u32> {
    std::fs::read_to_string(format!("{BACKLIGHTS}/{name}/bl_power")).ok()?.trim().parse().ok()
}

/// FB_BLANK_UNBLANK (0) or FB_BLANK_POWERDOWN (4); the brightness level is untouched.
fn set_bl_power(name: &str, on: bool) {
    let _ = std::fs::write(format!("{BACKLIGHTS}/{name}/bl_power"), if on { "0" } else { "4" });
}

/// The display wake() opened (DRM master), without waiting for the panel; None if taken.
pub fn take_woken() -> Option<File> {
    WOKEN.lock().unwrap().take()
}

impl Screen {
    /// The display wake() switched on if still unused, else the first DRM card with a
    /// connected output (the GPU node has none).
    pub fn open() -> Result<Screen, String> {
        let s = Self::open_dark();
        light_dark();
        s
    }

    fn open_dark() -> Result<Screen, String> {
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
        let (conn, mode) = pick_output(
            res.connectors()
                .iter()
                .filter_map(|&c| card.get_connector(c, false).ok())
                .filter(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
                .map(|c| ((c.handle(), c.modes()[0]), crtc_rank(&card, &res, &c)))
                .collect(),
        )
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

/// Cuts a line into pieces of at most `cols` characters, at spaces where it can; a word longer
/// than a whole line is split.
fn wrap(s: &str, cols: usize) -> Vec<String> {
    let cols = cols.max(1);
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in s.split(' ') {
        let mut word: Vec<char> = word.chars().collect();
        while word.len() > cols {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            out.push(word.drain(..cols).collect());
        }
        let len = cur.chars().count();
        if len > 0 && len + 1 + word.len() > cols {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.extend(word);
    }
    out.push(cur);
    out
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
/// Where a connected connector's picture comes from, as the highest CRTC index its encoder can
/// use. The RG DS has two panels: the top one hangs off the second video port (vp1), the
/// bottom one off the first (vp0), so the highest rank is the top screen. One-panel devices
/// have one connected output and any rank picks it.
fn crtc_rank(card: &Card, res: &drm::control::ResourceHandles, conn: &connector::Info) -> usize {
    let enc = conn.current_encoder().or_else(|| conn.encoders().first().copied());
    let Some(enc) = enc.and_then(|e| card.get_encoder(e).ok()) else { return 0 };
    res.filter_crtcs(enc.possible_crtcs())
        .iter()
        .filter_map(|h| res.crtcs().iter().position(|c| c == h))
        .max()
        .unwrap_or(0)
}

/// The candidate with the highest rank (the first one on a tie).
fn pick_output<T>(candidates: Vec<(T, usize)>) -> Option<T> {
    let best = candidates.iter().map(|c| c.1).max()?;
    candidates.into_iter().find(|c| c.1 == best).map(|c| c.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_panel_is_the_highest_video_port() {
        assert_eq!(pick_output(vec![("bottom", 0), ("top", 1)]), Some("top"));
        assert_eq!(pick_output(vec![("top", 1), ("bottom", 0)]), Some("top"));
        assert_eq!(pick_output(vec![("only", 0)]), Some("only"));
        assert_eq!(pick_output(vec![("a", 0), ("b", 0)]), Some("a"));
        assert_eq!(pick_output::<&str>(vec![]), None);
    }

    #[test]
    fn wrap_breaks_at_spaces() {
        assert_eq!(wrap("Put a game card in and restart.", 12), ["Put a game", "card in and", "restart."]);
        assert_eq!(wrap("abcdefghij xy", 4), ["abcd", "efgh", "ij", "xy"]);
        assert_eq!(wrap("", 5), [""]);
        assert_eq!(wrap("fits", 4), ["fits"]);
    }
}
