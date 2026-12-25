//! Small filesystem helpers shared across commands.
//!
//! These are generic, best-effort helpers that are not specific to any one
//! command's domain (detection, init, or a hook), so they live here rather than
//! being tied to a single module.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::ffi::{CStr, CString};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

pub const MAX_DIRECTORY_COMPONENTS: usize = 128;

const STAGING_ATTEMPTS: usize = 16;
static STAGING_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Atomically open `path` for reading, requiring it to be a regular file.
///
/// Repo-controlled paths (e.g. `pyproject.toml`, `.lgtm/config.json`) may be
/// planted as FIFOs, devices, sockets, or symlinks. A prior "stat the path, then
/// open it" sequence is a TOCTOU hole: a concurrent swap to a FIFO or symlink
/// between the check and the open can hang the reader forever or follow the
/// symlink out of the repo. This helper closes both holes atomically.
///
/// On unix the open uses `O_NOFOLLOW` (a final-component symlink fails the open
/// with `ELOOP` rather than being followed) and `O_NONBLOCK` (opening a FIFO with
/// no writer returns immediately instead of blocking). The type is then verified
/// by `fstat`-ing the *open* descriptor via [`File::metadata`] — the same object
/// that will be read — so no window exists between the type check and the read.
/// A regular file never blocks on a normal `read`, so `O_NONBLOCK` on the open
/// descriptor is harmless once the type is confirmed. A non-regular open target
/// (FIFO, device, socket) is closed and reported as absent (`Ok(None)`).
///
/// On non-unix targets those open flags do not exist, so the symlink rejection is
/// best-effort: a pre-open `symlink_metadata` check rejects a final-component
/// symlink and the post-open [`File::metadata`] check still rejects non-regular
/// targets, but a residual TOCTOU window remains between the pre-open check and
/// the open. This is atomic only on unix; non-unix is not a supported deployment
/// target for hooks in the MVP.
///
/// Returns `Ok(Some(file))` for a regular file, `Ok(None)` when the path is
/// absent or is not a regular file, and `Err` for any other I/O failure (e.g. a
/// permission error) so callers can distinguish "nothing to read" from a real
/// fault.
pub fn open_regular_file(path: &Path) -> io::Result<Option<File>> {
    let open_result = open_no_follow_nonblock(path);
    let file = match open_result {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) if is_symlink_open_rejection(&error) => return Ok(None),
        Err(error) => return Err(error),
    };

    match file.metadata() {
        Ok(metadata) if metadata.file_type().is_file() => Ok(Some(file)),
        Ok(_) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Open a configured repository-relative directory without following any
/// symlink component. The returned descriptor is a directory capability that
/// callers can retain through process creation.
#[cfg(unix)]
pub fn open_directory_capability(
    repository_root: &Path,
    workspace_root: &Path,
    cwd: &Path,
) -> io::Result<File> {
    let workspace = safe_relative_components(workspace_root)?;
    let cwd_components = safe_relative_components(cwd)?;
    if !cwd_components.starts_with(&workspace) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "cwd is outside the workspace root",
        ));
    }

    let mut directory = open_repository_directory(repository_root)?;
    for component in cwd_components {
        directory = open_directory_component(&directory, &component)?;
    }
    #[cfg(target_os = "linux")]
    prove_directory_search_access(&directory)?;
    Ok(directory)
}

#[cfg(not(unix))]
pub fn open_directory_capability(
    _repository_root: &Path,
    _workspace_root: &Path,
    _cwd: &Path,
) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "directory containment is unavailable on this platform",
    ))
}

#[cfg(unix)]
pub fn directory_identity(directory: &File) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt;

    let metadata = directory.metadata()?;
    Ok(format!("{}:{}", metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
pub fn directory_identity(_directory: &File) -> io::Result<String> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "directory identity is unavailable on this platform",
    ))
}

/// Resolve an opened directory capability through its stable descriptor path.
/// Linux's proc descriptor link identifies the directory that was opened,
/// rather than re-resolving a mutable pathname. Other targets fail closed so
/// callers retain obligations when this snapshot cannot be proven.
#[cfg(target_os = "linux")]
pub fn opened_directory_path(directory: &File) -> io::Result<PathBuf> {
    std::fs::read_link(format!("/proc/self/fd/{}", directory.as_raw_fd()))
}

#[cfg(all(unix, not(target_os = "linux")))]
pub fn opened_directory_path(_directory: &File) -> io::Result<PathBuf> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "opened directory paths are unavailable on this platform",
    ))
}

#[cfg(not(unix))]
pub fn opened_directory_path(_directory: &File) -> io::Result<PathBuf> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "opened directory paths are unavailable on this platform",
    ))
}

#[cfg(unix)]
pub fn directory_contains_executable(directory: &File, path: &Path) -> io::Result<bool> {
    if path.is_absolute() {
        return Ok(false);
    }
    metadata_and_execute_access(directory.as_raw_fd(), path)
}

#[cfg(not(unix))]
pub fn directory_contains_executable(_directory: &File, _path: &Path) -> io::Result<bool> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "descriptor-relative file lookup is unavailable on this platform",
    ))
}

#[cfg(unix)]
pub fn absolute_file_is_executable(path: &Path) -> io::Result<bool> {
    metadata_and_execute_access(libc::AT_FDCWD, path)
}

#[cfg(not(unix))]
pub fn absolute_file_is_executable(path: &Path) -> io::Result<bool> {
    Ok(path.is_file())
}

#[cfg(unix)]
fn metadata_and_execute_access(directory_fd: libc::c_int, path: &Path) -> io::Result<bool> {
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
    let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: the descriptor is live and path is NUL-free. fstatat follows
    // executable-path symlinks like runtime exec while inspecting metadata;
    // it never opens the final target, so devices and FIFOs are not opened.
    let result = unsafe { libc::fstatat(directory_fd, path.as_ptr(), metadata.as_mut_ptr(), 0) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatat initialized metadata when it returned success.
    let metadata = unsafe { metadata.assume_init() };
    if metadata.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Ok(false);
    }
    // SAFETY: path is NUL-free and the descriptor/path pair is the same one
    // used for the metadata probe. AT_EACCESS checks effective credentials.
    let accessible =
        unsafe { libc::faccessat(directory_fd, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) };
    if accessible == 0 {
        Ok(true)
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(unix)]
fn safe_relative_components(path: &Path) -> io::Result<Vec<CString>> {
    let mut components = Vec::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(value) => {
                components.push(CString::new(value.as_bytes()).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                })?)
            }
            std::path::Component::RootDir
            | std::path::Component::Prefix(_)
            | std::path::Component::ParentDir => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "path must be repository-relative without parent components",
                ));
            }
        }
    }
    if components.len() > MAX_DIRECTORY_COMPONENTS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path has too many directory components",
        ));
    }
    Ok(components)
}

#[cfg(target_os = "linux")]
fn directory_open_flags() -> libc::c_int {
    libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW
}

#[cfg(all(unix, not(target_os = "linux")))]
fn directory_open_flags() -> libc::c_int {
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW
}

#[cfg(target_os = "linux")]
fn prove_directory_search_access(directory: &File) -> io::Result<()> {
    let current_directory = b".\0";
    // SAFETY: the descriptor is borrowed for this call and the path is a
    // static NUL-terminated string. AT_EACCESS checks effective credentials.
    let result = unsafe {
        libc::faccessat(
            directory.as_raw_fd(),
            current_directory.as_ptr().cast(),
            libc::X_OK,
            libc::AT_EACCESS,
        )
    };
    (result == 0)
        .then_some(())
        .ok_or_else(io::Error::last_os_error)
}

#[cfg(unix)]
fn open_repository_directory(path: &Path) -> io::Result<File> {
    let mut directory = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(directory_open_flags())
        .open(if path.is_absolute() {
            Path::new("/")
        } else {
            Path::new(".")
        })?;
    for component in path.components() {
        match component {
            std::path::Component::CurDir | std::path::Component::RootDir => {}
            std::path::Component::Normal(value) => {
                let component = CString::new(value.as_bytes()).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
                })?;
                directory = open_directory_component(&directory, &component)?;
            }
            std::path::Component::ParentDir | std::path::Component::Prefix(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "repository root must not contain parent or prefix components",
                ));
            }
        }
    }
    Ok(directory)
}

#[cfg(unix)]
fn open_directory_component(parent: &File, component: &CStr) -> io::Result<File> {
    // SAFETY: the component is NUL-free and the descriptor is borrowed only
    // for this call. O_NOFOLLOW rejects symlink components atomically, while
    // O_CLOEXEC keeps the capability out of children.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            component.as_ptr(),
            directory_open_flags(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a newly opened descriptor owned by this File.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Open `path` without following a final-component symlink and without blocking
/// on a FIFO.
///
/// On unix both properties are enforced atomically by the open itself via
/// `O_NOFOLLOW` and `O_NONBLOCK`.
///
/// On non-unix targets neither flag exists. The symlink defense is best-effort:
/// a pre-open `symlink_metadata` check rejects a final-component symlink (mapped
/// to [`io::ErrorKind::NotFound`] so [`open_regular_file`] treats it as absent),
/// and the post-open [`File::metadata`] check in [`open_regular_file`] still
/// rejects non-regular targets. A residual TOCTOU window remains between the
/// pre-open check and the open, and a FIFO can still block the open. Both are
/// accepted because non-unix is not a supported deployment target for hooks in
/// the MVP; the guarantee is atomic only on unix.
#[cfg(unix)]
fn open_no_follow_nonblock(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
fn open_no_follow_nonblock(path: &Path) -> io::Result<File> {
    if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "refusing to open symlink",
        ));
    }
    File::open(path)
}

/// True when an open error is the kernel refusing to follow a final-component
/// symlink under `O_NOFOLLOW`. Linux reports this as `ELOOP` and some BSDs as
/// `EMLINK`; either way the target is a symlink, which callers treat as absent.
#[cfg(unix)]
fn is_symlink_open_rejection(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(code) if code == libc::ELOOP || code == libc::EMLINK)
}

#[cfg(not(unix))]
fn is_symlink_open_rejection(_error: &io::Error) -> bool {
    false
}

/// Ensure one repository-controlled directory exists without following a symlink.
///
/// Callers create each required directory from the trusted root downward so a
/// symlinked `.lgtm` or `evidence` component cannot redirect writes elsewhere.
pub fn ensure_directory(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is not a regular directory",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => std::fs::create_dir(path),
        Err(error) => Err(error),
    }
}

/// Return whether any bounded filesystem component is a symlink or cannot be
/// inspected. The check walks each prefix with `symlink_metadata`, so it does
/// not follow the component it is checking. An unavailable prefix is treated
/// as uncertain so callers fail closed rather than canonicalizing an unchecked
/// path.
pub(crate) fn path_contains_symlink(path: &Path) -> bool {
    let mut current = PathBuf::new();
    for (index, component) in path.components().enumerate() {
        if index >= MAX_DIRECTORY_COMPONENTS {
            return true;
        }
        current.push(component.as_os_str());
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => return true,
            Ok(_) => {}
            Err(_) => return true,
        }
    }
    false
}

/// A private scratch directory beside a publication target, on the same
/// filesystem as the target so its entries can be renamed into place.
///
/// Stage output in entries *inside* this directory, then publish one with
/// [`rename_no_replace`] or [`exchange_paths`]. Publishing the staging directory
/// itself would give the target its `0700` mode. Dropping the value removes the
/// directory and everything left in it, including a tree swapped out of the
/// target.
#[derive(Debug)]
pub struct StagingDirectory {
    path: PathBuf,
}

impl StagingDirectory {
    /// Exclusively create a new directory in `target`'s parent, which must
    /// already exist. On Unix it is created with mode `0700`. Existing entries
    /// are never opened, followed, reused, altered or removed.
    pub fn create_beside(target: &Path) -> io::Result<Self> {
        let parent = match target.parent() {
            Some(parent) if parent.as_os_str().is_empty() => Path::new("."),
            Some(parent) => parent,
            None => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "staging target has no parent directory",
                ));
            }
        };
        Self::create_from_names(
            parent,
            std::iter::repeat_with(staging_name).take(STAGING_ATTEMPTS),
        )
    }

    fn create_from_names(
        parent: &Path,
        names: impl IntoIterator<Item = String>,
    ) -> io::Result<Self> {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        for name in names {
            let path = parent.join(name);
            match builder.create(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "no unused staging directory name found",
        ))
    }

    /// Location of the staging directory.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        // Cleanup is best effort: Drop cannot report failure, publication has
        // already succeeded or failed, and residue stays in a private directory.
        // remove_dir_all removes symlinks inside the tree without following them.
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn staging_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let counter = STAGING_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!(".lgtm-staging-{}-{nanos}-{counter}", std::process::id())
}

/// Create `path`, which must not exist (not even as a dangling symlink), then
/// write `contents` and sync them to disk.
pub fn write_new_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = File::options().write(true).create_new(true).open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

/// Atomically replace `target` with a file holding `contents`, staged through a
/// [`StagingDirectory`]. The parent of `target` must already exist.
///
/// On Unix an existing regular target keeps its mode; a new one gets the umask
/// default. A symlink target is itself replaced and its destination is left
/// untouched. A directory target is an error.
pub fn publish_file(target: &Path, contents: &[u8]) -> io::Result<()> {
    let staging = StagingDirectory::create_beside(target)?;
    let staged = staging.path().join("staged");
    write_new_file(&staged, contents)?;
    #[cfg(unix)]
    match std::fs::symlink_metadata(target) {
        Ok(metadata) if metadata.is_file() => {
            std::fs::set_permissions(&staged, metadata.permissions())?;
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    std::fs::rename(&staged, target)
}

/// Atomically rename `from` to `to`, failing if `to` exists in any form,
/// including as a dangling symlink. Both paths must be on the same filesystem.
///
/// Fails with [`io::ErrorKind::Unsupported`] outside Linux and macOS. A kernel or
/// filesystem lacking the operation returns its OS error; there is no
/// non-atomic fallback.
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    publish(from, to, Publication::NoReplace)
}

/// Atomically swap two existing entries on the same filesystem. On failure
/// neither path changes. Platform support matches [`rename_no_replace`].
pub fn exchange_paths(a: &Path, b: &Path) -> io::Result<()> {
    publish(a, b, Publication::Exchange)
}

#[derive(Clone, Copy)]
enum Publication {
    NoReplace,
    Exchange,
}

#[cfg(target_os = "linux")]
fn publish(from: &Path, to: &Path, publication: Publication) -> io::Result<()> {
    let flags = match publication {
        Publication::NoReplace => libc::RENAME_NOREPLACE,
        Publication::Exchange => libc::RENAME_EXCHANGE,
    };
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // The raw syscall is used because libc exposes no renameat2 wrapper for musl.
    // SAFETY: both strings are NUL-terminated and outlive the call, the argument
    // types match renameat2(2), and the kernel does not retain the pointers.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            flags,
        )
    };
    (result == 0)
        .then_some(())
        .ok_or_else(io::Error::last_os_error)
}

#[cfg(target_os = "macos")]
fn publish(from: &Path, to: &Path, publication: Publication) -> io::Result<()> {
    let flags = match publication {
        Publication::NoReplace => libc::RENAME_EXCL,
        Publication::Exchange => libc::RENAME_SWAP,
    };
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both strings are NUL-terminated and outlive the call, and
    // renamex_np does not retain the pointers.
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), flags) };
    (result == 0)
        .then_some(())
        .ok_or_else(io::Error::last_os_error)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn publish(_from: &Path, _to: &Path, _publication: Publication) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "atomic publication is unavailable on this platform",
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    // Descriptor-relative containment is the Linux production path; non-Linux
    // command execution deliberately reports containment unavailable.
    #[cfg(target_os = "linux")]
    #[test]
    fn directory_capability_rejects_escape_and_symlink_components() {
        let root = std::env::temp_dir().join(format!("lgtm-fsutil-{}", std::process::id()));
        let outside = root.join("outside");
        std::fs::create_dir_all(root.join("workspace/src")).expect("workspace fixture");
        std::fs::create_dir(&outside).expect("outside fixture");
        std::os::unix::fs::symlink(&outside, root.join("workspace/link")).expect("symlink fixture");

        assert!(
            open_directory_capability(&root, Path::new("workspace"), Path::new("workspace/src"))
                .is_ok()
        );
        assert!(
            open_directory_capability(&root, Path::new("workspace"), Path::new("workspace/link"))
                .is_err()
        );
        assert!(
            open_directory_capability(
                &root,
                Path::new("workspace"),
                Path::new("workspace/../outside")
            )
            .is_err()
        );
        assert!(
            open_directory_capability(&root, Path::new("workspace"), Path::new("workspace2"))
                .is_err()
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn required_bounded_reader_accepts_exact_limit_and_rejects_one_byte_over() {
        const MAX: u64 = 256 * 1024;
        let root = std::env::temp_dir().join(format!(
            "lgtm-fsutil-required-boundary-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("boundary fixture");
        let root = std::fs::canonicalize(root).expect("canonical boundary fixture");
        let path = root.join("source.rs");
        let exact = "x".repeat(MAX as usize);
        std::fs::write(&path, exact.as_bytes()).expect("exact-size source");
        assert_eq!(
            read_required_bounded(&path, MAX).as_deref(),
            Some(exact.as_str()),
            "an exact-size valid UTF-8 file is accepted"
        );

        let mut oversized = exact.into_bytes();
        oversized.push(b'x');
        std::fs::write(&path, oversized).expect("oversized source");
        assert!(
            read_required_bounded(&path, MAX).is_none(),
            "one byte over the limit is uncertain"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn path_component_limit_accepts_exact_depth_and_rejects_one_over() {
        let root = std::env::temp_dir().join(format!(
            "lgtm-fsutil-component-boundary-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("component-boundary fixture");
        let root = std::fs::canonicalize(root).expect("canonical component-boundary fixture");
        let root_components = root.components().count();
        let exact_directory_count = MAX_DIRECTORY_COMPONENTS
            .checked_sub(root_components + 1)
            .expect("temporary root leaves room for an exact-depth file");
        let mut exact_directory = root.clone();
        for index in 0..exact_directory_count {
            exact_directory.push(format!("d{index}"));
        }
        std::fs::create_dir_all(&exact_directory).expect("exact-depth directories");
        let exact_file = exact_directory.join("source.rs");
        std::fs::write(&exact_file, "fn exact() {}\n").expect("exact-depth source");
        assert!(
            !path_contains_symlink(&exact_file),
            "a regular path at the component limit is inspected successfully"
        );

        let over_directory = exact_directory.join("over");
        std::fs::create_dir(&over_directory).expect("one-over directory");
        let over_file = over_directory.join("source.rs");
        std::fs::write(&over_file, "fn over() {}\n").expect("one-over source");
        assert!(
            path_contains_symlink(&over_file),
            "a path one component over the limit is uncertain"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn required_bounded_reader_rejects_final_component_symlink() {
        let root = std::env::temp_dir().join(format!(
            "lgtm-fsutil-required-symlink-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("symlink fixture");
        let root = std::fs::canonicalize(root).expect("canonical symlink fixture");
        let target = root.join("target.rs");
        let link = root.join("source.rs");
        std::fs::write(&target, "fn target() {}\n").expect("symlink target source");
        std::os::unix::fs::symlink(&target, &link).expect("final-component symlink fixture");
        assert!(
            read_required_bounded(&link, 256 * 1024).is_none(),
            "a final-component symlink is uncertain"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn required_bounded_reader_rejects_symlinked_ancestor() {
        let root = std::env::temp_dir().join(format!(
            "lgtm-fsutil-required-ancestor-symlink-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("real")).expect("ancestor fixture");
        let root = std::fs::canonicalize(root).expect("canonical ancestor fixture");
        let target = root.join("real/source.rs");
        let link = root.join("alias");
        let descendant = link.join("source.rs");
        std::fs::write(&target, "fn target() {}\n").expect("regular supported descendant");
        std::os::unix::fs::symlink("real", &link).expect("symlinked ancestor directory");
        assert!(
            std::fs::symlink_metadata(&target)
                .expect("descendant metadata")
                .is_file(),
            "the descendant target is a regular file"
        );
        assert!(
            read_required_bounded(&descendant, 256 * 1024).is_none(),
            "a symlinked ancestor is uncertain"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn required_bounded_reader_rejects_read_error_from_regular_proc_path() {
        let path_text = format!("/proc/{}/mem", std::process::id());
        let path = Path::new(&path_text);
        assert!(
            !path_contains_symlink(path),
            "the read path must be accepted"
        );
        let metadata = std::fs::symlink_metadata(path).expect("proc memory metadata");
        assert!(
            metadata.file_type().is_file(),
            "/proc/self/mem must remain a regular proc path for this fixture"
        );
        let file = open_regular_file(path)
            .expect("opening proc memory should report the descriptor")
            .expect("proc memory should open as a regular file");
        let opened_metadata = file.metadata().expect("opened proc memory metadata");
        assert!(
            opened_metadata.file_type().is_file(),
            "open_regular_file must verify the opened descriptor is regular"
        );
        let mut contents = Vec::new();
        assert!(
            file.take(256 * 1024 + 1)
                .read_to_end(&mut contents)
                .is_err(),
            "a bounded read on the opened proc descriptor must fail"
        );
        assert!(
            read_required_bounded(path, 256 * 1024).is_none(),
            "a read error from a regular proc path is uncertain"
        );
    }

    fn scratch() -> StagingDirectory {
        StagingDirectory::create_beside(&std::env::temp_dir().join("lgtm-fsutil"))
            .expect("scratch directory")
    }

    fn tree(path: &Path, contents: &str) {
        std::fs::create_dir(path).expect("tree directory");
        std::fs::write(path.join("sentinel"), contents).expect("tree sentinel");
    }

    fn sentinel(path: &Path) -> String {
        std::fs::read_to_string(path.join("sentinel")).expect("sentinel contents")
    }

    #[test]
    fn staging_skips_planted_entries_without_touching_them() {
        let root = scratch();
        let root = root.path();
        std::fs::write(root.join("file"), "file").expect("planted file");
        tree(&root.join("directory"), "directory");
        tree(&root.join("outside"), "outside");
        std::os::unix::fs::symlink("outside", root.join("link")).expect("planted link");
        std::os::unix::fs::symlink("missing", root.join("dangling")).expect("dangling link");
        let planted = ["file", "directory", "link", "dangling"].map(String::from);

        let exhausted = StagingDirectory::create_from_names(root, planted.clone())
            .expect_err("every candidate is taken");
        assert_eq!(exhausted.kind(), io::ErrorKind::AlreadyExists);
        let names = planted.into_iter().chain(["fresh".to_string()]);
        let staging = StagingDirectory::create_from_names(root, names).expect("free name");
        assert_eq!(staging.path(), root.join("fresh"));
        drop(staging);

        assert_eq!(std::fs::read_to_string(root.join("file")).unwrap(), "file");
        assert_eq!(sentinel(&root.join("directory")), "directory");
        assert_eq!(sentinel(&root.join("link")), "outside");
        assert!(root.join("link").is_symlink() && root.join("dangling").is_symlink());
        assert!(!root.join("missing").exists() && !root.join("fresh").exists());
    }

    #[test]
    fn staging_is_private_and_drop_removes_only_its_own_tree() {
        use std::os::unix::fs::PermissionsExt;

        let root = scratch();
        tree(&root.path().join("outside"), "outside");
        let target = root.path().join("target");
        let staging = StagingDirectory::create_beside(&target).expect("staging");
        let sibling = StagingDirectory::create_beside(&target).expect("second staging");
        assert_ne!(staging.path(), sibling.path());
        assert_eq!(staging.path().parent(), Some(root.path()));
        let mode = std::fs::metadata(staging.path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o700);
        std::os::unix::fs::symlink(root.path().join("outside"), staging.path().join("link"))
            .expect("link inside staging");
        let removed = staging.path().to_path_buf();
        drop(staging);

        assert!(!removed.exists());
        assert!(sibling.path().is_dir());
        assert_eq!(sentinel(&root.path().join("outside")), "outside");
    }

    #[test]
    fn write_new_file_refuses_existing_entries() {
        let root = scratch();
        let path = root.path().join("file");
        write_new_file(&path, b"first").expect("new file");
        let link = root.path().join("dangling");
        std::os::unix::fs::symlink("missing", &link).expect("dangling link");

        for taken in [&path, &link] {
            let error = write_new_file(taken, b"second").expect_err("taken path");
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        assert!(!root.path().join("missing").exists());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn rename_no_replace_publishes_only_to_a_free_path() {
        let root = scratch();
        let root = root.path();
        let from = root.join("from");
        tree(&from, "new");
        std::fs::write(root.join("file"), "file").expect("existing file");
        tree(&root.join("directory"), "old");
        std::fs::create_dir(root.join("empty")).expect("empty directory");
        std::os::unix::fs::symlink("missing", root.join("dangling")).expect("dangling link");

        for taken in ["file", "directory", "empty", "dangling"] {
            let error = rename_no_replace(&from, &root.join(taken)).expect_err("taken path");
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{taken}");
            assert_eq!(sentinel(&from), "new");
        }
        assert_eq!(std::fs::read_to_string(root.join("file")).unwrap(), "file");
        assert_eq!(sentinel(&root.join("directory")), "old");
        assert!(
            std::fs::read_dir(root.join("empty"))
                .unwrap()
                .next()
                .is_none()
        );
        assert_eq!(
            std::fs::read_link(root.join("dangling")).unwrap(),
            Path::new("missing")
        );

        rename_no_replace(&from, &root.join("free")).expect("free path");
        assert_eq!(sentinel(&root.join("free")), "new");
        assert!(!from.exists());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn exchange_swaps_trees_or_changes_nothing() {
        let root = scratch();
        let (new, old) = (root.path().join("new"), root.path().join("old"));
        tree(&new, "new");
        tree(&old, "old");

        exchange_paths(&new, &old).expect("swap non-empty directories");
        assert_eq!(
            (sentinel(&new), sentinel(&old)),
            ("old".into(), "new".into())
        );

        let missing = root.path().join("missing");
        for (a, b) in [(&new, &missing), (&missing, &new)] {
            let error = exchange_paths(a, b).expect_err("missing side");
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
        }
        assert_eq!(sentinel(&new), "old");
        assert!(!missing.exists());

        let nul = exchange_paths(Path::new("a\0b"), &old).expect_err("interior NUL");
        assert_eq!(nul.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn publish_file_replaces_contents_and_keeps_the_target_mode() {
        use std::os::unix::fs::PermissionsExt;

        let root = scratch();
        let target = root.path().join("target");
        publish_file(&target, b"first").expect("new target");
        let reference = root.path().join("reference");
        std::fs::write(&reference, "").expect("umask reference");
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode(&target), mode(&reference));
        std::fs::remove_file(reference).expect("remove reference");

        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640))
            .expect("target mode");
        publish_file(&target, b"second").expect("existing target");
        assert_eq!(std::fs::read(&target).unwrap(), b"second");
        assert_eq!(mode(&target) & 0o7777, 0o640);
        assert_eq!(entries(root.path()), ["target"]);
    }

    #[test]
    fn publish_file_replaces_a_link_without_touching_its_destination() {
        let root = scratch();
        let (destination, target) = (root.path().join("destination"), root.path().join("target"));
        std::fs::write(&destination, "sentinel").expect("destination");
        std::os::unix::fs::symlink("destination", &target).expect("target link");

        publish_file(&target, b"new").expect("replace link");

        assert!(!target.is_symlink());
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert_eq!(std::fs::read(&destination).unwrap(), b"sentinel");
        assert_eq!(entries(root.path()), ["destination", "target"]);
    }

    #[test]
    fn publish_file_refuses_a_directory_target() {
        let root = scratch();
        let target = root.path().join("target");
        tree(&target, "kept");

        publish_file(&target, b"new").expect_err("directory target");

        assert_eq!(sentinel(&target), "kept");
        assert_eq!(entries(&target), ["sentinel"]);
        assert_eq!(entries(root.path()), ["target"]);
    }

    fn entries(path: &Path) -> Vec<std::ffi::OsString> {
        let mut names: Vec<_> = std::fs::read_dir(path)
            .expect("list directory")
            .map(|entry| entry.expect("directory entry").file_name())
            .collect();
        names.sort();
        names
    }
}

/// Read a file to a string, bounding the read at `max` bytes and treating any
/// failure (absence, unreadable, or oversized) as empty content.
///
/// Reads at most `max + 1` bytes so an oversized file is detected without
/// pulling its whole contents into memory: when more than `max` bytes are
/// present the file is treated as absent (empty string), so unbounded
/// repo-controlled content cannot force an arbitrarily large allocation. A path
/// that is not a regular file (FIFO, device, socket, or symlink) is treated as
/// empty rather than blocking: the open is atomic and refuses to follow symlinks
/// or hang on FIFOs (see [`open_regular_file`]). Used for best-effort probing of
/// repo metadata where a missing, unreadable, or implausibly large file simply
/// means "no content found".
pub fn read_optional_bounded(path: &Path, max: u64) -> String {
    let Ok(Some(file)) = open_regular_file(path) else {
        return String::new();
    };
    let mut contents = String::new();
    if file.take(max + 1).read_to_string(&mut contents).is_err() {
        return String::new();
    }
    if contents.len() as u64 > max {
        return String::new();
    }
    contents
}

/// Read a regular UTF-8 file completely when it fits within `max` bytes.
///
/// Unlike [`read_optional_bounded`], this helper preserves the distinction
/// between a successfully read file and an unavailable or incomplete one.
/// Callers that use the bytes as authorization material can therefore reject
/// absence, non-regular paths, invalid UTF-8, read failures, and oversized
/// files instead of treating them as an empty file. A bounded component walk
/// rejects a path containing a symlink before opening it; the final open still
/// enforces no-follow and regular-file checks. The `max + 1` read window keeps
/// both the read and its allocation bounded while detecting an exact one-byte
/// overflow.
pub(crate) fn read_required_bounded(path: &Path, max: u64) -> Option<String> {
    if path_contains_symlink(path) {
        return None;
    }
    let file = match open_regular_file(path) {
        Ok(Some(file)) => file,
        Ok(None) | Err(_) => return None,
    };
    let limit = max.checked_add(1)?;
    let mut contents = String::new();
    file.take(limit).read_to_string(&mut contents).ok()?;
    (contents.len() as u64 <= max).then_some(contents)
}
