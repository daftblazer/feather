//! The cartridge: the card in slot 2, which holds one ROM in its top folder.
//! Pure decisions live in plain functions (tested below); the system calls are in `mount`.

use std::ffi::CString;

/// Where the libretro cores are.
const CORE_DIR: &str = "/usr/lib/libretro";

/// Not a libretro core: Feather's DS core (DSperate's, behind a small C interface), which
/// feather-play loads the same way and drives on two panels.
pub const DS_CORE: &str = "/usr/lib/feather/libfeather-dscore.so";

/// The file feather-play loads for a core `core_for` named: a libretro core's name is looked up in
/// its folder, a full path is used as it is.
pub fn core_path(core: &str) -> String {
    if core.starts_with('/') { core.to_string() } else { format!("{CORE_DIR}/{core}") }
}

/// The core that plays a ROM, by extension (case-insensitive).
pub fn core_for(name: &str) -> Option<&'static str> {
    let (_, ext) = name.rsplit_once('.')?;
    match ext.to_ascii_lowercase().as_str() {
        "gb" | "gbc" => Some("gambatte_libretro.so"),
        "gba" => Some("mgba_libretro.so"),
        "nds" => Some(DS_CORE),
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Pick {
    Nothing,
    One { rom: String, core: &'static str },
    Several(Vec<String>),
}

/// Decides what to run from the names in the card's top folder. Hidden files (names starting with
/// a dot, such as the `._` copies macOS leaves on FAT cards) are not games.
pub fn pick_rom(names: impl IntoIterator<Item = String>) -> Pick {
    let mut roms: Vec<(String, &'static str)> =
        names.into_iter().filter(|n| !n.starts_with('.')).filter_map(|n| core_for(&n).map(|c| (n, c))).collect();
    roms.sort();
    match roms.len() {
        0 => Pick::Nothing,
        1 => {
            let (rom, core) = roms.remove(0);
            Pick::One { rom, core }
        }
        _ => Pick::Several(roms.into_iter().map(|(n, _)| n).collect()),
    }
}

/// How often the game may be restarted after a crash: `max` restarts per `window` seconds.
pub struct RestartBudget {
    max: usize,
    window: f64,
    restarts: Vec<f64>,
}

impl RestartBudget {
    pub fn new(max: usize, window: f64) -> RestartBudget {
        RestartBudget { max, window, restarts: Vec::new() }
    }

    /// Asks for a restart at time `now` (seconds); true and counted when the budget allows it.
    pub fn allow(&mut self, now: f64) -> bool {
        self.restarts.retain(|&t| now - t < self.window);
        if self.restarts.len() >= self.max {
            return false;
        }
        self.restarts.push(now);
        true
    }
}

/// The whole disk a block device name belongs to: `mmcblk1p1` -> `mmcblk1`.
pub fn disk_of(name: &str) -> &str {
    match name.strip_prefix("mmcblk") {
        Some(rest) => match rest.find('p') {
            Some(i) => &name[..6 + i],
            None => name,
        },
        None => name,
    }
}

/// `major:minor` of the filesystem mounted at `/`, from /proc/self/mountinfo.
pub fn root_dev(mountinfo: &str) -> Option<String> {
    mountinfo
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>())
        .filter(|f| f.get(4) == Some(&"/"))
        .last()
        .and_then(|f| f.get(2).map(|s| s.to_string()))
}

/// The SD/MMC disks that could be the cartridge: whole `mmcblkN` devices other than the root's.
pub fn cartridge_disks(block_names: &[String], root_disk: &str) -> Vec<String> {
    let mut v: Vec<String> = block_names
        .iter()
        .filter(|n| n.strip_prefix("mmcblk").is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit())))
        .filter(|n| n.as_str() != root_disk)
        .cloned()
        .collect();
    v.sort();
    v
}

const MOUNT_POINT: &str = "/cart";
const FILESYSTEMS: [&str; 3] = ["vfat", "exfat", "ext4"];

/// The disk the system card (root) lives on, from sysfs.
pub fn root_disk() -> String {
    let dev = std::fs::read_to_string("/proc/self/mountinfo").ok().and_then(|m| root_dev(&m));
    let link = dev.and_then(|d| std::fs::read_link(format!("/sys/dev/block/{d}")).ok());
    link.and_then(|l| l.file_name().map(|n| disk_of(&n.to_string_lossy()).to_string()))
        // Unknown: the system card is the first slot.
        .unwrap_or_else(|| "mmcblk0".into())
}

fn block_names() -> Vec<String> {
    std::fs::read_dir("/sys/class/block")
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

fn try_mount(dev: &str, fs: &str) -> bool {
    let (src, dst, ty) = (CString::new(dev).unwrap(), CString::new(MOUNT_POINT).unwrap(), CString::new(fs).unwrap());
    unsafe { libc::mount(src.as_ptr(), dst.as_ptr(), ty.as_ptr(), libc::MS_NOATIME, std::ptr::null()) == 0 }
}

/// Finds the card in the other slot (it can take a moment to show up after boot) and mounts it
/// read-write at /cart: first partition, then the whole disk; vfat, exfat, ext4 in that order.
/// The disk can appear before its partitions have been read, so a failed try is repeated until
/// the deadline rather than taken as an unreadable card. Returns the device that was mounted.
pub fn mount() -> Result<String, String> {
    let root = root_disk();
    let mut tried = Vec::new();
    let mut seen = false;
    // Up to 5 s, checked often: the game starts the moment the card is there.
    for _ in 0..500 {
        let disks = cartridge_disks(&block_names(), &root);
        seen |= !disks.is_empty();
        tried.clear();
        for disk in &disks {
            let sep = if disk.ends_with(|c: char| c.is_ascii_digit()) { "p" } else { "" };
            for dev in [format!("/dev/{disk}{sep}1"), format!("/dev/{disk}")] {
                if !std::path::Path::new(&dev).exists() {
                    continue;
                }
                for fs in FILESYSTEMS {
                    if try_mount(&dev, fs) {
                        return Ok(dev);
                    }
                }
                tried.push(dev);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if !seen {
        return Err("no card".into());
    }
    Err(format!("cannot read the card ({})", tried.join(", ")))
}

/// Unmounts the cartridge; returns what happened, for the shutdown record.
pub fn unmount() -> String {
    let dst = CString::new(MOUNT_POINT).unwrap();
    let rc = unsafe {
        libc::sync();
        libc::umount2(dst.as_ptr(), 0)
    };
    if rc == 0 {
        return "cart unmounted".into();
    }
    let err = std::io::Error::last_os_error();
    // Powering off from a message screen with no card in: there was nothing to unmount.
    if err.raw_os_error() == Some(libc::EINVAL) && !is_mounted() {
        return "no cart mounted".into();
    }
    format!("cart unmount failed: {err} (open: {})", open_under(MOUNT_POINT))
}

/// Whether something is mounted on the cartridge's mount point.
fn is_mounted() -> bool {
    std::fs::read_to_string("/proc/self/mountinfo")
        .unwrap_or_default()
        .lines()
        .any(|l| l.split(' ').nth(4) == Some(MOUNT_POINT))
}

/// Files any process has open under `dir`, from /proc/*/fd (empty when none).
pub fn open_under(dir: &str) -> String {
    let mut found = Vec::new();
    for p in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        for fd in std::fs::read_dir(p.path().join("fd")).into_iter().flatten().flatten() {
            if let Ok(t) = std::fs::read_link(fd.path()) {
                if t.starts_with(dir) {
                    found.push(format!("pid {} {}", p.file_name().to_string_lossy(), t.display()));
                }
            }
        }
    }
    found.join(", ")
}

/// File names in the card's top folder.
pub fn top_folder() -> Vec<String> {
    std::fs::read_dir(MOUNT_POINT)
        .map(|d| {
            d.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn extensions_pick_the_core() {
        assert_eq!(core_for("a.gb"), Some("gambatte_libretro.so"));
        assert_eq!(core_for("A.GBC"), Some("gambatte_libretro.so"));
        assert_eq!(core_for("Game.Gba"), Some("mgba_libretro.so"));
        assert_eq!(core_for("notes.txt"), None);
        assert_eq!(core_for("gba"), None);
        assert_eq!(core_for("x.NDS"), Some(DS_CORE));
    }

    #[test]
    fn core_paths() {
        assert_eq!(core_path("gambatte_libretro.so"), "/usr/lib/libretro/gambatte_libretro.so");
        assert_eq!(core_path(DS_CORE), DS_CORE);
    }

    #[test]
    fn one_rom_among_other_files() {
        let p = pick_rom(s(&["feather-log.txt", "Zelda.GBC", "Zelda.sav", "._Zelda.GBC", "System Volume Information"]));
        assert_eq!(p, Pick::One { rom: "Zelda.GBC".into(), core: "gambatte_libretro.so" });
    }

    #[test]
    fn none_and_several() {
        assert_eq!(pick_rom(s(&["a.sav"])), Pick::Nothing);
        assert_eq!(pick_rom(s(&["b.gba", "a.gb"])), Pick::Several(s(&["a.gb", "b.gba"])));
    }

    #[test]
    fn restart_budget() {
        let mut b = RestartBudget::new(3, 60.0);
        assert!(b.allow(0.0) && b.allow(1.0) && b.allow(2.0));
        assert!(!b.allow(3.0));
        assert!(!b.allow(59.0));
        assert!(b.allow(61.0), "the first restart has left the window");
        assert!(b.allow(61.5) && !b.allow(61.9));
    }

    #[test]
    fn disks() {
        assert_eq!(disk_of("mmcblk0p1"), "mmcblk0");
        assert_eq!(disk_of("mmcblk12p3"), "mmcblk12");
        assert_eq!(disk_of("mmcblk1"), "mmcblk1");
        let names = s(&["mmcblk0", "mmcblk0p1", "mmcblk0boot0", "mmcblk1", "mmcblk1p1", "loop0"]);
        assert_eq!(cartridge_disks(&names, "mmcblk0"), s(&["mmcblk1"]));
        assert!(cartridge_disks(&s(&["mmcblk0", "mmcblk0p1"]), "mmcblk0").is_empty());
    }

    #[test]
    fn emmc_root_leaves_the_sd_card_as_the_cartridge() {
        // RG DS: the system is on the eMMC (mmcblk0 with its boot and RPMB partitions), the SD
        // slot is mmcblk1; with no card inserted there is no cartridge at all.
        let emmc = ["mmcblk0", "mmcblk0p1", "mmcblk0p2", "mmcblk0p3", "mmcblk0boot0", "mmcblk0boot1", "mmcblk0rpmb"];
        assert!(cartridge_disks(&s(&emmc), "mmcblk0").is_empty());
        let mut with_card = s(&emmc);
        with_card.extend(s(&["mmcblk1", "mmcblk1p1"]));
        assert_eq!(cartridge_disks(&with_card, "mmcblk0"), s(&["mmcblk1"]));
    }

    #[test]
    fn root_device_from_mountinfo() {
        let mi = "21 1 179:1 / / ro,relatime shared:1 - ext4 /dev/root ro\n22 21 0:5 / /dev rw - devtmpfs devtmpfs rw\n";
        assert_eq!(root_dev(mi), Some("179:1".into()));
    }
}
