//! The panels through KMS: per panel three full-screen XRGB8888 dumb buffers, flipped on the
//! primary plane with atomic commits, 1:1 (the display hardware does no scaling; the picture is
//! drawn at its final size by the CPU).
//!
//! One panel (the GB/GBA players) or two (the DS: top and bottom, one card). A panel hands out a
//! free buffer (`begin`), takes it back (`end`) and flips to it at the next vblank, or after the
//! flip still pending (one flip per CRTC at a time); the wait for a free buffer is the vblank
//! pacing. The backlights go on once every panel shows a game frame.

use drm::buffer::{Buffer as _, DrmFourcc};
use drm::control::{
    AtomicCommitFlags, Device as _, Event, Mode, ResourceHandle, ResourceHandles, atomic::AtomicModeReq, connector, crtc,
    dumbbuffer::DumbBuffer, framebuffer, plane, property,
};
use drm::{ClientCapability, Device as _};
use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};

/// The DS panels' mode: both are 640x480 (the DS screens at 2.5x).
pub const DS_PANEL: (u32, u32) = (640, 480);
const BUFS: usize = 3;
/// A flip that has not completed after this long means the display is stuck.
const STUCK_MS: i32 = 1000;
/// Flips between the lines that report the measured flip rate (about ten seconds at 60 Hz).
const REPORT_EVERY: u32 = 600;

struct Card(File);
impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Card {}
impl drm::control::Device for Card {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Free,
    Drawing,
    Shown,
    Pending,
    Queued,
}

struct Buf {
    db: DumbBuffer,
    fb: framebuffer::Handle,
    /// The whole buffer, mapped for good (the mapping is unmapped in `Drop`).
    px: *mut u32,
    len: usize,
    state: State,
}

/// Property ids the commits use.
struct Props {
    conn_crtc_id: property::Handle,
    mode_id: property::Handle,
    active: property::Handle,
    fb_id: property::Handle,
    plane_crtc_id: property::Handle,
    /// SRC_X, SRC_Y, SRC_W, SRC_H, CRTC_X, CRTC_Y, CRTC_W, CRTC_H
    geom: [property::Handle; 8],
}

struct Panel {
    crtc: crtc::Handle,
    conn: connector::Handle,
    plane: plane::Handle,
    mode: Mode,
    mode_blob: u64,
    props: Props,
    size: (u32, u32),
    pitch_px: usize,
    bufs: Vec<Buf>,
    /// The buffer being drawn, shown, in flight, and waiting for the one in flight.
    drawing: Option<usize>,
    shown: Option<usize>,
    pending: Option<usize>,
    queued: Option<usize>,
    dead: bool,
    /// A frame after the black set-up buffer has reached the screen.
    game_shown: bool,
    flips: u32,
    last_report: f64,
}

/// Which panels a player drives.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// The one connected output.
    One,
    /// The DS: two connected 640x480 panels on separate CRTCs, top and bottom.
    TopBottom,
}

pub struct Kms {
    card: Card,
    panels: Vec<Panel>,
    refresh_hz: f64,
    lit: bool,
}

// SAFETY: the buffer mappings are only touched through `&mut Kms` (or the pointers `begin` hands
// out to the owner), so moving the whole display from the thread that opened it is sound.
unsafe impl Send for Kms {}

fn prop_ids<H: ResourceHandle, const N: usize>(card: &Card, h: H, names: [&str; N]) -> Result<[property::Handle; N], String> {
    let map = card.get_properties(h).and_then(|p| p.as_hashmap(card)).map_err(|e| format!("properties: {e}"))?;
    let mut out = Vec::with_capacity(N);
    for n in names {
        out.push(map.get(n).ok_or(format!("no property {n}"))?.handle());
    }
    Ok(out.try_into().unwrap())
}

/// The CRTCs a connector's encoders can drive, as a bit mask of indices into the card's list.
fn possible_mask(card: &Card, res: &ResourceHandles, conn: &connector::Info) -> u32 {
    let encoders = conn.encoders().iter().copied().chain(conn.current_encoder());
    let mut mask = 0;
    for enc in encoders.filter_map(|e| card.get_encoder(e).ok()) {
        for h in res.filter_crtcs(enc.possible_crtcs()) {
            mask |= res.crtcs().iter().position(|c| *c == h).map_or(0, |i| 1u32 << i);
        }
    }
    mask
}

impl Kms {
    /// Opens the card, finds the panels and switches them on (black) before this returns.
    /// feather-init passes the DRM file down (FEATHER_DRM_FD) when it already woke the panels.
    pub fn open(layout: Layout) -> Result<Kms, String> {
        let mut last = String::from("no /dev/dri/card*");
        let mut inherited = String::new();
        if let Some(fd) = std::env::var("FEATHER_DRM_FD").ok().and_then(|v| v.parse::<i32>().ok()).filter(|&fd| fd > 2) {
            use std::os::fd::FromRawFd;
            // SAFETY: the descriptor was inherited for exactly this and nothing else owns it.
            let f = unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                File::from_raw_fd(fd)
            };
            match Self::setup(Card(f), layout) {
                Ok(k) => return Ok(k),
                Err(e) => inherited = format!("inherited display (fd {fd}): {e}; "),
            }
        }
        for i in 0..4 {
            let path = format!("/dev/dri/card{i}");
            let Ok(f) = OpenOptions::new().read(true).write(true).open(&path) else { continue };
            match Self::setup(Card(f), layout) {
                Ok(k) => return Ok(k),
                Err(e) => last = format!("{path}: {e}"),
            }
        }
        Err(format!("{inherited}{last}"))
    }

    fn setup(card: Card, layout: Layout) -> Result<Kms, String> {
        card.set_client_capability(ClientCapability::UniversalPlanes, true).map_err(|e| format!("planes: {e}"))?;
        card.set_client_capability(ClientCapability::Atomic, true).map_err(|e| format!("atomic: {e}"))?;
        let res = card.resource_handles().map_err(|e| format!("resources: {e}"))?;
        let outputs = match layout {
            Layout::One => vec![Self::pick_single(&card, &res)?],
            Layout::TopBottom => Self::pick_dual(&card, &res)?.to_vec(),
        };
        let mut panels = Vec::new();
        let mut kept_woken_mode = false;
        for (i, (conn, crtc, mode)) in outputs.into_iter().enumerate() {
            // A panel feather-init already switched on keeps its mode (it may have tuned the
            // blanking for the game rate, see feather-init's panel_rate): the same mode again is
            // no mode-set, a different one would power-cycle the panel.
            let woken = card.get_crtc(crtc).ok().and_then(|c| c.mode()).filter(|m| m.size() == mode.size());
            kept_woken_mode |= i == 0 && woken.is_some();
            panels.push(Panel::open(&card, &res, conn, crtc, woken.unwrap_or(mode))?);
        }
        let mode = panels[0].mode;
        let (_, _, htotal) = mode.hsync();
        let (_, _, vtotal) = mode.vsync();
        // The mode's timings give the clock asked for; feather-init knows the real one for a tuned panel.
        let told = std::env::var("FEATHER_REFRESH_HZ").ok().and_then(|v| v.parse::<f64>().ok()).filter(|_| kept_woken_mode);
        let refresh_hz = told.unwrap_or(mode.clock() as f64 * 1000.0 / (htotal as f64 * vtotal as f64).max(1.0));
        let kms = Kms { card, panels, refresh_hz: if refresh_hz > 20.0 { refresh_hz } else { 60.0 }, lit: false };
        if layout == Layout::TopBottom {
            eprintln!(
                "feather-play: top panel connector {} crtc {}, bottom connector {} crtc {}, {}x{} at {:.2} Hz",
                u32::from(kms.panels[0].conn),
                u32::from(kms.panels[0].crtc),
                u32::from(kms.panels[1].conn),
                u32::from(kms.panels[1].crtc),
                DS_PANEL.0,
                DS_PANEL.1,
                kms.refresh_hz
            );
        }
        Ok(kms)
    }

    /// The connected output with the highest CRTC rank (on one-panel devices the only one), at
    /// its preferred mode.
    fn pick_single(card: &Card, res: &ResourceHandles) -> Result<(connector::Handle, crtc::Handle, Mode), String> {
        let ranked = res
            .connectors()
            .iter()
            .filter_map(|&c| card.get_connector(c, false).ok())
            .filter(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
            .map(|c| {
                let mask = possible_mask(card, res, &c);
                ((c.handle(), c.modes()[0], c.current_encoder().or_else(|| c.encoders().first().copied())), crtc_rank(mask, res.crtcs().len()))
            })
            .collect();
        let (conn, mode, enc) = pick_output(ranked).ok_or("no connected output")?;
        let enc = card.get_encoder(enc.ok_or("no encoder")?).map_err(|e| e.to_string())?;
        let crtc = *res.filter_crtcs(enc.possible_crtcs()).first().ok_or("no crtc")?;
        Ok((conn, crtc, mode))
    }

    fn pick_dual(card: &Card, res: &ResourceHandles) -> Result<[(connector::Handle, crtc::Handle, Mode); 2], String> {
        let mut cands = Vec::new();
        for &c in res.connectors() {
            let Ok(info) = card.get_connector(c, false) else { continue };
            if info.state() != connector::State::Connected {
                continue;
            }
            let Some(mode) = info.modes().iter().find(|m| m.size() == (DS_PANEL.0 as u16, DS_PANEL.1 as u16)).copied() else { continue };
            cands.push((c, mode, possible_mask(card, res, &info)));
        }
        let masks: Vec<u32> = cands.iter().map(|c| c.2).collect();
        let pick = pick_panels(&masks, res.crtcs().len())
            .ok_or_else(|| format!("needs two connected {}x{} panels on separate CRTCs", DS_PANEL.0, DS_PANEL.1))?;
        Ok([
            (cands[pick.top].0, res.crtcs()[pick.top_crtc], cands[pick.top].1),
            (cands[pick.bottom].0, res.crtcs()[pick.bottom_crtc], cands[pick.bottom].1),
        ])
    }

    /// The first panel's refresh rate from its mode timings (the pace of the game).
    pub fn refresh_hz(&self) -> f64 {
        self.refresh_hz
    }

    pub fn size(&self, panel: usize) -> (u32, u32) {
        self.panels[panel].size
    }

    pub fn pitch_px(&self, panel: usize) -> usize {
        self.panels[panel].pitch_px
    }

    /// A buffer no flip is using, waiting for the flip that frees one if need be. None when the
    /// display is gone. The buffer stays valid until `end`.
    pub fn begin(&mut self, panel: usize) -> Option<&mut [u32]> {
        if self.panels[panel].dead {
            return None;
        }
        self.pump(false);
        loop {
            if let Some(i) = self.panels[panel].free_buf() {
                return Some(self.panels[panel].take(i));
            }
            // All taken: the wait for the pending flip is the vblank pacing.
            if self.panels[panel].pending.is_none() {
                eprintln!("feather-play: no free display buffer");
                self.panels[panel].dead = true;
                return None;
            }
            if !self.pump(true) || self.panels[panel].dead {
                self.panels[panel].dead = true;
                return None;
            }
        }
    }

    /// Like `begin`, but None at once while a flip is still pending (the caller drops the frame:
    /// the emulator never waits for video).
    pub fn try_begin(&mut self, panel: usize) -> Option<&mut [u32]> {
        self.pump(false);
        let p = &mut self.panels[panel];
        if p.dead || p.pending.is_some() {
            return None;
        }
        let i = p.free_buf()?;
        Some(p.take(i))
    }

    /// Hands the buffer from `begin` to the display.
    pub fn end(&mut self, panel: usize) {
        let p = &mut self.panels[panel];
        let Some(i) = p.drawing.take() else { return };
        if p.dead {
            return;
        }
        if p.pending.is_some() {
            p.bufs[i].state = State::Queued;
            p.queued = Some(i);
            return;
        }
        self.flip(panel, i);
    }

    /// Clears every buffer that is not in flight to black.
    pub fn clear(&mut self, panel: usize) {
        for b in &mut self.panels[panel].bufs {
            if matches!(b.state, State::Free | State::Shown) {
                // SAFETY: the buffer is mapped for its whole length, and none of the display
                // paths hands out a slice of it outside `begin`..`end`.
                unsafe { std::slice::from_raw_parts_mut(b.px, b.len) }.fill(0);
            }
        }
    }

    /// Waits for the flip in flight (at most `timeout_ms`). False at once when none is pending.
    pub fn wait_flip(&mut self, panel: usize, timeout_ms: i32) -> bool {
        if self.panels[panel].pending.is_none() {
            return false;
        }
        self.poll(timeout_ms);
        self.pump(false);
        true
    }

    /// Lets the flips in flight finish.
    pub fn settle(&mut self) {
        for _ in 0..4 {
            if self.panels.iter().all(|p| p.pending.is_none()) || !self.pump(true) {
                break;
            }
        }
    }

    fn poll(&self, timeout_ms: i32) -> bool {
        let mut pfd = libc::pollfd { fd: self.card.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        let r = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        r > 0 && pfd.revents & libc::POLLIN != 0
    }

    /// Reads the finished-flip events; waits for one (at most a second) when `block`. False on a
    /// stuck display.
    fn pump(&mut self, block: bool) -> bool {
        if !self.poll(if block { STUCK_MS } else { 0 }) {
            if block {
                eprintln!("feather-play: no page flip completed in 1 s");
            }
            return !block;
        }
        let Ok(events) = self.card.receive_events() else { return true };
        for ev in events {
            if let Event::PageFlip(e) = ev {
                if let Some(i) = self.panels.iter().position(|p| p.crtc == e.crtc) {
                    self.retire(i);
                }
            }
        }
        true
    }

    fn flip(&mut self, panel: usize, i: usize) {
        let p = &mut self.panels[panel];
        let mut req = AtomicModeReq::new();
        req.add_raw_property(p.plane.into(), p.props.fb_id, u32::from(p.bufs[i].fb) as u64);
        if let Err(e) = self.card.atomic_commit(AtomicCommitFlags::PAGE_FLIP_EVENT | AtomicCommitFlags::NONBLOCK, req) {
            eprintln!("feather-play: page flip: {e}");
            p.bufs[i].state = State::Free;
            p.dead = true;
            return;
        }
        p.bufs[i].state = State::Pending;
        p.pending = Some(i);
        if panel == 0 {
            p.note_flip();
        }
        yield_to_kernel();
    }

    fn retire(&mut self, panel: usize) {
        let p = &mut self.panels[panel];
        let Some(done) = p.pending.take() else { return };
        if let Some(old) = p.shown {
            p.bufs[old].state = State::Free;
        }
        p.shown = Some(done);
        p.bufs[done].state = State::Shown;
        p.game_shown = true;
        if let Some(q) = p.queued.take() {
            self.flip(panel, q);
        }
        if !self.lit && self.panels.iter().all(|p| p.game_shown) {
            self.lit = true;
            light_backlights();
            eprintln!("feather-play: screens lit at {:.3}s since power-on", crate::since_power_on());
        }
    }
}

/// feather-init keeps every screen at level 0 until there is a game frame to show; the levels it
/// set aside (FEATHER_BACKLIGHTS, `name=level,...`) are written once all panels show the game.
fn light_backlights() {
    for (name, level) in std::env::var("FEATHER_BACKLIGHTS").unwrap_or_default().split(',').filter_map(|e| e.split_once('=')) {
        if !name.is_empty() && !name.contains('/') {
            let _ = std::fs::write(format!("/sys/class/backlight/{name}/brightness"), level);
        }
    }
}

/// The flip is applied by a kernel worker queued on this core. Under a real-time thread that
/// keeps the core for the whole frame it does not run before the next vblank, and every flip then
/// takes two refreshes. One yield as a normal task lets it write the flip now (DSperate's
/// display_drm.cpp).
fn yield_to_kernel() {
    // SAFETY: plain scheduler calls on the current thread; the policy is restored right away.
    unsafe {
        let policy = libc::sched_getscheduler(0);
        if policy != libc::SCHED_RR && policy != libc::SCHED_FIFO {
            return;
        }
        let mut sp: libc::sched_param = std::mem::zeroed();
        if libc::sched_getparam(0, &mut sp) != 0 {
            return;
        }
        let zero: libc::sched_param = std::mem::zeroed();
        if libc::sched_setscheduler(0, libc::SCHED_OTHER, &zero) == 0 {
            libc::sched_yield();
            libc::sched_setscheduler(0, policy, &sp);
        }
    }
}

impl Panel {
    fn open(card: &Card, res: &ResourceHandles, conn: connector::Handle, crtc: crtc::Handle, mode: Mode) -> Result<Panel, String> {
        // The primary plane of that CRTC: the plane whose "type" property is 1.
        let mut found = None;
        for p in card.plane_handles().map_err(|e| e.to_string())? {
            let info = card.get_plane(p).map_err(|e| e.to_string())?;
            if !res.filter_crtcs(info.possible_crtcs()).contains(&crtc) {
                continue;
            }
            let props = card.get_properties(p).map_err(|e| e.to_string())?;
            let is_primary = props.iter().any(|(&h, &v)| v == 1 && card.get_property(h).is_ok_and(|i| i.name().to_bytes() == b"type"));
            if is_primary {
                found = Some(p);
                break;
            }
        }
        let plane = found.ok_or("no primary plane")?;
        let [conn_crtc_id] = prop_ids(card, conn, ["CRTC_ID"])?;
        let [mode_id, active] = prop_ids(card, crtc, ["MODE_ID", "ACTIVE"])?;
        let [fb_id, plane_crtc_id, sx, sy, sw, sh, cx, cy, cw, ch] =
            prop_ids(card, plane, ["FB_ID", "CRTC_ID", "SRC_X", "SRC_Y", "SRC_W", "SRC_H", "CRTC_X", "CRTC_Y", "CRTC_W", "CRTC_H"])?;
        let blob = card.create_property_blob(&mode).map_err(|e| format!("mode blob: {e}"))?;
        let (w, h) = mode.size();
        let mut p = Panel {
            crtc,
            conn,
            plane,
            mode,
            mode_blob: blob.into(),
            props: Props { conn_crtc_id, mode_id, active, fb_id, plane_crtc_id, geom: [sx, sy, sw, sh, cx, cy, cw, ch] },
            size: (w as u32, h as u32),
            pitch_px: 0,
            bufs: Vec::new(),
            drawing: None,
            shown: None,
            pending: None,
            queued: None,
            dead: false,
            game_shown: false,
            flips: 0,
            last_report: 0.0,
        };
        for _ in 0..BUFS {
            let mut db = card.create_dumb_buffer(p.size, DrmFourcc::Xrgb8888, 32).map_err(|e| format!("dumb buffer: {e}"))?;
            let fb = card.add_framebuffer(&db, 24, 32).map_err(|e| format!("framebuffer: {e}"))?;
            p.pitch_px = db.pitch() as usize / 4;
            let mut map = card.map_dumb_buffer(&mut db).map_err(|e| format!("map dumb buffer: {e}"))?;
            let bytes = map.as_mut();
            let (px, len) = (bytes.as_mut_ptr() as *mut u32, bytes.len() / 4);
            // The mapping stays for the buffer's life: the pointer is handed out for drawing
            // (the DS core scales into it for a whole frame).
            std::mem::forget(map);
            // SAFETY: freshly mapped, page aligned, `len` pixels long.
            unsafe { std::slice::from_raw_parts_mut(px, len) }.fill(0);
            p.bufs.push(Buf { db, fb, px, len, state: State::Free });
        }
        // Switch the panel on, black, with the first buffer showing. A mode set with the same
        // mode on a panel feather-init already woke changes nothing the panel would notice.
        let mut r = AtomicModeReq::new();
        r.add_raw_property(conn.into(), p.props.conn_crtc_id, u32::from(crtc) as u64);
        r.add_raw_property(crtc.into(), p.props.mode_id, p.mode_blob);
        r.add_raw_property(crtc.into(), p.props.active, 1);
        r.add_raw_property(plane.into(), p.props.fb_id, u32::from(p.bufs[0].fb) as u64);
        r.add_raw_property(plane.into(), p.props.plane_crtc_id, u32::from(crtc) as u64);
        let (w, h) = (p.size.0 as u64, p.size.1 as u64);
        for (prop, v) in p.props.geom.iter().zip([0, 0, w << 16, h << 16, 0, 0, w, h]) {
            r.add_raw_property(plane.into(), *prop, v);
        }
        card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, r).map_err(|e| format!("modeset: {e}"))?;
        p.bufs[0].state = State::Shown;
        p.shown = Some(0);
        Ok(p)
    }

    fn free_buf(&self) -> Option<usize> {
        self.bufs.iter().position(|b| b.state == State::Free)
    }

    fn take(&mut self, i: usize) -> &mut [u32] {
        self.bufs[i].state = State::Drawing;
        self.drawing = Some(i);
        // SAFETY: the buffer is mapped for its whole length and, in the Drawing state, neither
        // the display nor another slice uses it.
        unsafe { std::slice::from_raw_parts_mut(self.bufs[i].px, self.bufs[i].len) }
    }

    /// Counts the flips: logs the first, then one line per `REPORT_EVERY` with the measured rate
    /// since the previous line (the mode's nominal rate and the real one can differ).
    fn note_flip(&mut self) {
        self.flips += 1;
        if self.flips != 1 && self.flips % REPORT_EVERY != 0 {
            return;
        }
        let now = crate::since_power_on();
        if self.flips == 1 {
            eprintln!("feather-play: page flip 1 at {now:.3}s since power-on");
        } else {
            eprintln!(
                "feather-play: page flip {} at {now:.3}s, {:.2} flips/s per panel since the last report",
                self.flips,
                REPORT_EVERY as f64 / (now - self.last_report)
            );
        }
        self.last_report = now;
    }
}

impl Drop for Kms {
    fn drop(&mut self) {
        self.settle();
        for p in &mut self.panels {
            for b in p.bufs.drain(..) {
                // SAFETY: the mapping made in `Panel::open`, no slice of it outlives the Kms.
                unsafe { libc::munmap(b.px as *mut libc::c_void, b.len * 4) };
                let _ = self.card.destroy_framebuffer(b.fb);
                let _ = self.card.destroy_dumb_buffer(b.db);
            }
        }
        // The descriptor itself is left to close with the process: it may be feather-init's.
    }
}

/// A CRTC index the connector can use, the highest: where its picture comes from. The RG DS has
/// two panels: the top one hangs off the second video port (vp1), the bottom one off the first
/// (vp0), so the highest rank is the top screen. -1 when it has none.
fn crtc_rank(possible: u32, crtc_count: usize) -> i32 {
    (0..crtc_count.min(32)).filter(|&i| possible >> i & 1 != 0).last().map_or(-1, |i| i as i32)
}

/// The candidate with the highest rank (the first one on a tie).
fn pick_output<T>(candidates: Vec<(T, i32)>) -> Option<T> {
    let best = candidates.iter().map(|c| c.1).max()?;
    candidates.into_iter().find(|c| c.1 == best).map(|c| c.0)
}

/// Which connectors are the two panels, and which CRTC drives each.
#[derive(Debug, PartialEq, Eq)]
struct PanelPick {
    top: usize,
    bottom: usize,
    top_crtc: usize,
    bottom_crtc: usize,
}

/// The top panel is the connector reaching the highest CRTC, the bottom the best of the rest
/// (further connected outputs are ignored). The two then get separate CRTCs, the more constrained
/// connector choosing first. None when they cannot be shared out.
fn pick_panels(possible: &[u32], crtc_count: usize) -> Option<PanelPick> {
    let best_of = |skip: Option<usize>| {
        let mut best: Option<(usize, i32)> = None;
        for (i, &m) in possible.iter().enumerate().filter(|(i, _)| Some(*i) != skip) {
            let r = crtc_rank(m, crtc_count);
            if best.is_none_or(|b| r > b.1) {
                best = Some((i, r));
            }
        }
        best.map(|b| b.0)
    };
    let top = best_of(None)?;
    let bottom = best_of(Some(top))?;
    let lowest_free = |mask: u32, taken: Option<usize>| (0..crtc_count.min(32)).find(|&i| mask >> i & 1 != 0 && Some(i) != taken);
    let bits = |mask: u32| (0..crtc_count.min(32)).filter(|&i| mask >> i & 1 != 0).count();
    let (tm, bm) = (possible[top], possible[bottom]);
    let (top_crtc, bottom_crtc) = if bits(tm) <= bits(bm) {
        let t = lowest_free(tm, None)?;
        (t, lowest_free(bm, Some(t))?)
    } else {
        let b = lowest_free(bm, None)?;
        (lowest_free(tm, Some(b))?, b)
    };
    Some(PanelPick { top, bottom, top_crtc, bottom_crtc })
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
    fn rank_is_the_highest_usable_crtc() {
        assert_eq!(crtc_rank(0b01, 3), 0);
        assert_eq!(crtc_rank(0b10, 3), 1);
        assert_eq!(crtc_rank(0b11, 3), 1);
        assert_eq!(crtc_rank(0b1000, 3), -1); // a CRTC the card does not have
        assert_eq!(crtc_rank(0, 3), -1);
    }

    fn pick(top: usize, bottom: usize, top_crtc: usize, bottom_crtc: usize) -> Option<PanelPick> {
        Some(PanelPick { top, bottom, top_crtc, bottom_crtc })
    }

    #[test]
    fn rg_ds_panels_in_either_connector_order() {
        // dsi0 -> vp0 (bottom), dsi1 -> vp1 (top)
        assert_eq!(pick_panels(&[0b01, 0b10], 3), pick(1, 0, 1, 0));
        assert_eq!(pick_panels(&[0b10, 0b01], 3), pick(0, 1, 1, 0));
    }

    #[test]
    fn panels_need_separate_crtcs() {
        assert_eq!(pick_panels(&[0b10, 0b10], 3), None); // both need vp1
        let d = pick_panels(&[0b11, 0b11], 2).unwrap();
        assert_eq!((d.top, d.bottom), (0, 1));
        assert_ne!(d.top_crtc, d.bottom_crtc);
        // The more constrained connector gets its CRTC first.
        assert_eq!(pick_panels(&[0b11, 0b01], 2), pick(0, 1, 1, 0));
    }

    #[test]
    fn a_third_output_is_ignored_and_one_is_not_enough() {
        let f = pick_panels(&[0b001, 0b100, 0b010], 3).unwrap();
        assert_eq!((f.top, f.bottom), (1, 2));
        assert_eq!(pick_panels(&[0b10], 3), None);
        assert_eq!(pick_panels(&[], 3), None);
    }
}
