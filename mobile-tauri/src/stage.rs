//! Files on their way from the page into the scrapbook.
//!
//! The page has a picked file as a `File`, never as a path, and the dispatcher adds files by path. So the page asks for a
//! token ([`Stage::begin`]), sends the bytes in pieces ([`Stage::append`]), and names the token in `upload`; the shell
//! turns it into the path ([`Stage::take`]) and removes the file once `upload` has answered ([`Stage::drop_file`]). What comes
//! from the system's photo picker is written here by the system itself ([`Stage::folder`], [`Stage::adopt`]). The bytes are
//! the person's own picture, not sealed yet: they lie in the app's temporary folder for as long as the add takes. What a page
//! left that is gone (iOS ends a webview's process when it wants the memory) goes with it ([`Stage::page_gone`]), and what a
//! stopped app left at the next start ([`Stage::new`]).

use crate::lock;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct Stage {
    dir: PathBuf,
    files: Mutex<HashMap<String, Staged>>,
}

struct Staged {
    path: PathBuf,
    /// Bytes written so far: a piece must continue there.
    len: u64,
    /// It is being added.
    taken: bool,
}

impl Stage {
    /// In `dir`, which belongs to the stage alone: whatever is in it goes.
    pub fn new(dir: PathBuf) -> Stage {
        let _ = std::fs::remove_dir_all(&dir);
        Stage { dir, files: Mutex::new(HashMap::new()) }
    }

    /// A new, empty file that will be added under `name`. Answers its token.
    pub fn begin(&self, name: &str) -> Result<String, String> {
        let name = gleanash::demo::safe_file_name(name);
        let name = if name.trim().is_empty() { "file".to_string() } else { name };
        let token = gleanash_store::new_id();
        let dir = self.dir.join(&token);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(name);
        std::fs::File::create(&path).map_err(|e| e.to_string())?;
        lock(&self.files).insert(token.clone(), Staged { path, len: 0, taken: false });
        Ok(token)
    }

    /// The next bytes of a file, which start at `at`.
    pub fn append(&self, token: &str, at: u64, bytes: &[u8]) -> Result<(), String> {
        let (path, len) = lock(&self.files).get(token).map(|f| (f.path.clone(), f.len)).ok_or("no such file")?;
        if at != len {
            return Err(format!("the file continues at {len}, not at {at}"));
        }
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).map_err(|e| e.to_string())?;
        if let Err(e) = f.write_all(bytes) {
            // (out of space: nothing of this file is of use any more)
            drop(f);
            self.drop_file(token);
            return Err(e.to_string());
        }
        if let Some(f) = lock(&self.files).get_mut(token) {
            f.len += bytes.len() as u64;
        }
        Ok(())
    }

    /// A new folder, for one file that someone else writes into it ([`Stage::adopt`]). Answers its token too.
    pub fn folder(&self) -> Result<(String, PathBuf), String> {
        let token = gleanash_store::new_id();
        let dir = self.dir.join(&token);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        lock(&self.files).insert(token.clone(), Staged { path: dir.join("file"), len: 0, taken: false });
        Ok((token, dir))
    }

    /// The file in the folder of `token` is `path`.
    pub fn adopt(&self, token: &str, path: &Path) -> Result<(), String> {
        let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        let mut files = lock(&self.files);
        let f = files.get_mut(token).filter(|f| f.path.parent() == path.parent()).ok_or("no such file")?;
        *f = Staged { path: path.to_path_buf(), len, taken: false };
        Ok(())
    }

    /// Where the file is, for adding it now.
    pub fn take(&self, token: &str) -> Option<PathBuf> {
        let mut files = lock(&self.files);
        let f = files.get_mut(token)?;
        f.taken = true;
        Some(f.path.clone())
    }

    /// The file was added, or is not wanted any more.
    pub fn drop_file(&self, token: &str) {
        if let Some(f) = lock(&self.files).remove(token) {
            let _ = std::fs::remove_dir_all(f.path.parent().unwrap_or(Path::new("")));
        }
    }

    /// The page that asked for the files is gone, and a new one knows none of them. What is being added still is.
    pub fn page_gone(&self) {
        let left: Vec<String> = lock(&self.files).iter().filter(|(_, f)| !f.taken).map(|(t, _)| t.clone()).collect();
        for t in left {
            self.drop_file(&t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_comes_in_pieces_and_goes_once_it_was_added() {
        let dir = std::env::temp_dir().join(format!("gl-stage-{}", gleanash_store::new_id()));
        std::fs::create_dir_all(dir.join("left")).unwrap();
        let s = Stage::new(dir.clone());
        assert!(!dir.join("left").exists(), "what the last run left goes");
        let t = s.begin("바다/IMG_1.HEIC").unwrap();
        s.append(&t, 0, b"abc").unwrap();
        assert!(s.append(&t, 0, b"abc").is_err(), "a piece sent twice is refused");
        s.append(&t, 3, b"de").unwrap();
        let p = s.take(&t).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"abcde");
        assert_eq!(p.parent().unwrap().parent().unwrap(), dir, "the name cannot leave the file's own folder: {}", p.display());
        // The page is gone: only what is being added is still wanted.
        let (left, (half, at)) = (s.begin("b.bmp").unwrap(), s.folder().unwrap());
        s.page_gone();
        assert!(p.exists() && !at.exists() && s.take(&left).is_none() && s.take(&half).is_none());
        s.drop_file(&t);
        assert!(!p.exists() && s.take(&t).is_none());
        assert!(s.append(&t, 5, b"x").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_written_by_the_system_is_taken_from_its_own_folder_only() {
        let dir = std::env::temp_dir().join(format!("gl-stage-{}", gleanash_store::new_id()));
        let s = Stage::new(dir.clone());
        let ((a, at), (b, bt)) = (s.folder().unwrap(), s.folder().unwrap());
        std::fs::write(at.join("IMG_1.HEIC"), b"abc").unwrap();
        assert!(s.adopt(&b, &at.join("IMG_1.HEIC")).is_err(), "another one's");
        assert!(s.adopt(&a, &at.join("IMG_2.HEIC")).is_err(), "not there");
        s.adopt(&a, &at.join("IMG_1.HEIC")).unwrap();
        assert_eq!(s.take(&a).unwrap(), at.join("IMG_1.HEIC"));
        s.drop_file(&a);
        s.drop_file(&b);
        assert!(!at.exists() && !bt.exists() && s.take(&a).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
