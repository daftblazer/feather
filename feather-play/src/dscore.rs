//! The DS backend: DSperate's core in `libfeather-dscore.so` (feather-ds/, built inside
//! DSperate's CMake), loaded at run time like a libretro core. The library's plain C interface
//! (feather-ds/src/fds.h) runs the game; everything on the device side is feather-play's.

use libloading::Library;
use std::ffi::{CString, c_char, c_int, c_void};
use std::path::Path;

/// The DS screens, in their own pixels.
pub const SCREEN_W: usize = 256;

/// The symbol that tells a DS core from a libretro one.
const MARKER: &[u8] = b"fds_open\0";

/// Whether the shared library at `path` is the DS core (rather than a libretro core).
pub fn is_ds_core(path: &Path) -> bool {
    // SAFETY: loading runs the library's initialisers, as loading a libretro core does.
    unsafe { Library::new(path).is_ok_and(|lib| lib.get::<unsafe extern "C" fn()>(MARKER).is_ok()) }
}

pub struct DsCore {
    _lib: Library,
    av_info: unsafe extern "C" fn(*mut f64, *mut f64),
    init: unsafe extern "C" fn(c_int),
    open: unsafe extern "C" fn(*const c_char, *const c_char, *const u8, usize, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void, *mut c_char, usize) -> c_int,
    begin: unsafe extern "C" fn(f64, f64),
    set_input: unsafe extern "C" fn(u32, c_int, c_int, c_int),
    set_scale_tables: unsafe extern "C" fn(u32, *const u16, *const u8),
    set_scale_target: unsafe extern "C" fn(c_int, *mut u32, u32),
    run_frame: unsafe extern "C" fn(),
    nap: unsafe extern "C" fn(),
    take_audio: unsafe extern "C" fn(*mut i16, usize) -> usize,
    drop_audio: unsafe extern "C" fn(),
    sram: unsafe extern "C" fn(*mut usize) -> *const u8,
    sram_dirty: unsafe extern "C" fn() -> c_int,
    sram_writes: unsafe extern "C" fn() -> u32,
    sram_clear: unsafe extern "C" fn(),
    rumble_events: unsafe extern "C" fn() -> u32,
    screens_hash: unsafe extern "C" fn() -> u64,
    screens_lit: unsafe extern "C" fn() -> u32,
    close: unsafe extern "C" fn(),
}

impl DsCore {
    pub fn load(path: &Path) -> Result<DsCore, String> {
        // SAFETY: the symbols are looked up by the names and types of fds.h.
        unsafe {
            let lib = Library::new(path).map_err(|e| format!("{}: {e}", path.display()))?;
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get(concat!($name, "\0").as_bytes()).map_err(|e| format!("{}: {e}", $name))?
                };
            }
            Ok(DsCore {
                av_info: sym!("fds_av_info"),
                init: sym!("fds_init"),
                open: sym!("fds_open"),
                begin: sym!("fds_begin"),
                set_input: sym!("fds_set_input"),
                set_scale_tables: sym!("fds_set_scale_tables"),
                set_scale_target: sym!("fds_set_scale_target"),
                run_frame: sym!("fds_run_frame"),
                nap: sym!("fds_nap"),
                take_audio: sym!("fds_take_audio"),
                drop_audio: sym!("fds_drop_audio"),
                sram: sym!("fds_sram"),
                sram_dirty: sym!("fds_sram_dirty"),
                sram_writes: sym!("fds_sram_writes"),
                sram_clear: sym!("fds_sram_clear"),
                rumble_events: sym!("fds_rumble_events"),
                screens_hash: sym!("fds_screens_hash"),
                screens_lit: sym!("fds_screens_lit"),
                close: sym!("fds_close"),
                _lib: lib,
            })
        }
    }

    /// The core's frame rate and the sample rate of its sound.
    pub fn av_info(&self) -> (f64, f64) {
        let (mut fps, mut rate) = (0.0, 0.0);
        // SAFETY: two valid out-pointers.
        unsafe { (self.av_info)(&mut fps, &mut rate) };
        (fps, rate)
    }

    /// Before any thread exists (and after the real-time class is set): `realtime` is false on a PC.
    pub fn init(&self, realtime: bool) {
        // SAFETY: plain call.
        unsafe { (self.init)(realtime as c_int) }
    }

    /// Loads BIOS, ROM and the battery save; `mapped` runs as soon as the ROM is mapped.
    pub fn open(&self, rom: &Path, bios_dir: &Path, save: &[u8], mapped: &mut dyn FnMut()) -> Result<(), String> {
        unsafe extern "C" fn trampoline(user: *mut c_void) {
            // SAFETY: `user` is the `&mut &mut dyn FnMut()` below, alive for the whole call.
            unsafe { (*(user as *mut &mut dyn FnMut()))() }
        }
        let cstr = |p: &Path| CString::new(p.to_string_lossy().as_bytes()).map_err(|e| e.to_string());
        let (rom, bios) = (cstr(rom)?, cstr(bios_dir)?);
        let mut err = [0 as c_char; 512];
        let mut cb: &mut dyn FnMut() = mapped;
        // SAFETY: all pointers are valid for the call; the core copies the save.
        let r = unsafe { (self.open)(rom.as_ptr(), bios.as_ptr(), save.as_ptr(), save.len(), Some(trampoline), &mut cb as *mut _ as *mut c_void, err.as_mut_ptr(), err.len()) };
        if r == 0 {
            return Ok(());
        }
        // SAFETY: the core wrote a NUL-terminated string (or left it zeroed).
        Err(unsafe { std::ffi::CStr::from_ptr(err.as_ptr()) }.to_string_lossy().into_owned())
    }

    /// The end of the start-up; the steps feather-play timed itself, in ms (None: it had none).
    pub fn begin(&self, display_wait_ms: Option<f64>, scaler_ms: Option<f64>) {
        // SAFETY: plain call.
        unsafe { (self.begin)(display_wait_ms.unwrap_or(-1.0), scaler_ms.unwrap_or(-1.0)) }
    }

    /// Buttons as DS bits and the touch point on the bottom screen.
    pub fn set_input(&self, buttons: u32, touch: Option<(i32, i32)>) {
        let (x, y) = touch.unwrap_or((0, 0));
        // SAFETY: plain call.
        unsafe { (self.set_input)(buttons, x, y, touch.is_some() as c_int) }
    }

    /// The scaling tables, once (the core copies them).
    pub fn set_scale_tables(&self, panel_h: u32, tables: &ScaleTables) {
        // SAFETY: the tables have the lengths fds.h asks for.
        unsafe { (self.set_scale_tables)(panel_h, tables.xrun.as_ptr(), tables.seam_w.as_ptr()) }
    }

    /// Where the next frame draws `screen` (0 = top): `px` is the panel's buffer.
    ///
    /// # Safety
    /// `px` must stay valid, and untouched by anything else, until the next `run_frame` is done.
    pub unsafe fn set_scale_target(&self, screen: usize, px: *mut u32, pitch_px: usize) {
        // SAFETY: as the caller promises.
        unsafe { (self.set_scale_target)(screen as c_int, px, pitch_px as u32) }
    }

    pub fn run_frame(&self) {
        // SAFETY: plain call.
        unsafe { (self.run_frame)() }
    }

    /// The real-time budget's nap, once per frame after the work.
    pub fn nap(&self) {
        // SAFETY: plain call.
        unsafe { (self.nap)() }
    }

    /// Appends the frame's sound (interleaved s16 stereo) to `out`.
    pub fn take_audio(&self, out: &mut Vec<i16>) {
        let mut chunk = [0i16; 2048 * 2];
        loop {
            // SAFETY: `chunk` holds 2048 stereo frames.
            let n = unsafe { (self.take_audio)(chunk.as_mut_ptr(), 2048) };
            if n == 0 {
                return;
            }
            out.extend_from_slice(&chunk[..n * 2]);
        }
    }

    pub fn drop_audio(&self) {
        // SAFETY: plain call.
        unsafe { (self.drop_audio)() }
    }

    /// The save chip's contents, None when the game has none.
    pub fn sram(&self) -> Option<&[u8]> {
        let mut len = 0usize;
        // SAFETY: the core returns its chip memory and its length; it lives as long as the core.
        unsafe {
            let p = (self.sram)(&mut len);
            (!p.is_null() && len > 0).then(|| std::slice::from_raw_parts(p, len))
        }
    }

    pub fn sram_dirty(&self) -> bool {
        // SAFETY: plain call.
        unsafe { (self.sram_dirty)() != 0 }
    }

    pub fn sram_writes(&self) -> u32 {
        // SAFETY: plain call.
        unsafe { (self.sram_writes)() }
    }

    pub fn sram_clear(&self) {
        // SAFETY: plain call.
        unsafe { (self.sram_clear)() }
    }

    /// How often the Rumble Pak's motor line has changed.
    pub fn rumble_events(&self) -> u32 {
        // SAFETY: plain call.
        unsafe { (self.rumble_events)() }
    }

    /// A hash of both finished screens, for tests without a display.
    pub fn screens_hash(&self) -> u64 {
        // SAFETY: plain call.
        unsafe { (self.screens_hash)() }
    }

    pub fn screens_lit(&self) -> u32 {
        // SAFETY: plain call.
        unsafe { (self.screens_lit)() }
    }

    /// Stops the ROM read-ahead and keeps its record.
    pub fn close(&self) {
        // SAFETY: plain call.
        unsafe { (self.close)() }
    }
}

/// The core's column tables for scaling a 256-pixel DS line to `w` panel pixels: `xrun[s]` is the
/// first panel column of DS pixel `s` (257 entries), `seam_w[s]` the share (in 1/256) of DS pixel
/// `s + 1` in the panel pixel that straddles the boundary after `s` (0 when it falls on a pixel edge).
pub struct ScaleTables {
    xrun: Vec<u16>,
    seam_w: Vec<u8>,
}

impl ScaleTables {
    pub fn new(w: u32) -> ScaleTables {
        let n = SCREEN_W as u32;
        // Inverse of dst_x -> src_x = dst_x * 256 / w: pixel s covers [ceil(s*w/256), ceil((s+1)*w/256)).
        let xrun: Vec<u16> = (0..=n).map(|x| (x * w).div_ceil(n) as u16).collect();
        // The boundary between pixels s and s+1 lies at b = (s+1)*w/256; when that is fractional,
        // the panel pixel it falls in (the last of run s) covers pixel s up to the boundary and
        // pixel s+1 for the rest.
        let mut seam_w = vec![0u8; SCREEN_W];
        for s in 0..SCREEN_W - 1 {
            let frac = ((s as u32 + 1) * w) % n;
            if frac != 0 && xrun[s + 1] > xrun[s] {
                seam_w[s] = (256 - frac * 256 / n) as u8;
            }
        }
        ScaleTables { xrun, seam_w }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_for_the_2_5x_panel() {
        let t = ScaleTables::new(640);
        assert_eq!(t.xrun.len(), 257);
        assert_eq!((t.xrun[0], t.xrun[256]), (0, 640));
        assert_eq!(&t.xrun[1..4], &[3, 5, 8]); // ceil(2.5 x)
        assert_eq!(&t.seam_w[..3], &[128, 0, 128]);
    }

    #[test]
    fn a_whole_number_scale_has_no_seams() {
        let t = ScaleTables::new(512);
        assert!(t.seam_w.iter().all(|&w| w == 0));
        assert_eq!(&t.xrun[..3], &[0, 2, 4]);
    }
}
