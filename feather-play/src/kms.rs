//! The panel through KMS: two full-screen XRGB8888 dumb buffers, flipped on the primary plane
//! with atomic commits, 1:1 (the display hardware does no scaling; the CPU scaler in `scale`
//! draws the picture at its final size).

use crate::libretro::Frame;
use crate::scale::{self, Scaler};
use drm::buffer::{Buffer as _, DrmFourcc};
use drm::control::{
    AtomicCommitFlags, Device as _, Event, ResourceHandle, atomic::AtomicModeReq, connector, crtc,
    dumbbuffer::DumbBuffer, framebuffer, plane, property,
};
use drm::{ClientCapability, Device as _};
use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};

struct Card(File);
impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Card {}
impl drm::control::Device for Card {}

struct Buf {
    db: DumbBuffer,
    fb: framebuffer::Handle,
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

pub struct Kms {
    card: Card,
    crtc: crtc::Handle,
    conn: connector::Handle,
    plane: plane::Handle,
    mode_blob: u64,
    props: Props,
    screen: (u32, u32),
    bufs: Vec<Buf>,
    shown: usize,
    pending: Option<usize>,
    scaler: Option<Scaler>,
    refresh_hz: f64,
}

fn prop_ids<H: ResourceHandle, const N: usize>(card: &Card, h: H, names: [&str; N]) -> Result<[property::Handle; N], String> {
    let map = card.get_properties(h).and_then(|p| p.as_hashmap(card)).map_err(|e| format!("properties: {e}"))?;
    let mut out = Vec::with_capacity(N);
    for n in names {
        out.push(map.get(n).ok_or(format!("no property {n}"))?.handle());
    }
    Ok(out.try_into().unwrap())
}

impl Kms {
    /// The first DRM card with a connected output and an atomic primary plane; the panel is
    /// switched on (black) before this returns.
    pub fn open() -> Result<Kms, String> {
        let mut last = String::from("no /dev/dri/card*");
        let mut inherited = String::new();
        // feather-init switches the panel on early and passes it down: then this is a plain flip.
        if let Some(fd) = std::env::var("FEATHER_DRM_FD").ok().and_then(|v| v.parse::<i32>().ok()) {
            use std::os::fd::FromRawFd;
            // SAFETY: the descriptor was inherited for exactly this and nothing else owns it.
            let f = unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                File::from_raw_fd(fd)
            };
            match Self::setup(Card(f)) {
                Ok(k) => return Ok(k),
                Err(e) => inherited = format!("inherited display (fd {fd}): {e}; "),
            }
        }
        for i in 0..4 {
            let path = format!("/dev/dri/card{i}");
            let Ok(f) = OpenOptions::new().read(true).write(true).open(&path) else { continue };
            match Self::setup(Card(f)) {
                Ok(k) => return Ok(k),
                Err(e) => last = format!("{path}: {e}"),
            }
        }
        Err(format!("{inherited}{last}"))
    }

    fn setup(card: Card) -> Result<Kms, String> {
        card.set_client_capability(ClientCapability::UniversalPlanes, true).map_err(|e| format!("planes: {e}"))?;
        card.set_client_capability(ClientCapability::Atomic, true).map_err(|e| format!("atomic: {e}"))?;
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
            let enc = info.current_encoder().or_else(|| info.encoders().first().copied()).ok_or("no encoder")?;
            let enc = card.get_encoder(enc).map_err(|e| e.to_string())?;
            *res.filter_crtcs(enc.possible_crtcs()).first().ok_or("no crtc")?
        };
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
        let [conn_crtc_id] = prop_ids(&card, conn, ["CRTC_ID"])?;
        let [mode_id, active] = prop_ids(&card, crtc, ["MODE_ID", "ACTIVE"])?;
        let [fb_id, plane_crtc_id, sx, sy, sw, sh, cx, cy, cw, ch] = prop_ids(
            &card,
            plane,
            ["FB_ID", "CRTC_ID", "SRC_X", "SRC_Y", "SRC_W", "SRC_H", "CRTC_X", "CRTC_Y", "CRTC_W", "CRTC_H"],
        )?;
        let blob = card.create_property_blob(&mode).map_err(|e| format!("mode blob: {e}"))?;
        let (w, h) = mode.size();
        let (_, _, htotal) = mode.hsync();
        let (_, _, vtotal) = mode.vsync();
        let refresh_hz = mode.clock() as f64 * 1000.0 / (htotal as f64 * vtotal as f64).max(1.0);
        let mut k = Kms {
            card,
            crtc,
            conn,
            plane,
            mode_blob: blob.into(),
            props: Props { conn_crtc_id, mode_id, active, fb_id, plane_crtc_id, geom: [sx, sy, sw, sh, cx, cy, cw, ch] },
            screen: (w as u32, h as u32),
            bufs: Vec::new(),
            shown: 0,
            pending: None,
            scaler: None,
            refresh_hz,
        };
        for _ in 0..2 {
            let db = k.card.create_dumb_buffer(k.screen, DrmFourcc::Xrgb8888, 32).map_err(|e| format!("dumb buffer: {e}"))?;
            let fb = k.card.add_framebuffer(&db, 24, 32).map_err(|e| format!("framebuffer: {e}"))?;
            k.bufs.push(Buf { db, fb });
        }
        k.modeset()?;
        Ok(k)
    }

    fn crtc_id(&self) -> u64 {
        u32::from(self.crtc) as u64
    }

    /// Switches the pipeline on with buffer 0 showing, plane and screen the same size.
    fn modeset(&mut self) -> Result<(), String> {
        let p = &self.props;
        let mut r = AtomicModeReq::new();
        r.add_raw_property(self.conn.into(), p.conn_crtc_id, self.crtc_id());
        r.add_raw_property(self.crtc.into(), p.mode_id, self.mode_blob);
        r.add_raw_property(self.crtc.into(), p.active, 1);
        r.add_raw_property(self.plane.into(), p.fb_id, u32::from(self.bufs[0].fb) as u64);
        r.add_raw_property(self.plane.into(), p.plane_crtc_id, self.crtc_id());
        let (w, h) = (self.screen.0 as u64, self.screen.1 as u64);
        for (prop, v) in p.geom.iter().zip([0, 0, w << 16, h << 16, 0, 0, w, h]) {
            r.add_raw_property(self.plane.into(), *prop, v);
        }
        self.card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, r).map_err(|e| format!("modeset: {e}"))?;
        self.shown = 0;
        self.pending = None;
        Ok(())
    }

    /// The panel's refresh rate from its mode timings.
    pub fn refresh_hz(&self) -> f64 {
        if self.refresh_hz > 20.0 { self.refresh_hz } else { 60.0 }
    }

    /// Blocks until the page flip of the last present has happened (the next vblank), at most
    /// `timeout_ms`. Returns false at once when no flip is pending.
    pub fn wait_flip(&mut self, timeout_ms: i32) -> bool {
        if self.pending.is_none() {
            return false;
        }
        let mut pfd = libc::pollfd { fd: self.card.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        self.reap_flips();
        true
    }

    /// Notes finished page flips without waiting for them.
    fn reap_flips(&mut self) {
        loop {
            let mut pfd = libc::pollfd { fd: self.card.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut pfd, 1, 0) } <= 0 || pfd.revents & libc::POLLIN == 0 {
                return;
            }
            let Ok(events) = self.card.receive_events() else { return };
            for ev in events {
                if let Event::PageFlip(_) = ev {
                    if let Some(p) = self.pending.take() {
                        self.shown = p;
                    }
                }
            }
        }
    }

    /// Shows `frame`, unless the previous flip has not happened yet (then the frame is dropped:
    /// the emulator never waits for video).
    pub fn present(&mut self, frame: &Frame) -> Result<(), String> {
        let game = (frame.w, frame.h);
        if self.scaler.as_ref().is_none_or(|s| s.game() != game) {
            // A new picture size: new tables, and no stale borders from the old picture.
            self.scaler = Some(Scaler::new(game, scale::target_rect(game, self.screen)));
            for i in 0..2 {
                self.draw(i, None);
            }
        }
        self.reap_flips();
        if self.pending.is_some() {
            return Ok(());
        }
        let target = 1 - self.shown;
        self.draw(target, Some(frame));
        let mut req = AtomicModeReq::new();
        req.add_raw_property(self.plane.into(), self.props.fb_id, u32::from(self.bufs[target].fb) as u64);
        self.card
            .atomic_commit(AtomicCommitFlags::PAGE_FLIP_EVENT | AtomicCommitFlags::NONBLOCK, req)
            .map_err(|e| format!("flip: {e}"))?;
        self.pending = Some(target);
        Ok(())
    }

    /// Scales the frame into buffer `idx`, or clears it to black when there is none.
    fn draw(&mut self, idx: usize, frame: Option<&Frame>) {
        let pitch = self.bufs[idx].db.pitch() as usize / 4;
        let Ok(mut map) = self.card.map_dumb_buffer(&mut self.bufs[idx].db) else { return };
        let bytes = map.as_mut();
        // Dumb buffers are page aligned, so the whole mapping is valid as 32-bit pixels.
        let px: &mut [u32] = unsafe { std::slice::from_raw_parts_mut(bytes.as_mut_ptr() as *mut u32, bytes.len() / 4) };
        match (frame, self.scaler.as_mut()) {
            (Some(f), Some(s)) => s.scale(f.fmt, &f.data, px, pitch),
            _ => px.fill(0),
        }
    }
}

impl Drop for Kms {
    fn drop(&mut self) {
        for b in self.bufs.drain(..) {
            let _ = self.card.destroy_framebuffer(b.fb);
            let _ = self.card.destroy_dumb_buffer(b.db);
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
}
