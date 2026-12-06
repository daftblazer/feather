//! The slice of the libretro API this frontend needs, and the callbacks the core calls back into.

use crate::pixfmt::PixFmt;
use libloading::Library;
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::path::Path;

const ENV_GET_CAN_DUPE: c_uint = 3;
const ENV_GET_SYSTEM_DIRECTORY: c_uint = 9;
const ENV_SET_PIXEL_FORMAT: c_uint = 10;
const ENV_GET_VARIABLE: c_uint = 15;
const ENV_GET_RUMBLE_INTERFACE: c_uint = 23;
const ENV_GET_LOG_INTERFACE: c_uint = 27;
const ENV_GET_SAVE_DIRECTORY: c_uint = 31;
/// Where the cores look for their boot ROMs (gb_bios.bin, gbc_bios.bin, gba_bios.bin); the
/// image build puts them here. FEATHER_SYSTEM_DIR overrides it (PC tests).
/// BIOS and boot ROM files: the bios folder on the FEATHER partition, where users put them.
const SYSTEM_DIR: &str = "/feather/bios";
const MEMORY_SAVE_RAM: c_uint = 0;
const DEVICE_JOYPAD: c_uint = 1;
const JOYPAD_MASK: c_uint = 256;

#[repr(C)]
struct SystemInfo {
    library_name: *const c_char,
    library_version: *const c_char,
    valid_extensions: *const c_char,
    need_fullpath: bool,
    block_extract: bool,
}

#[repr(C)]
struct GameInfo {
    path: *const c_char,
    data: *const c_void,
    size: usize,
    meta: *const c_char,
}

#[repr(C)]
#[derive(Default)]
struct SystemAvInfo {
    base_width: c_uint,
    base_height: c_uint,
    max_width: c_uint,
    max_height: c_uint,
    aspect_ratio: f32,
    fps: f64,
    sample_rate: f64,
}

/// What the core says about its picture and sound.
pub struct AvInfo {
    pub fps: f64,
    pub sample_rate: f64,
}

/// The newest video frame the core has produced, tightly packed.
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub fmt: PixFmt,
    pub data: Vec<u8>,
    /// Set by the core's video callback, cleared by the frontend once it has looked at it.
    pub fresh: bool,
}

#[repr(C)]
struct Variable {
    key: *const c_char,
    value: *const c_char,
}

/// Core option values the frontend answers with, per core library (matched on the file name).
/// Anything not listed gets no answer, so the core uses its own default.
const CORE_OPTIONS: &[(&str, &[(&CStr, &CStr)])] = &[
    (
        "gambatte",
        &[
            // Vivid colours: no correction towards a real GBC's dim LCD.
            (c"gambatte_gbc_color_correction", c"disabled"),
            // The real boot screen, from gb_bios.bin / gbc_bios.bin in the system directory.
            (c"gambatte_gb_bootloader", c"enabled"),
        ],
    ),
    (
        "mgba",
        &[
            // The real boot screen: gba_bios.bin (and gb/gbc_bios.bin for GB games), intro included.
            (c"mgba_use_bios", c"ON"),
            (c"mgba_skip_bios", c"OFF"),
        ],
    ),
];

/// The value for core option `key` of the core library file `core_file`.
fn option_value(core_file: &str, key: &CStr) -> Option<&'static CStr> {
    let (_, opts) = CORE_OPTIONS.iter().find(|(name, _)| core_file.contains(name))?;
    opts.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

struct Shared {
    core_file: String,
    system_dir: CString,
    fmt: PixFmt,
    frame: Frame,
    audio: Vec<i16>,
    pad: u32,
    dir: CString,
    /// The motor strengths the core last set: weak, strong.
    rumble: [u16; 2],
}

thread_local! {
    // The core runs on the main thread only, so its callbacks find the frontend's state here.
    static SHARED: RefCell<Shared> = RefCell::new(Shared {
        core_file: String::new(),
        system_dir: CString::default(),
        fmt: PixFmt::Xrgb1555,
        frame: Frame { w: 0, h: 0, fmt: PixFmt::Xrgb1555, data: Vec::new(), fresh: false },
        audio: Vec::new(),
        pad: 0,
        dir: CString::default(),
        rumble: [0; 2],
    });
}

/// Which buttons are held, as a bit per libretro joypad id.
pub fn set_pad(mask: u32) {
    SHARED.with(|s| s.borrow_mut().pad = mask);
}

/// The vibration strength the core asks for now (its weak and strong motors combined).
pub fn rumble_strength() -> u16 {
    SHARED.with(|s| {
        let [weak, strong] = s.borrow().rumble;
        crate::rumble::combine(weak, strong)
    })
}

/// Moves the audio produced since the last call into `out`.
pub fn take_audio(out: &mut Vec<i16>) {
    SHARED.with(|s| out.append(&mut s.borrow_mut().audio));
}

/// Runs `f` on the latest frame.
pub fn with_frame<R>(f: impl FnOnce(&mut Frame) -> R) -> R {
    SHARED.with(|s| f(&mut s.borrow_mut().frame))
}

unsafe extern "C" fn environment(cmd: c_uint, data: *mut c_void) -> bool {
    match cmd & 0xffff {
        ENV_SET_PIXEL_FORMAT => {
            let Some(fmt) = PixFmt::from_retro(unsafe { *(data as *const c_uint) }) else { return false };
            SHARED.with(|s| s.borrow_mut().fmt = fmt);
            true
        }
        ENV_GET_SYSTEM_DIRECTORY => {
            SHARED.with(|s| unsafe { *(data as *mut *const c_char) = s.borrow().system_dir.as_ptr() });
            true
        }
        ENV_GET_VARIABLE => {
            let var = unsafe { &mut *(data as *mut Variable) };
            if var.key.is_null() {
                return false;
            }
            let key = unsafe { CStr::from_ptr(var.key) };
            let value = SHARED.with(|s| option_value(&s.borrow().core_file, key));
            var.value = value.map_or(std::ptr::null(), CStr::as_ptr);
            value.is_some()
        }
        // GET_VARIABLE_UPDATE (17) and the SET_VARIABLES / SET_CORE_OPTIONS* family fall through
        // to false: options never change while running, and the cores keep their defaults for
        // keys the table does not name.
        ENV_GET_SAVE_DIRECTORY => {
            SHARED.with(|s| unsafe { *(data as *mut *const c_char) = s.borrow().dir.as_ptr() });
            true
        }
        ENV_GET_CAN_DUPE => {
            unsafe { *(data as *mut bool) = true };
            true
        }
        ENV_GET_RUMBLE_INTERFACE => {
            unsafe { *(data as *mut RumbleCallback) = set_rumble_state };
            true
        }
        ENV_GET_LOG_INTERFACE => {
            unsafe { *(data as *mut LogCallback) = log_printf };
            true
        }
        _ => false,
    }
}

/// retro_rumble_interface: the one function the core calls to run a motor.
type RumbleCallback = unsafe extern "C" fn(c_uint, c_uint, u16) -> bool;

/// retro_set_rumble_state_t: `effect` is 0 for the weak motor, 1 for the strong one.
unsafe extern "C" fn set_rumble_state(port: c_uint, effect: c_uint, strength: u16) -> bool {
    if port != 0 || effect > 1 {
        return false;
    }
    SHARED.with(|s| s.borrow_mut().rumble[effect as usize] = strength);
    true
}

type LogCallback = unsafe extern "C" fn(c_int, *const c_char, usize, usize, usize, usize, usize, usize);

/// retro_log_printf_t is variadic, which stable Rust cannot define. Variadic integer and pointer
/// arguments travel like ordinary ones in the C ABI, so six word-sized parameters catch the
/// arguments of any realistic message (floating-point arguments print as garbage; the log is
/// only a diagnostic aid).
unsafe extern "C" fn log_printf(level: c_int, fmt: *const c_char, a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) {
    if level < 1 || fmt.is_null() {
        return;
    }
    let mut buf = [0 as c_char; 512];
    unsafe { libc::snprintf(buf.as_mut_ptr(), buf.len(), fmt, a, b, c, d, e, f) };
    let msg = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy();
    eprintln!("[core] {}", msg.trim_end());
}

unsafe extern "C" fn video_refresh(data: *const c_void, w: c_uint, h: c_uint, pitch: usize) {
    if data.is_null() {
        return; // a duplicate frame: the previous one stays
    }
    SHARED.with(|s| {
        let s = &mut *s.borrow_mut();
        let row = w as usize * s.fmt.bytes();
        let f = &mut s.frame;
        f.w = w;
        f.h = h;
        f.fmt = s.fmt;
        f.data.resize(row * h as usize, 0);
        for y in 0..h as usize {
            let src = unsafe { std::slice::from_raw_parts((data as *const u8).add(y * pitch), row) };
            f.data[y * row..(y + 1) * row].copy_from_slice(src);
        }
        f.fresh = true;
    });
}

unsafe extern "C" fn audio_sample(l: i16, r: i16) {
    SHARED.with(|s| s.borrow_mut().audio.extend_from_slice(&[l, r]));
}

unsafe extern "C" fn audio_batch(data: *const i16, frames: usize) -> usize {
    SHARED.with(|s| s.borrow_mut().audio.extend_from_slice(unsafe { std::slice::from_raw_parts(data, frames * 2) }));
    frames
}

unsafe extern "C" fn input_poll() {}

unsafe extern "C" fn input_state(port: c_uint, device: c_uint, _index: c_uint, id: c_uint) -> i16 {
    if port != 0 || device != DEVICE_JOYPAD {
        return 0;
    }
    let pad = SHARED.with(|s| s.borrow().pad);
    if id == JOYPAD_MASK { pad as i16 } else if id < 16 { (pad >> id & 1) as i16 } else { 0 }
}

/// A loaded core.
pub struct Core {
    _lib: Library,
    run: unsafe extern "C" fn(),
    unload_game: unsafe extern "C" fn(),
    deinit: unsafe extern "C" fn(),
    load_game: unsafe extern "C" fn(*const GameInfo) -> bool,
    get_av_info: unsafe extern "C" fn(*mut SystemAvInfo),
    mem_data: unsafe extern "C" fn(c_uint) -> *mut c_void,
    mem_size: unsafe extern "C" fn(c_uint) -> usize,
    get_system_info: unsafe extern "C" fn(*mut SystemInfo),
}

impl Core {
    pub fn load(path: &Path) -> Result<Core, String> {
        unsafe {
            let lib = Library::new(path).map_err(|e| format!("{}: {e}", path.display()))?;
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get(concat!($name, "\0").as_bytes()).map_err(|e| format!("{}: {e}", $name))?
                };
            }
            let set_env: unsafe extern "C" fn(unsafe extern "C" fn(c_uint, *mut c_void) -> bool) = sym!("retro_set_environment");
            let set_video: unsafe extern "C" fn(unsafe extern "C" fn(*const c_void, c_uint, c_uint, usize)) = sym!("retro_set_video_refresh");
            let set_sample: unsafe extern "C" fn(unsafe extern "C" fn(i16, i16)) = sym!("retro_set_audio_sample");
            let set_batch: unsafe extern "C" fn(unsafe extern "C" fn(*const i16, usize) -> usize) = sym!("retro_set_audio_sample_batch");
            let set_poll: unsafe extern "C" fn(unsafe extern "C" fn()) = sym!("retro_set_input_poll");
            let set_state: unsafe extern "C" fn(unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint) -> i16) = sym!("retro_set_input_state");
            let init: unsafe extern "C" fn() = sym!("retro_init");
            SHARED.with(|s| {
                let mut s = s.borrow_mut();
                s.core_file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let dir = std::env::var("FEATHER_SYSTEM_DIR").unwrap_or_else(|_| SYSTEM_DIR.into());
                s.system_dir = CString::new(dir).unwrap_or_default();
            });
            let core = Core {
                run: sym!("retro_run"),
                unload_game: sym!("retro_unload_game"),
                deinit: sym!("retro_deinit"),
                load_game: sym!("retro_load_game"),
                get_av_info: sym!("retro_get_system_av_info"),
                mem_data: sym!("retro_get_memory_data"),
                mem_size: sym!("retro_get_memory_size"),
                get_system_info: sym!("retro_get_system_info"),
                _lib: lib,
            };
            set_env(environment);
            set_video(video_refresh);
            set_sample(audio_sample);
            set_batch(audio_batch);
            set_poll(input_poll);
            set_state(input_state);
            init();
            Ok(core)
        }
    }

    /// Loads the ROM; the core's save directory is the ROM's folder.
    pub fn load_game(&mut self, rom: &Path) -> Result<AvInfo, String> {
        let dir = rom.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let cstr = |p: &Path| CString::new(p.to_string_lossy().as_bytes()).map_err(|e| e.to_string());
        SHARED.with(|s| s.borrow_mut().dir = cstr(dir).unwrap_or_default());
        let path = cstr(rom)?;
        let mut info = SystemInfo { library_name: std::ptr::null(), library_version: std::ptr::null(), valid_extensions: std::ptr::null(), need_fullpath: false, block_extract: false };
        unsafe { (self.get_system_info)(&mut info) };
        let data = if info.need_fullpath { Vec::new() } else { std::fs::read(rom).map_err(|e| format!("{}: {e}", rom.display()))? };
        let game = GameInfo {
            path: path.as_ptr(),
            data: if info.need_fullpath { std::ptr::null() } else { data.as_ptr() as *const c_void },
            size: data.len(),
            meta: std::ptr::null(),
        };
        if !unsafe { (self.load_game)(&game) } {
            return Err("the core refused the ROM".into());
        }
        let mut av = SystemAvInfo::default();
        unsafe { (self.get_av_info)(&mut av) };
        Ok(AvInfo { fps: if av.fps > 0.0 { av.fps } else { 60.0 }, sample_rate: if av.sample_rate > 0.0 { av.sample_rate } else { 48_000.0 } })
    }

    pub fn run(&mut self) {
        unsafe { (self.run)() }
    }

    /// The game's battery RAM, if it has any.
    pub fn save_ram(&mut self) -> Option<&mut [u8]> {
        unsafe {
            let (p, n) = ((self.mem_data)(MEMORY_SAVE_RAM) as *mut u8, (self.mem_size)(MEMORY_SAVE_RAM));
            (!p.is_null() && n > 0).then(|| std::slice::from_raw_parts_mut(p, n))
        }
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        unsafe {
            (self.unload_game)();
            (self.deinit)();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_table_lookup() {
        assert_eq!(option_value("gambatte_libretro.so", c"gambatte_gb_bootloader"), Some(c"enabled"));
        assert_eq!(option_value("gambatte_libretro.so", c"gambatte_gbc_color_correction"), Some(c"disabled"));
        assert_eq!(option_value("mgba_libretro.so", c"mgba_skip_bios"), Some(c"OFF"));
        assert_eq!(option_value("mgba_libretro.so", c"mgba_use_bios"), Some(c"ON"));
        // Unknown keys and other cores get no answer.
        assert_eq!(option_value("mgba_libretro.so", c"gambatte_gb_bootloader"), None);
        assert_eq!(option_value("other_libretro.so", c"mgba_use_bios"), None);
    }
}
