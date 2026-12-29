//! Reading and writing where someone may be swapping folders for links at the same moment.
//!
//! A path checked by name and then opened by name can lead somewhere else the second time. So
//! files are opened with `openat2`: below the project's own handle, and through no link at all.

use std::{
    ffi::CString,
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::PermissionsExt},
    },
    path::{Component, Path, PathBuf},
};

fn c(p: &Path) -> io::Result<CString> {
    CString::new(p.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

fn at(dir: Option<&File>, path: &Path, flags: i32, mode: u32) -> io::Result<File> {
    // SAFETY: open_how is plain data; zeroed is its documented default.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (flags | libc::O_CLOEXEC) as u64;
    how.mode = mode as u64;
    how.resolve = libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;
    if dir.is_some() {
        how.resolve |= libc::RESOLVE_BENEATH;
    }
    let path = c(path)?;
    let fd = dir.map(|d| d.as_raw_fd()).unwrap_or(libc::AT_FDCWD);
    // SAFETY: valid pointers for the length given; the result is checked before use.
    let r = unsafe { libc::syscall(libc::SYS_openat2, fd, path.as_ptr(), &how, size_of::<libc::open_how>()) };
    if r < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor that nothing else owns.
    Ok(unsafe { File::from_raw_fd(r as i32) })
}

/// A real path (no links left in it) as "below this folder" or "from the root".
pub struct Place {
    root: Option<File>,
    rel: PathBuf,
}

impl Place {
    /// `root` is the canonical project folder when `real` lies inside it.
    pub fn new(root: Option<&Path>, real: &Path) -> io::Result<Place> {
        match root {
            Some(r) => {
                let rel = real.strip_prefix(r).map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
                let rel = if rel.as_os_str().is_empty() { PathBuf::from(".") } else { rel.to_owned() };
                Ok(Place { root: Some(File::open(r)?), rel })
            }
            None => Ok(Place { root: None, rel: real.to_owned() }),
        }
    }

    pub fn open(&self) -> io::Result<File> {
        at(self.root.as_ref(), &self.rel, libc::O_RDONLY | libc::O_NONBLOCK, 0)
    }

    pub fn read(&self) -> io::Result<Vec<u8>> {
        let mut f = self.open()?;
        if !f.metadata()?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not an ordinary file"));
        }
        let mut b = vec![];
        f.read_to_end(&mut b)?;
        Ok(b)
    }

    pub fn text(&self) -> io::Result<String> {
        String::from_utf8(self.read()?).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not a text file"))
    }

    /// The folder the file is in, made if needed, and the file's name.
    fn parent(&self) -> io::Result<(File, CString)> {
        let bad = || io::Error::from(io::ErrorKind::InvalidInput);
        let name = c(Path::new(self.rel.file_name().ok_or_else(bad)?))?;
        let mut dir = match &self.root {
            Some(r) => r.try_clone()?,
            None => File::open("/")?,
        };
        for p in self.rel.parent().into_iter().flat_map(|p| p.components()) {
            let Component::Normal(p) = p else {
                if matches!(p, Component::RootDir | Component::CurDir) {
                    continue;
                }
                return Err(bad());
            };
            let p = Path::new(p);
            dir = match at(Some(&dir), p, libc::O_RDONLY | libc::O_DIRECTORY, 0) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let n = c(p)?;
                    // SAFETY: a valid folder handle and a NUL-terminated name.
                    if unsafe { libc::mkdirat(dir.as_raw_fd(), n.as_ptr(), 0o755) } != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    at(Some(&dir), p, libc::O_RDONLY | libc::O_DIRECTORY, 0)?
                }
                r => r?,
            };
        }
        Ok((dir, name))
    }

    /// A new file only: what is there already stays.
    pub fn create(&self, data: &[u8]) -> io::Result<()> {
        let (dir, _) = self.parent()?;
        let name = Path::new(self.rel.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?);
        at(Some(&dir), name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o644)?.write_all(data)
    }

    /// Whole or not at all: a new file with a name nobody can guess, then a rename.
    pub fn write(&self, data: &[u8]) -> io::Result<()> {
        let mode = self.open().and_then(|f| f.metadata()).map(|m| m.permissions().mode() & 0o777).unwrap_or(0o644);
        let (dir, name) = self.parent()?;
        let tmp = PathBuf::from(format!(".lumen-{}", random()?));
        let tmp_c = c(&tmp)?;
        let done = (|| {
            // O_EXCL: a link planted under this name is an error, not a way through.
            let mut f = at(Some(&dir), &tmp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)?;
            f.write_all(data)?;
            f.set_permissions(fs::Permissions::from_mode(mode))?;
            // SAFETY: valid folder handles and NUL-terminated names. rename replaces a link
            // itself and never follows it.
            match unsafe { libc::renameat(dir.as_raw_fd(), tmp_c.as_ptr(), dir.as_raw_fd(), name.as_ptr()) } {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            }
        })();
        if done.is_err() {
            // SAFETY: as above.
            unsafe { libc::unlinkat(dir.as_raw_fd(), tmp_c.as_ptr(), 0) };
        }
        done
    }

    pub fn remove(&self) -> io::Result<()> {
        let (dir, name) = self.parent()?;
        // SAFETY: a valid folder handle and a NUL-terminated name.
        match unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// Names in this folder: (name, is a folder). Links are left out.
    pub fn list(&self) -> io::Result<Vec<(String, bool)>> {
        let d = self.open()?;
        let mut v: Vec<(String, bool)> = fs::read_dir(format!("/proc/self/fd/{}", d.as_raw_fd()))?
            .flatten()
            .filter_map(|e| {
                let t = e.file_type().ok()?;
                (!t.is_symlink()).then(|| (e.file_name().to_string_lossy().into_owned(), t.is_dir()))
            })
            .collect();
        v.sort();
        Ok(v)
    }

    pub fn join(&self, name: &str) -> io::Result<Place> {
        Ok(Place { root: self.root.as_ref().map(|r| r.try_clone()).transpose()?, rel: self.rel.join(name) })
    }
}

pub fn random() -> io::Result<String> {
    let mut b = [0u8; 12];
    File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn links_are_never_followed() {
        let d = std::env::temp_dir().join(format!("lumen-files-{}", random().unwrap()));
        let (root, out) = (d.join("p"), d.join("out"));
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("secret"), "s").unwrap();
        let root = fs::canonicalize(root).unwrap();
        let at = |r: &str| Place::new(Some(&root), &root.join(r)).unwrap();
        at("sub/deep/a.txt").write(b"one").unwrap();
        assert_eq!(at("sub/deep/a.txt").text().unwrap(), "one");
        // The folder is swapped for a link after the check.
        symlink(&out, root.join("swap")).unwrap();
        assert!(at("swap/secret").read().is_err() && at("swap/new").write(b"x").is_err() && !out.join("new").exists());
        assert!(at("swap").list().is_err());
        // The file itself is a link: replaced, its far end untouched.
        symlink(out.join("secret"), root.join("link")).unwrap();
        assert!(at("link").read().is_err());
        at("link").write(b"mine").unwrap();
        assert_eq!(fs::read_to_string(out.join("secret")).unwrap(), "s");
        assert!(Place::new(Some(&root), &out).is_err() && at("../out/secret").read().is_err());
        fs::set_permissions(root.join("sub/deep/a.txt"), fs::Permissions::from_mode(0o755)).unwrap();
        at("sub/deep/a.txt").write(b"two").unwrap();
        assert_eq!(fs::metadata(root.join("sub/deep/a.txt")).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::read_dir(root.join("sub/deep")).unwrap().count(), 1, "no temporary file stays");
        at("sub/deep/a.txt").remove().unwrap();
        fs::remove_dir_all(d).unwrap();
    }
}
