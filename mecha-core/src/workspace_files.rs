//! Directory-relative attachment I/O. The workspace is trusted; its contents
//! are not. Hold directory descriptors across creation/open so a replaced
//! `inbox` or intermediate path cannot redirect an operation through a symlink.

use crate::tool::ToolCtx;
use std::ffi::{CStr, CString, OsStr};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

pub struct WorkspaceFiles {
    root: PathBuf,
    directory: File,
}

fn component(name: &OsStr) -> io::Result<CString> {
    let path = Path::new(name);
    if path.components().count() != 1
        || !matches!(path.components().next(), Some(Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected one filename",
        ));
    }
    CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in filename"))
}

pub(crate) fn open_at(parent: &File, name: &OsStr, flags: i32) -> io::Result<File> {
    let name = component(name)?;
    // SAFETY: parent is a live directory descriptor; name is NUL terminated.
    // A successful descriptor is transferred exactly once to File.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            0o600,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// A filename from somewhere else, tamed to one path component: the final
/// segment of whatever was said, characters outside `[A-Za-z0-9._-]`
/// replaced, length capped, and never dot-leading (a name like `.bashrc` —
/// or `..` — must not survive as itself). `fallback` when nothing is left.
/// Sanitized rather than refused because the common case is a camera roll's
/// `IMG_0231 (1).jpg` or a mail attachment's `Quote (final).pdf`, and a door
/// that bounces the normal case teaches people to rename files for their own
/// harness. One function for every door that names a file from outside: the
/// web upload and an MCP server's saved file.
pub fn tame_filename(name: &str, fallback: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut tamed: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .take(120)
        .collect();
    while tamed.starts_with('.') {
        tamed.remove(0);
    }
    if tamed.is_empty() {
        tamed = fallback.into();
    }
    tamed
}

impl WorkspaceFiles {
    pub fn open(workspace: &Path) -> io::Result<Self> {
        let root = workspace.canonicalize()?;
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&root)?;
        Ok(Self { root, directory })
    }

    /// Atomically reserve a free inbox filename. Existing files, including
    /// dangling symlinks, are collisions; they are never opened or overwritten.
    pub fn upload(&self, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        self.save_new(c"inbox", name, bytes)
    }

    /// Write `bytes` as a *new* file in the workspace's `folder` (one
    /// component, made 0700 if absent), and return its workspace-relative
    /// path. The name is reserved by the kernel (`O_CREAT | O_EXCL`), so an
    /// existing file — a dangling symlink included — is a collision that
    /// gets a numbered sibling, never an overwrite; and every step opens
    /// relative to a held descriptor with `O_NOFOLLOW`, so a `folder`
    /// replaced by a symlink cannot redirect the write out of the jail.
    pub fn save_new(&self, folder: &CStr, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        component(OsStr::new(name))?;
        let folder_name = OsStr::from_bytes(folder.to_bytes());
        component(folder_name)?;
        // SAFETY: live directory fd and a NUL-terminated component.
        if unsafe { libc::mkdirat(self.directory.as_raw_fd(), folder.as_ptr(), 0o700) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e);
            }
        }
        let inbox = open_at(
            &self.directory,
            folder_name,
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?;
        // A bounded collision search prevents a populated directory wedging
        // a request. Each candidate is reserved by the kernel, not exists().
        for n in 1..=1000 {
            let candidate = if n == 1 {
                name.to_owned()
            } else {
                match name.rsplit_once('.') {
                    Some((stem, ext)) => format!("{stem}-{n}.{ext}"),
                    None => format!("{name}-{n}"),
                }
            };
            match open_at(
                &inbox,
                OsStr::new(&candidate),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            ) {
                Ok(mut file) => {
                    file.write_all(bytes)?;
                    return Ok(Path::new(folder_name).join(candidate));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "too many files with this name; rename the upload",
        ))
    }

    /// Resolve through the normal jail, then open each canonical component
    /// relative to a held descriptor without following replacement symlinks.
    /// Return a regular file handle, never a FIFO/device that can block a read.
    pub fn read(&self, path: &str) -> io::Result<(File, PathBuf)> {
        let ctx = ToolCtx {
            workspace: self.root.clone(),
            spill_dir: None,
            ..ToolCtx::default()
        };
        let target = ctx
            .resolve(path)
            .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.to_string()))?;
        let relative = target.strip_prefix(&self.root).map_err(io::Error::other)?;
        let mut parts = relative.components().peekable();
        let mut parent = self.directory.try_clone()?;
        while let Some(part) = parts.next() {
            let Component::Normal(name) = part else {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "invalid path component",
                ));
            };
            if parts.peek().is_some() {
                parent = open_at(&parent, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
            } else {
                let file = open_at(&parent, name, libc::O_RDONLY | libc::O_NONBLOCK)?;
                if !file.metadata()?.is_file() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "not a regular file",
                    ));
                }
                return Ok((file, target));
            }
        }
        Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_uploads_reserve_distinct_files() {
        let root = std::env::temp_dir().join(format!("mecha-upload-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let files = WorkspaceFiles::open(&root).unwrap();
        let names = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..12)
                .map(|n| {
                    let files = &files;
                    scope.spawn(move || (files.upload("photo.jpg", &[n]).unwrap(), n))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });
        for (name, n) in names {
            assert_eq!(std::fs::read(root.join(name)).unwrap(), [n]);
        }
        for invalid in ["../escape", "/tmp/escape", "..", "", "sub/file"] {
            assert!(files.upload(invalid, b"x").is_err());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_saved_file_is_new_in_its_folder_and_never_follows_a_planted_link() {
        let root = std::env::temp_dir().join(format!("mecha-save-{}", uuid::Uuid::new_v4()));
        let outside = std::env::temp_dir().join(format!("mecha-save-out-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let files = WorkspaceFiles::open(&root).unwrap();
        let first = files.save_new(c"attachments", "quote.pdf", b"one").unwrap();
        let second = files.save_new(c"attachments", "quote.pdf", b"two").unwrap();
        assert_eq!(first, Path::new("attachments/quote.pdf"));
        assert_eq!(second, Path::new("attachments/quote-2.pdf"));
        assert_eq!(std::fs::read(root.join(&first)).unwrap(), b"one");
        // A folder swapped for a link out of the jail is refused, not followed.
        std::fs::remove_dir_all(root.join("attachments")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("attachments")).unwrap();
        assert!(files.save_new(c"attachments", "quote.pdf", b"x").is_err());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        for folder in [c"..", c"a/b", c""] {
            assert!(files.save_new(folder, "f", b"x").is_err());
        }
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn a_name_from_outside_is_one_tame_component() {
        assert_eq!(tame_filename("Quote (final).pdf", "x"), "Quote__final_.pdf");
        assert_eq!(tame_filename("../../.bashrc", "x"), "bashrc");
        assert_eq!(tame_filename("C:\\evil\\run.exe", "x"), "run.exe");
        assert_eq!(tame_filename("..", "attachment"), "attachment");
        assert_eq!(tame_filename("", "attachment"), "attachment");
        assert_eq!(tame_filename(&"a".repeat(500), "x").len(), 120);
    }

    #[test]
    fn downloads_allow_internal_links_and_refuse_external_links_and_directories() {
        let root = std::env::temp_dir().join(format!("mecha-download-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("file"), "inside").unwrap();
        std::os::unix::fs::symlink("file", root.join("link")).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", root.join("outside")).unwrap();
        let files = WorkspaceFiles::open(&root).unwrap();
        assert!(files.read("link").is_ok());
        assert!(files.read("outside").is_err());
        assert!(files.read(".").is_err());
        assert!(files.read("../elsewhere").is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
