//! The battery save: `<rom stem>.sav` next to the ROM, written crash-safely.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct SaveFile {
    path: PathBuf,
    /// What is on disk now (or what the game started with, if there is no file).
    last: Vec<u8>,
}

/// `game.gba` -> `game.sav` in the same folder.
pub fn save_path(rom: &Path) -> PathBuf {
    rom.with_extension("sav")
}

impl SaveFile {
    /// Loads the save into `ram` when it exists and the size matches.
    pub fn open(path: PathBuf, ram: &mut [u8]) -> SaveFile {
        match fs::read(&path) {
            Ok(data) if data.len() == ram.len() => ram.copy_from_slice(&data),
            Ok(data) => eprintln!("save {} ignored: {} bytes, the game wants {}", path.display(), data.len(), ram.len()),
            Err(_) => {}
        }
        SaveFile { path, last: ram.to_vec() }
    }

    /// Writes `ram` when it differs from the last copy: temp file, fsync, rename, fsync of the
    /// folder, so a power cut leaves either the old or the new save. Returns whether it wrote.
    pub fn sync(&mut self, ram: &[u8]) -> std::io::Result<bool> {
        if ram == self.last.as_slice() {
            return Ok(false);
        }
        let tmp = self.path.with_extension("sav.tmp");
        let mut f = File::create(&tmp)?;
        f.write_all(ram)?;
        f.sync_all()?;
        fs::rename(&tmp, &self.path)?;
        if let Some(dir) = self.path.parent() {
            File::open(if dir.as_os_str().is_empty() { Path::new(".") } else { dir })?.sync_all()?;
        }
        self.last = ram.to_vec();
        Ok(true)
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
    fn wrong_size_is_ignored() {
        let dir = scratch("size");
        let path = dir.join("g.sav");
        fs::write(&path, [1u8; 4]).unwrap();
        let mut ram = vec![0u8; 8];
        SaveFile::open(path, &mut ram);
        assert_eq!(ram, vec![0u8; 8]);
        fs::remove_dir_all(dir).unwrap();
    }
}
