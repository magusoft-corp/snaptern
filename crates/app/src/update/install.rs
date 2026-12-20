//! Unpacking a verified package next to the installation, swapping it in, opening the new
//! version and cleaning up on the next start.
//!
//! Crash safety: everything new is unpacked into a hidden sibling first; the switch is one
//! atomic rename (AppImage), one atomic exchange of two folders (Linux `renameat2`, macOS
//! `renamex_np`, with a rename pair as fallback), or per-file renames with a journal
//! (Windows portable). Any failure undoes what was done, so the old version still starts.
//! A small result file tells the next start what happened and what to delete.

use super::kind::{Install, Os};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Hidden names next to the installation; cleanup only ever deletes paths named so.
const STAGING_PREFIX: &str = ".snaptern-update";
const OLD_SUFFIX: &str = ".snaptern-old";

/// Downloads, the result file and the Windows helper live here.
pub fn updates_dir() -> PathBuf {
    snaptern_core::settings::cache_dir().join("updates")
}

/// A verified new version, unpacked and ready to switch to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub version: String,
    pub install: Install,
    /// The new AppImage, folder or app bundle (or the downloaded `.msi`).
    pub path: PathBuf,
}

/// Prepares `package` (already checked against its SHA-256) for `install`.
pub fn prepare(install: &Install, package: &Path, version: &str) -> Result<Staged, String> {
    let path = match install {
        Install::AppImage { file } => {
            check_appimage(package)?;
            let dest = hidden_sibling(file, STAGING_PREFIX);
            copy_executable(package, &dest).map_err(|e| format!("copying the update: {e}"))?;
            dest
        }
        Install::Folder { dir } => {
            let staging = if cfg!(windows) {
                // Windows renames files inside the folder, so stay on its drive.
                dir.join(format!("{STAGING_PREFIX}-{version}"))
            } else {
                parent(dir).join(format!("{STAGING_PREFIX}-{version}"))
            };
            fresh_dir(&staging)?;
            if cfg!(windows) {
                unpack_zip(package, &staging)?;
            } else {
                unpack_tar_gz(package, &staging)?;
            }
            let root = single_folder(&staging)?;
            check_folder(&root, Os::current())?;
            root
        }
        Install::MacApp { bundle } => {
            let staging = parent(bundle).join(format!("{STAGING_PREFIX}-{version}"));
            fresh_dir(&staging)?;
            // ditto keeps the bundle's symlinks, permissions and code signature intact.
            run(Command::new("/usr/bin/ditto")
                .arg("-x")
                .arg("-k")
                .arg(package)
                .arg(&staging))?;
            let app = single_folder(&staging)?;
            if !app.join("Contents/MacOS/snaptern").is_file() {
                return Err("the download doesn't contain Snaptern.app".into());
            }
            verify_bundle(&app)?;
            compress_bundle(app, &staging)
        }
        Install::Msi { .. } => package.to_path_buf(),
    };
    Ok(Staged {
        version: version.to_string(),
        install: install.clone(),
        path,
    })
}

fn verify_bundle(app: &Path) -> Result<(), String> {
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app))
    .map_err(|e| format!("the new app's signature is broken ({e})"))
}

// ditto cannot compress while extracting a ZIP, and an APFS clone would
// keep the uncompressed blocks. Keep the verified app until the copy passes
// the same signature check, including on volumes short of space.
fn compress_bundle(app: PathBuf, staging: &Path) -> PathBuf {
    let copy = staging.join("compressed.app");
    if copy.exists() {
        return app;
    }
    let result = run(Command::new("/usr/bin/ditto")
        .args(["--noclone", "--hfsCompression"])
        .arg(&app)
        .arg(&copy))
    .and_then(|()| verify_bundle(&copy));
    if let Err(error) = result {
        log::info!("keeping the uncompressed update: {error}");
        let _ = fs::remove_dir_all(copy);
        return app;
    }
    let _ = fs::remove_dir_all(app);
    copy
}

/// Switches to the staged version. Returns what to delete on the next start. On error
/// nothing has changed.
pub fn apply(staged: &Staged) -> Result<Vec<PathBuf>, String> {
    let err = |e: io::Error| format!("replacing the old version failed: {e}");
    match &staged.install {
        Install::AppImage { file } => {
            fs::rename(&staged.path, file).map_err(err)?;
            Ok(Vec::new())
        }
        Install::Folder { dir } if cfg!(windows) => {
            let mut cleanup = replace_files(dir, &staged.path).map_err(err)?;
            cleanup.extend(staging_root(&staged.path));
            Ok(cleanup)
        }
        Install::Folder { dir: target } | Install::MacApp { bundle: target } => {
            let old = swap_dirs(target, &staged.path).map_err(err)?;
            // After an exchange the old version sits where the new one was staged.
            let root = staging_root(&staged.path);
            Ok(match root {
                Some(root) if old.starts_with(&root) => vec![root],
                root => std::iter::once(old).chain(root).collect(),
            })
        }
        // msiexec replaces the files after Snaptern quits (see `windows_helper`).
        Install::Msi { .. } => Ok(Vec::new()),
    }
}

/// The `.snaptern-update-*` folder a staged path lives in.
fn staging_root(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|p| {
            is_ours(p)
                && p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(STAGING_PREFIX))
        })
        .map(Path::to_path_buf)
}

fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("/"))
}

/// `dir/.<name><suffix>`, e.g. `~/Apps/.Snaptern.AppImage.snaptern-update`.
fn hidden_sibling(path: &Path, suffix: &str) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = name.trim_start_matches('.');
    parent(path).join(format!(".{name}{suffix}"))
}

fn fresh_dir(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|e| format!("removing an old update folder: {e}"))?;
    }
    fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// An AppImage is an ELF program with the AppImage type 2 magic (`AI\x02` at byte 8).
fn check_appimage(path: &Path) -> Result<(), String> {
    use std::io::Read;
    let mut head = [0u8; 11];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .map_err(|e| format!("reading the update: {e}"))?;
    if &head[..4] == b"\x7fELF" && &head[8..11] == b"AI\x02" {
        Ok(())
    } else {
        Err("the download isn't an AppImage".into())
    }
}

fn copy_executable(from: &Path, to: &Path) -> io::Result<()> {
    let _ = fs::remove_file(to);
    fs::copy(from, to)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(to, fs::Permissions::from_mode(0o755))?;
    }
    fs::File::open(to)?.sync_all()
}

/// Unpacks a `.tar.gz`; paths that would leave `dest` are refused by the tar crate.
pub fn unpack_tar_gz(package: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(package).map_err(|e| e.to_string())?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(io::BufReader::new(file)));
    archive.set_preserve_permissions(true);
    archive
        .unpack(dest)
        .map_err(|e| format!("unpacking the update: {e}"))
}

/// Unpacks a `.zip`; entries with unsafe paths are refused by the zip crate.
pub fn unpack_zip(package: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(package).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(file)).map_err(|e| e.to_string())?;
    archive
        .extract(dest)
        .map_err(|e| format!("unpacking the update: {e}"))
}

/// The one folder a package unpacks to (`Snaptern-1.0.0-linux-x64`, `Snaptern.app`).
fn single_folder(dir: &Path) -> Result<PathBuf, String> {
    let entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n != "__MACOSX"))
        .collect();
    match entries.as_slice() {
        [one] if one.is_dir() => Ok(one.clone()),
        _ => Err("the download has an unexpected layout".into()),
    }
}

/// The unpacked folder holds a complete release: app, CLI and license notices.
fn check_folder(root: &Path, os: Os) -> Result<(), String> {
    let exe = if os == Os::Windows { ".exe" } else { "" };
    for name in [
        format!("snaptern{exe}"),
        format!("snaptern-cli{exe}"),
        "THIRD_PARTY_LICENSES".to_string(),
    ] {
        if !root.join(&name).is_file() {
            return Err(format!("the download is missing {name}"));
        }
    }
    Ok(())
}

/// Exchanges the folders `target` and `new`; afterwards `target` holds the new version.
/// Returns where the old version is now.
pub fn swap_dirs(target: &Path, new: &Path) -> io::Result<PathBuf> {
    if exchange(target, new).is_ok() {
        return Ok(new.to_path_buf());
    }
    let old = hidden_sibling(target, OLD_SUFFIX);
    if old.exists() {
        fs::remove_dir_all(&old)?;
    }
    swap_by_renames(target, new, &old)?;
    Ok(old)
}

/// `target` → `old`, then `new` → `target`; the first rename is undone if the second fails.
pub fn swap_by_renames(target: &Path, new: &Path, old: &Path) -> io::Result<()> {
    fs::rename(target, old)?;
    if let Err(e) = fs::rename(new, target) {
        if let Err(undo) = fs::rename(old, target) {
            log::error!("restoring {} failed: {undo}", target.display());
        }
        return Err(e);
    }
    Ok(())
}

/// Atomically exchanges two paths on the same file system, where supported.
#[cfg(target_os = "linux")]
fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let a = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let b = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: two valid NUL-terminated paths.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "macos")]
fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let a = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let b = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: two valid NUL-terminated paths.
    let rc = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn exchange(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

enum Step {
    CreatedDir(PathBuf),
    BackedUp { original: PathBuf, backup: PathBuf },
    Moved { from: PathBuf, to: PathBuf },
}

/// Moves every file of `staged` into `install`, renaming the files it replaces to
/// `*.snaptern-old` first (Windows allows renaming a running program, not deleting it).
/// Returns the backups to delete later; on error every step is undone.
pub fn replace_files(install: &Path, staged: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    list_files(staged, Path::new(""), &mut files)?;
    files.sort();
    let mut journal = Vec::new();
    match move_all(install, staged, &files, &mut journal) {
        Ok(()) => Ok(journal
            .into_iter()
            .filter_map(|s| match s {
                Step::BackedUp { backup, .. } => Some(backup),
                _ => None,
            })
            .collect()),
        Err(e) => {
            for step in journal.into_iter().rev() {
                let undo = match &step {
                    Step::Moved { from, to } => fs::rename(to, from),
                    Step::BackedUp { original, backup } => fs::rename(backup, original),
                    Step::CreatedDir(dir) => fs::remove_dir(dir),
                };
                if let Err(u) = undo {
                    log::error!("undoing an update step failed: {u}");
                }
            }
            Err(e)
        }
    }
}

fn move_all(
    install: &Path,
    staged: &Path,
    files: &[PathBuf],
    journal: &mut Vec<Step>,
) -> io::Result<()> {
    for rel in files {
        let dest = install.join(rel);
        let mut missing = Vec::new();
        let mut dir = dest.parent();
        while let Some(d) = dir.filter(|d| fs::symlink_metadata(d).is_err()) {
            missing.push(d.to_path_buf());
            dir = d.parent();
        }
        for d in missing.into_iter().rev() {
            fs::create_dir(&d)?;
            journal.push(Step::CreatedDir(d));
        }
        if fs::symlink_metadata(&dest).is_ok() {
            let backup = free_backup_name(&dest);
            fs::rename(&dest, &backup)?;
            journal.push(Step::BackedUp {
                original: dest.clone(),
                backup,
            });
        }
        let from = staged.join(rel);
        fs::rename(&from, &dest)?;
        journal.push(Step::Moved { from, to: dest });
    }
    Ok(())
}

/// `name.snaptern-old`, or `name.2.snaptern-old`… when an older backup is still in use.
fn free_backup_name(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    for i in 1.. {
        let candidate = if i == 1 {
            path.with_file_name(format!("{name}{OLD_SUFFIX}"))
        } else {
            path.with_file_name(format!("{name}.{i}{OLD_SUFFIX}"))
        };
        if fs::symlink_metadata(&candidate).is_err() || fs::remove_file(&candidate).is_ok() {
            return candidate;
        }
    }
    unreachable!()
}

fn list_files(root: &Path, rel: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(root.join(rel))? {
        let entry = entry?;
        let rel = rel.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            list_files(root, &rel, out)?;
        } else {
            out.push(rel);
        }
    }
    Ok(())
}

/// Only our own hidden staging folders and backups are ever deleted.
fn is_ours(path: &Path) -> bool {
    path.file_name().is_some_and(|n| {
        let n = n.to_string_lossy();
        n.starts_with(STAGING_PREFIX)
            || n.ends_with(OLD_SUFFIX)
            || (n.starts_with('.') && n.ends_with(STAGING_PREFIX))
    })
}

/// Deletes leftovers of an update (our hidden names only; errors are ignored).
pub fn cleanup(paths: &[PathBuf]) {
    for path in paths.iter().filter(|p| is_ours(p)) {
        let result = match fs::symlink_metadata(path) {
            Ok(m) if m.is_dir() => fs::remove_dir_all(path),
            Ok(_) => fs::remove_file(path),
            Err(_) => continue,
        };
        match result {
            Ok(()) => log::info!("removed {}", path.display()),
            Err(e) => log::info!("couldn't remove {}: {e}", path.display()),
        }
    }
}

/// Removes a staged update that was never installed.
pub fn discard(staged: &Staged) {
    let path = staging_root(&staged.path).unwrap_or_else(|| staged.path.clone());
    cleanup(&[path]);
}

/// What the previous run did, for the next start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Marker {
    pub from: String,
    pub to: String,
    pub cleanup: Vec<PathBuf>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Updated(String),
    Failed { version: String, error: String },
}

fn marker_path(dir: &Path) -> PathBuf {
    dir.join("result.json")
}

pub fn write_marker(dir: &Path, marker: &Marker) {
    let _ = fs::create_dir_all(dir);
    let json = serde_json::to_vec_pretty(marker).unwrap_or_default();
    let path = marker_path(dir);
    let tmp = path.with_extension("tmp");
    if let Err(e) = fs::write(&tmp, json).and_then(|_| fs::rename(&tmp, &path)) {
        log::warn!("writing {}: {e}", path.display());
    }
}

pub fn read_marker(dir: &Path) -> Option<Marker> {
    serde_json::from_slice(&fs::read(marker_path(dir)).ok()?).ok()
}

/// Reads and removes the result of an update the previous run started, deletes what it
/// left behind (on a worker thread) and reports it. `current` is this version.
pub fn take_outcome(dir: &Path, current: &str) -> Option<Outcome> {
    let marker = read_marker(dir)?;
    let _ = fs::remove_file(marker_path(dir));
    let outcome = outcome(&marker, current);
    let mut paths = marker.cleanup.clone();
    let updated = matches!(outcome, Some(Outcome::Updated(_)));
    let dir = dir.to_path_buf();
    std::thread::spawn(move || {
        cleanup(&paths);
        if updated {
            // Downloaded packages and the Windows helper aren't needed any more.
            paths = fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .collect();
            for p in paths {
                let _ = if p.is_dir() {
                    fs::remove_dir_all(&p)
                } else {
                    fs::remove_file(&p)
                };
            }
        }
    });
    outcome
}

pub fn outcome(marker: &Marker, current: &str) -> Option<Outcome> {
    if marker.to == current {
        Some(Outcome::Updated(marker.to.clone()))
    } else if marker.from == current {
        Some(Outcome::Failed {
            version: marker.to.clone(),
            error: marker
                .error
                .clone()
                .unwrap_or_else(|| "The update didn't finish.".to_string()),
        })
    } else {
        None
    }
}

/// The program that opens the installed version once this process has exited.
pub fn relaunch_command(install: &Install) -> Command {
    let pid = std::process::id().to_string();
    #[cfg(unix)]
    {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(concat!(
                r#"i=0; while kill -0 "$1" 2>/dev/null && [ $i -lt 300 ]; do sleep 0.2; i=$((i+1)); done; "#,
                r#"shift; exec "$@" >/dev/null 2>&1"#
            ))
            .arg("sh")
            .arg(&pid);
        match install {
            Install::MacApp { bundle } => {
                cmd.arg("/usr/bin/open").arg("-n").arg(bundle);
            }
            Install::AppImage { file } => {
                cmd.arg(file);
            }
            Install::Folder { dir } => {
                cmd.arg(dir.join("snaptern"));
            }
            Install::Msi { exe } => {
                cmd.arg(exe);
            }
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd
    }
    #[cfg(not(unix))]
    {
        let _ = (install, pid);
        unreachable!("Windows relaunches through `windows_helper`")
    }
}

/// Windows: a copy of this program (with its C runtime DLLs) in the cache folder that
/// waits for Snaptern to exit, runs the MSI if there is one and opens Snaptern again.
/// A copy, because the installer replaces the files in Program Files.
pub fn windows_helper(staged: &Staged, relaunch: bool) -> Result<Command, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let helper_dir = updates_dir().join("helper");
    let _ = fs::remove_dir_all(&helper_dir);
    fs::create_dir_all(&helper_dir).map_err(|e| e.to_string())?;
    let helper = helper_dir.join(exe.file_name().unwrap_or_default());
    fs::copy(&exe, &helper).map_err(|e| format!("preparing the installer: {e}"))?;
    if let Some(dir) = exe.parent()
        && let Ok(entries) = fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.ends_with(".dll")
                && (name.starts_with("vcruntime") || name.starts_with("msvcp"))
            {
                let _ = fs::copy(entry.path(), helper_dir.join(entry.file_name()));
            }
        }
    }
    let mut cmd = Command::new(helper);
    cmd.arg("--finish-update")
        .arg("--wait")
        .arg(std::process::id().to_string())
        .arg("--marker")
        .arg(updates_dir());
    if let Install::Msi { .. } = staged.install {
        cmd.arg("--msi").arg(&staged.path);
    }
    if relaunch {
        let target = match &staged.install {
            Install::Msi { exe } => exe.clone(),
            Install::Folder { dir } => dir.join("snaptern.exe"),
            other => other.path().to_path_buf(),
        };
        cmd.arg("--launch").arg(target);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd)
}

/// `snaptern --finish-update --wait PID [--marker DIR] [--msi FILE] [--launch EXE]`: the
/// helper started by [`windows_helper`] (works on every OS, which the tests use).
pub fn finish_update(args: &[String]) -> anyhow::Result<()> {
    let mut wait = None;
    let mut marker_dir = None;
    let mut msi = None;
    let mut launch = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("{arg} needs a value"))
        };
        match arg.as_str() {
            "--wait" => wait = Some(value()?.parse::<u32>()?),
            "--marker" => marker_dir = Some(PathBuf::from(value()?)),
            "--msi" => msi = Some(PathBuf::from(value()?)),
            "--launch" => launch = Some(PathBuf::from(value()?)),
            other => anyhow::bail!("unknown argument: {other}"),
        }
    }
    if let Some(pid) = wait {
        wait_for_exit(pid, std::time::Duration::from_secs(60));
    }
    if let Some(msi) = msi
        && let Err(error) = run_msi(&msi)
    {
        log::warn!("installing {} failed: {error}", msi.display());
        if let Some(dir) = &marker_dir
            && let Some(mut marker) = read_marker(dir)
        {
            marker.error = Some(error);
            write_marker(dir, &marker);
        }
    }
    if let Some(exe) = launch {
        Command::new(&exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    }
    Ok(())
}

fn run_msi(msi: &Path) -> Result<(), String> {
    let system =
        std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let status = Command::new(system.join("System32").join("msiexec.exe"))
        .arg("/i")
        .arg(msi)
        .args(["/passive", "/norestart"])
        .status()
        .map_err(|e| format!("Windows Installer didn't start: {e}"))?;
    match status.code() {
        // 3010: success, a restart is needed to finish (never forced).
        Some(0) | Some(3010) => Ok(()),
        Some(1602) => Err("The installation was cancelled.".into()),
        Some(1625) | Some(1260) => Err("Windows didn't allow the installation.".into()),
        Some(code) => Err(format!("Windows Installer stopped with error {code}.")),
        None => Err("Windows Installer was stopped.".into()),
    }
}

/// Waits until process `pid` has exited (at most `limit`).
pub fn wait_for_exit(pid: u32, limit: std::time::Duration) {
    let start = std::time::Instant::now();
    #[cfg(unix)]
    while start.elapsed() < limit {
        // SAFETY: signal 0 only checks that the process exists.
        let alive = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0
            || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if !alive {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        };
        let _ = start;
        // SAFETY: plain Win32 calls; the handle is closed after waiting.
        unsafe {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !handle.is_null() {
                WaitForSingleObject(handle, limit.as_millis().min(u32::MAX as u128) as u32);
                CloseHandle(handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    /// A release folder with a marker text in each file.
    fn release(dir: &Path, version: &str) {
        write(&dir.join("snaptern"), version);
        write(&dir.join("snaptern-cli"), version);
        write(&dir.join("THIRD_PARTY_LICENSES"), version);
        write(&dir.join("models/det.onnx"), version);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn unusable_bundle_copy_leaves_original_in_staging() {
        let staging = tempfile::tempdir().unwrap();
        let app = staging.path().join("Snaptern.app");
        let binary = app.join("Contents/MacOS/snaptern");
        write(&binary, "unsigned");
        assert_eq!(compress_bundle(app.clone(), staging.path()), app);
        assert_eq!(read(&binary), "unsigned");
        assert!(!staging.path().join("compressed.app").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires SNAPTERN_TEST_MAC_ZIP pointing to a signed macOS release package"]
    fn install_mac_release_zip() {
        let zip = PathBuf::from(std::env::var_os("SNAPTERN_TEST_MAC_ZIP").unwrap());
        let tmp = tempfile::tempdir().unwrap();
        let bundle = tmp.path().join("Snaptern.app");
        let binary = bundle.join("Contents/MacOS/snaptern");
        write(&binary, "previous");
        let install = Install::MacApp {
            bundle: bundle.clone(),
        };
        let staged = prepare(&install, &zip, "2.0.0").unwrap();
        assert_eq!(read(&binary), "previous");
        let old = apply(&staged).unwrap();
        cleanup(&old);
        assert!(binary.is_file());
        assert!(!tmp.path().join(".snaptern-update-2.0.0").exists());
        verify_bundle(&bundle).unwrap();
        let size = Command::new("/usr/bin/du")
            .arg("-sk")
            .arg(&bundle)
            .output()
            .unwrap();
        assert!(size.status.success());
        eprintln!("Installed KiB: {}", String::from_utf8_lossy(&size.stdout));
    }

    #[test]
    fn swaps_folders_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("Snaptern");
        let staged = tmp
            .path()
            .join(".snaptern-update-2.0.0/Snaptern-2.0.0-linux-x64");
        release(&install, "1");
        release(&staged, "2");
        let old = swap_dirs(&install, &staged).unwrap();
        assert_eq!(read(&install.join("snaptern")), "2");
        assert_eq!(read(&install.join("models/det.onnx")), "2");
        assert_eq!(read(&old.join("snaptern")), "1");
        assert!(is_ours(&old) || is_ours(old.parent().unwrap()));
    }

    #[test]
    fn rename_pair_rolls_back() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("Snaptern");
        let old = tmp.path().join(".Snaptern.snaptern-old");
        release(&install, "1");
        // The new folder vanished: the second rename fails and the first is undone.
        let missing = tmp.path().join(".snaptern-update-2/none");
        assert!(swap_by_renames(&install, &missing, &old).is_err());
        assert_eq!(read(&install.join("snaptern")), "1");
        assert!(!old.exists());
        // And the normal case.
        let staged = tmp.path().join(".snaptern-update-2/new");
        release(&staged, "2");
        swap_by_renames(&install, &staged, &old).unwrap();
        assert_eq!(read(&install.join("snaptern")), "2");
        assert_eq!(read(&old.join("snaptern")), "1");
    }

    #[test]
    fn replaces_files_one_by_one() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("Snaptern");
        let staged = tmp.path().join("Snaptern/.snaptern-update-2/Snaptern-2");
        release(&install, "1");
        write(&install.join("user-notes.txt"), "keep");
        release(&staged, "2");
        write(&staged.join("licenses/new/LICENSE.txt"), "2");
        // A backup from an earlier update that couldn't be deleted yet.
        write(&install.join("snaptern.snaptern-old"), "0");
        let backups = replace_files(&install, &staged).unwrap();
        assert_eq!(read(&install.join("snaptern")), "2");
        assert_eq!(read(&install.join("models/det.onnx")), "2");
        assert_eq!(read(&install.join("licenses/new/LICENSE.txt")), "2");
        assert_eq!(read(&install.join("user-notes.txt")), "keep");
        assert_eq!(read(&install.join("snaptern.snaptern-old")), "1");
        assert_eq!(backups.len(), 4);
        assert!(backups.iter().all(|b| is_ours(b)));
        cleanup(&backups);
        assert!(!install.join("snaptern.snaptern-old").exists());
        assert!(install.join("snaptern").exists());
    }

    #[test]
    fn replace_files_rolls_back_on_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("Snaptern");
        let staged = tmp.path().join("stage");
        release(&install, "1");
        release(&staged, "2");
        write(&staged.join("licenses/x/LICENSE.txt"), "2");
        // `zz` is a file in the install but a folder in the update: moving `zz/extra` fails
        // after the other files were already replaced.
        write(&install.join("zz"), "1");
        write(&staged.join("zz/extra"), "2");
        assert!(replace_files(&install, &staged).is_err());
        for f in [
            "snaptern",
            "snaptern-cli",
            "THIRD_PARTY_LICENSES",
            "models/det.onnx",
            "zz",
        ] {
            assert_eq!(read(&install.join(f)), "1", "{f}");
        }
        for f in [
            "snaptern",
            "snaptern-cli",
            "THIRD_PARTY_LICENSES",
            "models/det.onnx",
            "zz/extra",
        ] {
            assert_eq!(read(&staged.join(f)), "2", "{f}");
        }
        assert!(
            !install.join("licenses").exists(),
            "created folders are removed again"
        );
        assert!(
            fs::read_dir(&install)
                .unwrap()
                .flatten()
                .all(|e| !is_ours(&e.path()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn appimage_is_replaced_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("My Snaptern.AppImage");
        write(&file, "old");
        let package = tmp.path().join("download.AppImage");
        let mut image = b"\x7fELF\x02\x01\x01\x00AI\x02".to_vec();
        image.extend_from_slice(b"new");
        fs::write(&package, &image).unwrap();
        let install = Install::AppImage { file: file.clone() };
        let staged = prepare(&install, &package, "2.0.0").unwrap();
        assert_eq!(
            staged.path,
            tmp.path().join(".My Snaptern.AppImage.snaptern-update")
        );
        assert_eq!(apply(&staged).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(fs::read(&file).unwrap(), image);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o755
            );
        }
        // Not an AppImage: refused before anything is touched.
        fs::write(&package, b"#!/bin/sh\necho hi\n").unwrap();
        assert!(prepare(&install, &package, "2.0.0").is_err());
        assert_eq!(fs::read(&file).unwrap(), image);
    }

    /// A `Snaptern-<v>-linux-x64.tar.gz` like packaging/linux/package.sh makes.
    fn tarball(path: &Path, version: &str, complete: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(format!("Snaptern-{version}-linux-x64"));
        release(&root, version);
        if !complete {
            fs::remove_file(root.join("THIRD_PARTY_LICENSES")).unwrap();
        }
        let file = fs::File::create(path).unwrap();
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            file,
            flate2::Compression::fast(),
        ));
        builder
            .append_dir_all(root.file_name().unwrap(), &root)
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn folder_update_end_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let install_dir = tmp.path().join("apps/Snaptern-1.0.0-linux-x64");
        release(&install_dir, "1");
        let package = tmp.path().join("Snaptern-2.0.0-linux-x64.tar.gz");
        tarball(&package, "2.0.0", true);
        let install = Install::Folder {
            dir: install_dir.clone(),
        };
        let staged = prepare(&install, &package, "2.0.0").unwrap();
        assert_eq!(
            read(&install_dir.join("snaptern")),
            "1",
            "preparing changes nothing"
        );
        let cleanup_paths = apply(&staged).unwrap();
        assert_eq!(read(&install_dir.join("snaptern")), "2.0.0");
        assert_eq!(read(&install_dir.join("models/det.onnx")), "2.0.0");
        assert!(cleanup_paths.iter().all(|p| is_ours(p)));
        cleanup(&cleanup_paths);
        let left: Vec<_> = fs::read_dir(tmp.path().join("apps"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(
            left,
            vec![std::ffi::OsString::from("Snaptern-1.0.0-linux-x64")]
        );

        // An incomplete package is refused and the installation stays as it is.
        tarball(&package, "3.0.0", false);
        assert!(
            prepare(&install, &package, "3.0.0")
                .unwrap_err()
                .contains("THIRD_PARTY_LICENSES")
        );
        assert_eq!(read(&install_dir.join("snaptern")), "2.0.0");
    }

    #[test]
    fn zip_packages_unpack() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let package = tmp.path().join("Snaptern-2.0.0-windows-x64.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&package).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for name in [
            "snaptern.exe",
            "snaptern-cli.exe",
            "THIRD_PARTY_LICENSES",
            "models/det.onnx",
        ] {
            zip.start_file(format!("Snaptern-2.0.0-windows-x64/{name}"), opts)
                .unwrap();
            zip.write_all(b"2").unwrap();
        }
        zip.finish().unwrap();
        let dest = tmp.path().join("out");
        unpack_zip(&package, &dest).unwrap();
        let root = single_folder(&dest).unwrap();
        check_folder(&root, Os::Windows).unwrap();
        assert!(check_folder(&root, Os::Linux).is_err());
    }

    #[test]
    fn markers_report_the_result_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("updates");
        let leftover = tmp.path().join(".snaptern-update-2.0.0");
        let not_ours = tmp.path().join("Documents");
        fs::create_dir_all(&leftover).unwrap();
        fs::create_dir_all(&not_ours).unwrap();
        write(&dir.join("Snaptern-2.0.0-linux-x64.tar.gz"), "pkg");
        let marker = Marker {
            from: "1.0.0".into(),
            to: "2.0.0".into(),
            cleanup: vec![leftover.clone(), not_ours.clone()],
            error: None,
        };
        write_marker(&dir, &marker);
        assert_eq!(read_marker(&dir), Some(marker.clone()));
        assert_eq!(
            outcome(&marker, "1.0.0"),
            Some(Outcome::Failed {
                version: "2.0.0".into(),
                error: "The update didn't finish.".into()
            })
        );
        assert_eq!(outcome(&marker, "3.0.0"), None);
        assert_eq!(
            take_outcome(&dir, "2.0.0"),
            Some(Outcome::Updated("2.0.0".into()))
        );
        assert_eq!(take_outcome(&dir, "2.0.0"), None, "reported once");
        for _ in 0..50 {
            if !leftover.exists() && !dir.join("Snaptern-2.0.0-linux-x64.tar.gz").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!leftover.exists());
        assert!(not_ours.exists(), "only our own hidden folders are deleted");
        assert!(!dir.join("Snaptern-2.0.0-linux-x64.tar.gz").exists());

        let failed = Marker {
            error: Some("The installation was cancelled.".into()),
            ..marker
        };
        write_marker(&dir, &failed);
        assert_eq!(
            take_outcome(&dir, "1.0.0"),
            Some(Outcome::Failed {
                version: "2.0.0".into(),
                error: "The installation was cancelled.".into()
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn helper_waits_for_the_old_process_then_launches() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("launched");
        let script = tmp.path().join("launch.sh");
        write(
            &script,
            &format!("#!/bin/sh\necho ok > '{}'\n", out.display()),
        );
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut old = Command::new("sleep").arg("0.5").spawn().unwrap();
        let pid = old.id();
        let reaper = std::thread::spawn(move || old.wait());
        let start = std::time::Instant::now();
        finish_update(&[
            "--wait".into(),
            pid.to_string(),
            "--launch".into(),
            script.display().to_string(),
        ])
        .unwrap();
        assert!(start.elapsed() >= std::time::Duration::from_millis(400));
        reaper.join().unwrap().unwrap();
        // The shell creates the file before it writes "ok", so wait for the content.
        let mut launched = String::new();
        for _ in 0..250 {
            launched = fs::read_to_string(&out).unwrap_or_default();
            if launched.trim() == "ok" {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(launched.trim(), "ok");
        assert!(finish_update(&["--bogus".into()]).is_err());
    }
}
