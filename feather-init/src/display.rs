//! The panel through KMS: one dumb buffer drawn on the CPU (messages and the hardware test), and the early panel switch-on handed to the player.

use drm::buffer::DrmFourcc;
use drm::control::{atomic::AtomicModeReq, dumbbuffer::DumbBuffer, property, AtomicCommitFlags, Device as _, connector, crtc, framebuffer, plane};
use drm::{ClientCapability, Device as _};
use std::collections::HashMap;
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
/// The rate the woken panels really refresh at, when panel_rate tuned their mode: the player
/// gets it (FEATHER_REFRESH_HZ), since a mode's own timings show the clock asked for, not the real one.
static REAL_HZ: std::sync::OnceLock<f64> = std::sync::OnceLock::new();

pub fn real_refresh_hz() -> Option<f64> {
    REAL_HZ.get().copied()
}

/// Opens the display and switches the top panel on (black) without waiting: its power-up delays
/// then overlap the rest of the boot instead of the player's first mode-set. Every backlight
/// level goes to 0 first: enabling a panel switches its backlight on, and at level 0 a PWM
/// backlight stays dark. Whoever shows the first picture sets the levels (the player with its
/// first frame, from FEATHER_BACKLIGHTS; feather-init's own screens in Screen::open), so both
/// RG DS screens light together and nothing flashes.
pub fn wake() {
    for n in crate::system::backlight_names() {
        let _ = std::fs::write(format!("/sys/class/backlight/{n}/brightness"), "0");
    }
    let Ok(f) = OpenOptions::new().read(true).write(true).open("/dev/dri/card0") else { return };
    if let Ok(dup) = f.try_clone() {
        let card = Card(dup);
        if let Err(e) = wake_outputs(&card, true) {
            crate::log(&format!("feather-init: panel wake: {e}"));
        }
    }
    *WOKEN.lock().unwrap() = Some(f);
}

/// The other panel (the RG DS's bottom one) switched on the same way, for a DS game; nothing on a
/// one-panel device. A game for one screen never powers the second panel at all.
pub fn wake_second() {
    let Some(dup) = WOKEN.lock().unwrap().as_ref().and_then(|f| f.try_clone().ok()) else { return };
    if let Err(e) = wake_outputs(&Card(dup), false) {
        crate::log(&format!("feather-init: second panel wake: {e}"));
    }
}

/// Switches on, black, the connected output with the highest video port (`top`), or every other
/// connected output that is still off. Non-blocking atomic commits: each returns at once and the
/// panel powers up in a kernel worker. A legacy SETCRTC holds every mode-set lock for the whole
/// power-up (~0.55 s of fixed delays per RG DS panel), so two panels woke one after the other;
/// commits on separate CRTCs power them up side by side. The player's own first mode-set (same
/// mode) waits for these and then only swaps the buffer.
fn wake_outputs(card: &Card, top: bool) -> Result<(), String> {
    card.set_client_capability(ClientCapability::Atomic, true).map_err(|e| format!("atomic: {e}"))?;
    let r = wake_outputs_atomic(card, top);
    // The descriptor goes to the player, which uses the legacy calls: leave it as it was.
    let _ = card.set_client_capability(ClientCapability::Atomic, false);
    r
}

fn wake_outputs_atomic(card: &Card, top: bool) -> Result<(), String> {
    let res = card.resource_handles().map_err(|e| format!("resources: {e}"))?;
    let outputs: Vec<(connector::Info, usize)> = res
        .connectors()
        .iter()
        .filter_map(|&c| card.get_connector(c, false).ok())
        .filter(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
        .map(|c| {
            let rank = crtc_rank(card, &res, &c);
            (c, rank)
        })
        .collect();
    let chosen: Vec<connector::Info> = if top {
        pick_output(outputs).into_iter().collect()
    } else {
        // Every output not yet driven (the top one is: its connector already has a CRTC).
        outputs
            .into_iter()
            .map(|o| o.0)
            .filter(|c| prop_value(card, c.handle(), "CRTC_ID").unwrap_or(0) == 0)
            .collect()
    };
    // CRTCs in use, or claimed by an earlier output in this pass.
    let mut taken: Vec<crtc::Handle> = res
        .crtcs()
        .iter()
        .copied()
        .filter(|&c| card.get_crtc(c).map(|i| i.mode().is_some()).unwrap_or(false))
        .collect();
    for conn in chosen {
        let enc = conn
            .current_encoder()
            .or_else(|| conn.encoders().first().copied())
            .ok_or("no encoder")?;
        let enc = card.get_encoder(enc).map_err(|e| e.to_string())?;
        let Some(crtc) = res.filter_crtcs(enc.possible_crtcs()).into_iter().find(|c| !taken.contains(c)) else {
            return Err("no free crtc".into());
        };
        taken.push(crtc);
        commit_black(card, &res, &conn, crtc)?;
    }
    Ok(())
}

/// One output on, showing a black buffer (dumb buffers start zeroed), without waiting for it.
fn commit_black(card: &Card, res: &drm::control::ResourceHandles, conn: &connector::Info, crtc: crtc::Handle) -> Result<(), String> {
    let (mode, real_hz) = crate::panel_rate::tune(conn.modes()[0]);
    if let Some(hz) = real_hz {
        let _ = REAL_HZ.set(hz);
        crate::log(&format!("feather-init: panel mode {}x{} total, {hz:.4} Hz", mode.hsync().2, mode.vsync().2));
    }
    let (w, h) = mode.size();
    let buf = card
        .create_dumb_buffer((w as u32, h as u32), DrmFourcc::Xrgb8888, 32)
        .map_err(|e| format!("dumb buffer: {e}"))?;
    let fb = card.add_framebuffer(&buf, 24, 32).map_err(|e| format!("framebuffer: {e}"))?;
    // A plain handle: the buffer lives as long as the DRM file, which goes to the player.
    let plane = primary_plane(card, res, crtc).ok_or("no primary plane")?;
    let blob = card.create_property_blob(&mode).map_err(|e| format!("mode blob: {e}"))?;
    let cp = props(card, conn.handle())?;
    let kp = props(card, crtc)?;
    let pp = props(card, plane)?;
    let get = |m: &HashMap<String, property::Handle>, n: &str| m.get(n).copied().ok_or(format!("no {n} property"));
    let mut req = AtomicModeReq::new();
    req.add_property(conn.handle(), get(&cp, "CRTC_ID")?, property::Value::CRTC(Some(crtc)));
    req.add_property(crtc, get(&kp, "MODE_ID")?, blob);
    req.add_property(crtc, get(&kp, "ACTIVE")?, property::Value::Boolean(true));
    req.add_property(plane, get(&pp, "FB_ID")?, property::Value::Framebuffer(Some(fb)));
    req.add_property(plane, get(&pp, "CRTC_ID")?, property::Value::CRTC(Some(crtc)));
    for (n, v) in [("SRC_X", 0u64), ("SRC_Y", 0), ("SRC_W", (w as u64) << 16), ("SRC_H", (h as u64) << 16), ("CRTC_W", w as u64), ("CRTC_H", h as u64)] {
        req.add_property(plane, get(&pp, n)?, property::Value::UnsignedRange(v));
    }
    for n in ["CRTC_X", "CRTC_Y"] {
        req.add_property(plane, get(&pp, n)?, property::Value::SignedRange(0));
    }
    card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET | AtomicCommitFlags::NONBLOCK, req)
        .map_err(|e| format!("commit: {e}"))
}

/// The primary plane that can show `crtc`.
fn primary_plane(card: &Card, res: &drm::control::ResourceHandles, crtc: crtc::Handle) -> Option<plane::Handle> {
    const PRIMARY: u64 = 1; // DRM_PLANE_TYPE_PRIMARY
    card.plane_handles().ok()?.into_iter().find(|&p| {
        let Ok(info) = card.get_plane(p) else { return false };
        res.filter_crtcs(info.possible_crtcs()).contains(&crtc)
            && info.crtc().is_none_or(|c| c == crtc)
            && prop_value(card, p, "type") == Some(PRIMARY)
    })
}

fn props<H: drm::control::ResourceHandle>(card: &Card, h: H) -> Result<HashMap<String, property::Handle>, String> {
    let set = card.get_properties(h).map_err(|e| format!("properties: {e}"))?;
    let (ids, _) = set.as_props_and_values();
    Ok(ids
        .iter()
        .filter_map(|&id| card.get_property(id).ok().map(|i| (i.name().to_string_lossy().into_owned(), id)))
        .collect())
}

fn prop_value<H: drm::control::ResourceHandle>(card: &Card, h: H, name: &str) -> Option<u64> {
    let set = card.get_properties(h).ok()?;
    let (ids, vals) = set.as_props_and_values();
    ids.iter()
        .zip(vals)
        .find(|(id, _)| card.get_property(**id).map(|i| i.name().to_bytes() == name.as_bytes()).unwrap_or(false))
        .map(|(_, v)| *v)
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
        crate::system::light_screens();
        s
    }

    /// Like `open`, but the woken display stays available to the player afterwards: the screen
    /// shares it (a dup of the same open file, so the DRM master stays) instead of taking it.
    /// For the charge screen shown before a game starts.
    pub fn open_shared() -> Result<Screen, String> {
        let dup = WOKEN.lock().unwrap().as_ref().and_then(|f| f.try_clone().ok());
        let s = match dup.map(|f| Self::setup(Card(f))) {
            Some(Ok(s)) => Ok(s),
            _ => Self::open_card(),
        };
        crate::system::light_screens();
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
