//! The battery save: `<rom stem>.sav` next to the ROM, written crash-safely.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct SaveFile {
    path: PathBuf,
    /// What is on disk now (or what the game started with, if there is no file).
    last: Vec<u8>,
    /// The game's save memory right after loading, at the size the core reported then.
    loaded: Vec<u8>,
}

/// `game.gba` -> `game.sav` in the same folder; `game.srm` instead when only that one exists
/// (RetroArch's name for the same raw save memory), so a card keeps working in both.
pub fn save_path(rom: &Path) -> PathBuf {
    let sav = rom.with_extension("sav");
    let srm = rom.with_extension("srm");
    if !sav.exists() && srm.exists() { srm } else { sav }
}

impl SaveFile {
    /// Loads the save into `ram` when it exists and fits. A smaller save goes at the start: mGBA
    /// reports its largest save size (128 KiB flash) until the game first touches its save chip,
    /// and then the real one (8 KiB for EEPROM games), so an 8 KiB save must load into 128 KiB.
    /// A save larger than `ram` is left alone (and is not overwritten unless the game saves).
    pub fn open(path: PathBuf, ram: &mut [u8]) -> SaveFile {
        match fs::read(&path) {
            Ok(data) if data.len() <= ram.len() => {
                ram[..data.len()].copy_from_slice(&data);
                // A save that only changes size (to the real one) is not rewritten.
                return SaveFile { path, last: data, loaded: ram.to_vec() };
            }
            Ok(data) => eprintln!("save {} not loaded: {} bytes, the game has {}", path.display(), data.len(), ram.len()),
            Err(_) => {}
        }
        SaveFile { path, last: ram.to_vec(), loaded: ram.to_vec() }
    }

    /// Writes `ram` when it differs from the last copy: temp file, fsync, rename, fsync of the
    /// folder, so a power cut leaves either the old or the new save. Returns whether it wrote.
    pub fn sync(&mut self, ram: &[u8]) -> std::io::Result<bool> {
        if ram == self.last.as_slice() || ram == self.loaded.as_slice() {
            return Ok(false);
        }
        self.write(ram)?;
        self.last = ram.to_vec();
        Ok(true)
    }

    /// The file for a core that tracks its own changes (the DS): no comparison with earlier
    /// copies, `write` always writes.
    pub fn at(path: PathBuf) -> SaveFile {
        SaveFile { path, last: Vec::new(), loaded: Vec::new() }
    }

    /// The save file's bytes: None when there is no file yet.
    pub fn read(&self) -> std::io::Result<Option<Vec<u8>>> {
        match fs::read(&self.path) {
            Ok(d) => Ok(Some(d)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Writes `ram` crash-safely: temp file, fsync, rename, fsync of the folder, so a power cut
    /// leaves either the old or the new save.
    pub fn write(&self, ram: &[u8]) -> std::io::Result<()> {
        let tmp = self.path.with_extension("sav.tmp");
        let mut f = File::create(&tmp)?;
        f.write_all(ram)?;
        f.sync_all()?;
        fs::rename(&tmp, &self.path)?;
        if let Some(dir) = self.path.parent() {
            File::open(if dir.as_os_str().is_empty() { Path::new(".") } else { dir })?.sync_all()?;
        }
        Ok(())
    }
}

/// Decides when a DS save is written: once the game has not written its save chip for
/// `QUIET_FRAMES` frames (about a second, as DSperate's own frontend waits).
#[derive(Default)]
pub struct SaveTimer {
    frame: u64,
    quiet_since: u64,
    seen: u32,
}

impl SaveTimer {
    pub const QUIET_FRAMES: u64 = 60;

    /// Call once per frame with the chip's dirty flag and its write counter; true when to write now.
    pub fn on_frame(&mut self, dirty: bool, writes: u32) -> bool {
        self.frame += 1;
        if !dirty {
            self.seen = writes;
            return false;
        }
        if writes != self.seen {
            self.seen = writes;
            self.quiet_since = self.frame;
            return false;
        }
        self.frame - self.quiet_since >= Self::QUIET_FRAMES
    }

    /// Reports the result of a write asked for: a failure waits another quiet spell.
    pub fn written(&mut self, ok: bool) {
        if !ok {
            self.quiet_since = self.frame;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("feather-play-{name}-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn path_next_to_rom() {
        assert_eq!(save_path(Path::new("/cart/Pokemon Red.gb")), PathBuf::from("/cart/Pokemon Red.sav"));
    }

    #[test]
    fn retroarch_srm_is_used_when_there_is_no_sav() {
        let dir = scratch("srm");
        let rom = dir.join("g.gbc");
        assert_eq!(save_path(&rom), dir.join("g.sav"), "neither: a new .sav");
        fs::write(dir.join("g.srm"), [1u8]).unwrap();
        assert_eq!(save_path(&rom), dir.join("g.srm"));
        fs::write(dir.join("g.sav"), [2u8]).unwrap();
        assert_eq!(save_path(&rom), dir.join("g.sav"), "both: .sav wins");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn writes_only_on_change_and_reloads() {
        let dir = scratch("save");
        let path = dir.join("g.sav");
        let mut ram = vec![0u8; 16];
        let mut s = SaveFile::open(path.clone(), &mut ram);
        assert!(!s.sync(&ram).unwrap(), "unchanged RAM writes nothing");
        assert!(!path.exists());
        ram[3] = 9;
        assert!(s.sync(&ram).unwrap());
        assert!(!s.sync(&ram).unwrap());
        assert!(!dir.join("g.sav.tmp").exists());

        let mut again = vec![0u8; 16];
        SaveFile::open(path, &mut again);
        assert_eq!(again, ram);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn larger_save_is_not_loaded() {
        let dir = scratch("size");
        let path = dir.join("g.sav");
        fs::write(&path, [1u8; 16]).unwrap();
        let mut ram = vec![0u8; 8];
        let mut s = SaveFile::open(path.clone(), &mut ram);
        assert_eq!(ram, vec![0u8; 8]);
        assert!(!s.sync(&ram).unwrap(), "unchanged RAM leaves the file alone");
        assert_eq!(fs::read(&path).unwrap(), vec![1u8; 16]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn small_save_loads_into_a_bigger_buffer_and_keeps_its_size() {
        // mGBA: 128 KiB until the game detects its EEPROM, then 8 KiB.
        let dir = scratch("eeprom");
        let path = dir.join("g.sav");
        fs::write(&path, [7u8; 4]).unwrap();
        let mut big = vec![0xffu8; 16];
        let mut s = SaveFile::open(path.clone(), &mut big);
        assert_eq!(&big[..4], &[7u8; 4]);
        assert_eq!(&big[4..], &[0xffu8; 12]);
        assert!(!s.sync(&big).unwrap(), "untouched big buffer: no 16-byte file");
        assert!(!s.sync(&big[..4]).unwrap(), "same save at the real size: no rewrite");
        assert_eq!(fs::read(&path).unwrap(), vec![7u8; 4]);
        let mut changed = [7u8; 4];
        changed[0] = 1;
        assert!(s.sync(&changed).unwrap());
        assert_eq!(fs::read(&path).unwrap(), changed.to_vec());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ds_save_is_written_after_a_quiet_spell() {
        let mut t = SaveTimer::default();
        for _ in 0..100 {
            assert!(!t.on_frame(false, 0));
        }
        assert!(!t.on_frame(true, 1)); // the write frame
        let waited = (1..1000).take_while(|_| !t.on_frame(true, 1)).count();
        assert_eq!(waited, 59); // due on the 60th quiet frame
        let mut u = SaveTimer::default();
        for w in 1..=500 {
            assert!(!u.on_frame(true, w)); // the game keeps writing
        }
        let n = (0..1000).take_while(|_| !u.on_frame(true, 500)).count();
        assert_eq!(n, 59);
        u.written(false); // a failed write waits another quiet spell
        let m = (0..1000).take_while(|_| !u.on_frame(true, 500)).count();
        assert_eq!(m, 59);
    }

    #[test]
    fn ds_save_writes_atomically_and_reads_back() {
        let dir = scratch("ds");
        let f = SaveFile::at(dir.join("g.sav"));
        assert_eq!(f.read().unwrap(), None);
        f.write(b"first").unwrap();
        f.write(b"second save").unwrap();
        assert!(!dir.join("g.sav.tmp").exists());
        assert_eq!(f.read().unwrap().unwrap(), b"second save");
        fs::remove_dir_all(dir).unwrap();
    }
}
