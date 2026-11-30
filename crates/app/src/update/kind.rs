//! How this copy of Snaptern was installed, and whether it can replace itself.

use super::release::Package;
use std::path::{Path, PathBuf};

/// MSI `UpgradeCode` in packaging/windows/Snaptern.wxs.
#[cfg_attr(not(windows), allow(dead_code))]
pub const MSI_UPGRADE_CODE: &str = "56754A22-4A53-47B9-B24C-39E3E990B088";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Install {
    /// Linux AppImage: the `.AppImage` file is replaced in place.
    AppImage { file: PathBuf },
    /// Linux tar.gz or Windows portable zip, unpacked into this folder.
    Folder { dir: PathBuf },
    /// macOS `Snaptern.app` (from the zip or the disk image).
    MacApp { bundle: PathBuf },
    /// Windows Installer package in Program Files; the folder holds `exe`.
    Msi { exe: PathBuf },
}

/// Why this copy can't update itself (the app offers the download page instead).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    Flatpak,
    /// A development build (`cargo run`) or a copy without the release files.
    Source,
    /// The user can't write to the folder Snaptern is in (system packages, /Applications
    /// owned by an administrator, a mounted disk image…).
    ReadOnly,
    /// This CPU has no release packages.
    Platform,
}

impl Blocked {
    /// One plain line for the UI.
    pub fn reason(&self) -> &'static str {
        match self {
            Blocked::Flatpak => "Update it in your software center or with “flatpak update”.",
            Blocked::Source => "This copy was built from source, so it can't update itself.",
            Blocked::ReadOnly => {
                "Your account can't change Snaptern's folder — download it instead."
            }
            Blocked::Platform => "There's no ready-made download for this computer.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Mac,
    Windows,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }

    fn exe_name(self) -> &'static str {
        if self == Os::Windows {
            "snaptern.exe"
        } else {
            "snaptern"
        }
    }

    fn cli_name(self) -> &'static str {
        if self == Os::Windows {
            "snaptern-cli.exe"
        } else {
            "snaptern-cli"
        }
    }
}

/// Facts about the running process that decide the install kind.
#[derive(Debug, Clone)]
pub struct Probe {
    pub os: Os,
    pub arch: String,
    pub exe: PathBuf,
    /// `$APPIMAGE` and `$APPDIR`, set by the AppImage runtime.
    pub appimage: Option<PathBuf>,
    pub appdir: Option<PathBuf>,
    pub flatpak: bool,
    /// Windows: the Snaptern MSI is registered, and where Program Files is.
    pub msi_installed: bool,
    pub program_files: Vec<PathBuf>,
}

impl Probe {
    pub fn current() -> Probe {
        let exe = std::env::current_exe().unwrap_or_default();
        let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
        // Windows canonical paths start with `\\?\`, which never matches Program Files.
        let exe = if cfg!(windows) {
            plain_windows_path(&exe)
        } else {
            exe
        };
        let var = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Probe {
            os: Os::current(),
            arch: machine_arch().to_string(),
            exe,
            appimage: var("APPIMAGE"),
            appdir: var("APPDIR"),
            flatpak: std::env::var_os("FLATPAK_ID").is_some()
                || Path::new("/.flatpak-info").exists(),
            msi_installed: msi_installed(),
            program_files: ["ProgramW6432", "ProgramFiles", "ProgramFiles(Arm)"]
                .iter()
                .filter_map(|k| var(k))
                .collect(),
        }
    }
}

impl Install {
    pub fn package(&self, os: Os) -> Package {
        match (self, os) {
            (Install::AppImage { .. }, _) => Package::AppImage,
            (Install::MacApp { .. }, _) => Package::MacZip,
            (Install::Msi { .. }, _) => Package::Msi,
            (Install::Folder { .. }, Os::Windows) => Package::WindowsZip,
            (Install::Folder { .. }, _) => Package::TarGz,
        }
    }

    /// The path the user knows: the AppImage, folder or app bundle.
    pub fn path(&self) -> &Path {
        match self {
            Install::AppImage { file } => file,
            Install::Folder { dir } => dir,
            Install::MacApp { bundle } => bundle,
            Install::Msi { exe } => exe.parent().unwrap_or(exe),
        }
    }
}

/// The CPU the package should be built for. An Intel build running under Rosetta on Apple
/// silicon reports Apple silicon, so updating moves it to the native package.
pub fn machine_arch() -> &'static str {
    native_arch(std::env::consts::ARCH, translated_by_rosetta())
}

fn native_arch(build: &'static str, rosetta: bool) -> &'static str {
    if rosetta { "aarch64" } else { build }
}

#[cfg(target_os = "macos")]
fn translated_by_rosetta() -> bool {
    let mut value: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // Missing on Intel Macs, where the call fails and nothing is translated.
    let ok = unsafe {
        libc::sysctlbyname(
            c"sysctl.proc_translated".as_ptr(),
            (&raw mut value).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } == 0;
    ok && value == 1
}

#[cfg(not(target_os = "macos"))]
fn translated_by_rosetta() -> bool {
    false
}

/// Detects the running installation.
pub fn detect() -> Result<Install, Blocked> {
    classify(&Probe::current())
}

pub fn classify(p: &Probe) -> Result<Install, Blocked> {
    if p.flatpak {
        return Err(Blocked::Flatpak);
    }
    if super::release::arch_name(&p.arch).is_none() {
        return Err(Blocked::Platform);
    }
    match p.os {
        Os::Linux => {
            // Only trust $APPIMAGE when this program runs from that image: an AppImage
            // launcher passes its own variables on to the programs it starts.
            if let (Some(file), Some(appdir)) = (&p.appimage, &p.appdir)
                && p.exe.starts_with(appdir)
                && file.is_file()
            {
                let dir = file.parent().unwrap_or(Path::new("/"));
                return if writable(dir) {
                    Ok(Install::AppImage { file: file.clone() })
                } else {
                    Err(Blocked::ReadOnly)
                };
            }
            folder(p)
        }
        Os::Mac => {
            let bundle = p
                .exe
                .ancestors()
                .nth(3)
                .filter(|b| b.extension().is_some_and(|e| e == "app"))
                .filter(|b| p.exe.parent() == Some(&b.join("Contents/MacOS")))
                .ok_or(Blocked::Source)?;
            if !bundle
                .join("Contents/Resources/THIRD_PARTY_LICENSES")
                .is_file()
            {
                return Err(Blocked::Source);
            }
            // Running from the mounted disk image, or an /Applications the user can't change.
            let parent = bundle.parent().unwrap_or(Path::new("/"));
            if !writable(parent) {
                return Err(Blocked::ReadOnly);
            }
            Ok(Install::MacApp {
                bundle: bundle.to_path_buf(),
            })
        }
        Os::Windows => {
            let dir = p.exe.parent().ok_or(Blocked::Source)?;
            if p.msi_installed && p.program_files.iter().any(|pf| windows_path_in(dir, pf)) {
                return Ok(Install::Msi { exe: p.exe.clone() });
            }
            folder(p)
        }
    }
}

/// A release archive unpacked into a folder: the app, the CLI and the license notices.
fn folder(p: &Probe) -> Result<Install, Blocked> {
    let dir = p.exe.parent().ok_or(Blocked::Source)?;
    let complete = p.exe.file_name().is_some_and(|n| n == p.os.exe_name())
        && dir.join(p.os.cli_name()).is_file()
        && dir.join("THIRD_PARTY_LICENSES").is_file();
    if !complete {
        return Err(Blocked::Source);
    }
    // The folder itself is swapped (Linux), or files are renamed inside it (Windows).
    let needs = if p.os == Os::Windows {
        dir
    } else {
        dir.parent().unwrap_or(Path::new("/"))
    };
    if !writable(needs) || !writable(dir) {
        return Err(Blocked::ReadOnly);
    }
    Ok(Install::Folder {
        dir: dir.to_path_buf(),
    })
}

/// `path` without the `\\?\` (or `\\?\UNC\`) prefix that `fs::canonicalize` adds on Windows.
pub fn plain_windows_path(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// Whether Windows path `path` is `root` or inside it: case-insensitive, either slash,
/// with or without the `\\?\` prefix.
pub fn windows_path_in(path: &Path, root: &Path) -> bool {
    let key = |p: &Path| {
        plain_windows_path(p)
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let (path, root) = (key(path), key(root));
    !root.is_empty() && (path == root || path.starts_with(&format!("{root}\\")))
}

/// Can this user create files in `dir`? (Permission bits alone miss ACLs and read-only
/// mounts, so try it.)
pub fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".snaptern-write-test-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// The registry form of a GUID under `Installer\UpgradeCodes`: each group of the first
/// three reversed, then each byte of the rest with its two hex digits swapped.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn packed_guid(guid: &str) -> Option<String> {
    let hex: String = guid.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 {
        return None;
    }
    let rev = |s: &str| s.chars().rev().collect::<String>();
    let mut out = rev(&hex[0..8]) + &rev(&hex[8..12]) + &rev(&hex[12..16]);
    for i in (16..32).step_by(2) {
        out.push_str(&rev(&hex[i..i + 2]));
    }
    Some(out.to_ascii_uppercase())
}

#[cfg(windows)]
fn msi_installed() -> bool {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, RegCloseKey, RegOpenKeyExW,
    };
    let Some(packed) = packed_guid(MSI_UPGRADE_CODE) else {
        return false;
    };
    let key: Vec<u16> = format!(r"SOFTWARE\Classes\Installer\UpgradeCodes\{packed}")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut handle: HKEY = std::ptr::null_mut();
    // SAFETY: valid NUL-terminated key name and out pointer; the handle is closed below.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut handle,
        )
    };
    if status != 0 {
        return false;
    }
    // SAFETY: `handle` was opened above.
    unsafe { RegCloseKey(handle) };
    true
}

#[cfg(not(windows))]
fn msi_installed() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn rosetta_updates_to_the_apple_silicon_package() {
        assert_eq!(native_arch("x86_64", true), "aarch64");
        assert_eq!(native_arch("x86_64", false), "x86_64");
        assert_eq!(native_arch("aarch64", false), "aarch64");
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn native_arm_build_is_not_translated() {
        assert!(!translated_by_rosetta());
        assert_eq!(machine_arch(), "aarch64");
    }

    fn probe(os: Os, exe: &Path) -> Probe {
        Probe {
            os,
            arch: "x86_64".into(),
            exe: exe.to_path_buf(),
            appimage: None,
            appdir: None,
            flatpak: false,
            msi_installed: false,
            program_files: Vec::new(),
        }
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    /// An unpacked release folder like the tar.gz / portable zip.
    fn release_folder(root: &Path, os: Os) -> PathBuf {
        let dir = root.join("Snaptern-1.0.0-linux-x64");
        touch(&dir.join(os.exe_name()));
        touch(&dir.join(os.cli_name()));
        touch(&dir.join("THIRD_PARTY_LICENSES"));
        dir
    }

    #[test]
    fn linux_folder_and_dev_builds() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = release_folder(tmp.path(), Os::Linux);
        let p = probe(Os::Linux, &dir.join("snaptern"));
        assert_eq!(classify(&p), Ok(Install::Folder { dir: dir.clone() }));
        assert_eq!(
            Install::Folder { dir: dir.clone() }.package(Os::Linux),
            Package::TarGz
        );
        // cargo build: no license notices or CLI next to the binary.
        let target = tmp.path().join("target/debug");
        touch(&target.join("snaptern"));
        assert_eq!(
            classify(&probe(Os::Linux, &target.join("snaptern"))),
            Err(Blocked::Source)
        );
        let mut flatpak = p.clone();
        flatpak.flatpak = true;
        assert_eq!(classify(&flatpak), Err(Blocked::Flatpak));
        let mut riscv = p.clone();
        riscv.arch = "riscv64".into();
        assert_eq!(classify(&riscv), Err(Blocked::Platform));
    }

    #[cfg(unix)]
    #[test]
    fn read_only_folders_fall_back_to_the_download_page() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("opt");
        let dir = release_folder(&parent, Os::Linux);
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o555)).unwrap();
        // Root may write anywhere: the check is about what this account can do.
        let locked = !writable(&parent);
        let result = classify(&probe(Os::Linux, &dir.join("snaptern")));
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
        if locked {
            assert_eq!(result, Err(Blocked::ReadOnly));
        }
    }

    #[test]
    fn appimage_only_when_running_from_it() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("Snaptern.AppImage");
        touch(&file);
        let mount = tmp.path().join(".mount_Snapt1");
        let exe = mount.join("usr/bin/snaptern");
        touch(&exe);
        let mut p = probe(Os::Linux, &exe);
        p.appimage = Some(file.clone());
        p.appdir = Some(mount.clone());
        assert_eq!(classify(&p), Ok(Install::AppImage { file: file.clone() }));
        assert_eq!(
            Install::AppImage { file }.package(Os::Linux),
            Package::AppImage
        );
        // Variables inherited from another AppImage that started us: not ours.
        p.appdir = Some(tmp.path().join(".mount_Other"));
        assert_eq!(classify(&p), Err(Blocked::Source));
    }

    #[test]
    fn mac_bundles() {
        let tmp = tempfile::tempdir().unwrap();
        let bundle = tmp.path().join("Snaptern.app");
        let exe = bundle.join("Contents/MacOS/snaptern");
        touch(&exe);
        assert_eq!(classify(&probe(Os::Mac, &exe)), Err(Blocked::Source));
        touch(&bundle.join("Contents/Resources/THIRD_PARTY_LICENSES"));
        let install = classify(&probe(Os::Mac, &exe)).unwrap();
        assert_eq!(
            install,
            Install::MacApp {
                bundle: bundle.clone()
            }
        );
        assert_eq!(install.package(Os::Mac), Package::MacZip);
        assert_eq!(install.path(), bundle);
        // A bare binary (cargo build) is not a bundle.
        let bare = tmp.path().join("target/debug/snaptern");
        touch(&bare);
        assert_eq!(classify(&probe(Os::Mac, &bare)), Err(Blocked::Source));
    }

    #[test]
    fn windows_msi_and_portable() {
        let tmp = tempfile::tempdir().unwrap();
        let pf = tmp.path().join("Program Files");
        let installed = pf.join("Snaptern");
        touch(&installed.join("snaptern.exe"));
        let mut p = probe(Os::Windows, &installed.join("snaptern.exe"));
        p.msi_installed = true;
        p.program_files = vec![pf.clone()];
        let install = classify(&p).unwrap();
        assert_eq!(
            install,
            Install::Msi {
                exe: installed.join("snaptern.exe")
            }
        );
        assert_eq!(install.package(Os::Windows), Package::Msi);
        assert_eq!(install.path(), installed);

        // The portable zip unpacked somewhere else, with the MSI also installed.
        let portable = release_folder(&tmp.path().join("Tools"), Os::Windows);
        let mut q = probe(Os::Windows, &portable.join("snaptern.exe"));
        q.msi_installed = true;
        q.program_files = vec![pf];
        let install = classify(&q).unwrap();
        assert_eq!(install, Install::Folder { dir: portable });
        assert_eq!(install.package(Os::Windows), Package::WindowsZip);
    }

    #[test]
    fn msi_is_found_whatever_the_path_spelling() {
        // What `fs::canonicalize` and the environment really return on Windows.
        let exe = Path::new(r"\\?\C:\Program Files\Snaptern\snaptern.exe");
        assert_eq!(
            plain_windows_path(exe),
            PathBuf::from(r"C:\Program Files\Snaptern\snaptern.exe")
        );
        assert_eq!(
            plain_windows_path(Path::new(r"\\?\UNC\server\share\Snaptern")),
            PathBuf::from(r"\\server\share\Snaptern")
        );
        let dir = Path::new(r"\\?\C:\Program Files\Snaptern");
        assert!(windows_path_in(dir, Path::new(r"C:\Program Files")));
        assert!(windows_path_in(dir, Path::new(r"c:\PROGRAM FILES\")));
        assert!(windows_path_in(dir, Path::new("C:/Program Files")));
        assert!(!windows_path_in(dir, Path::new(r"C:\Program")));
        assert!(!windows_path_in(
            Path::new(r"C:\Program Files (x86)\Snaptern"),
            Path::new(r"C:\Program Files")
        ));
        assert!(!windows_path_in(dir, Path::new("")));
    }

    /// The real-world probe (Windows paths only parse on Windows): an MSI install is
    /// updated with the MSI instead of being refused as a read-only folder.
    #[cfg(windows)]
    #[test]
    fn msi_install_in_program_files_updates() {
        let exe = Path::new(r"\\?\C:\Program Files\Snaptern\snaptern.exe");
        let mut p = probe(Os::Windows, &plain_windows_path(exe));
        p.msi_installed = true;
        p.program_files = vec![PathBuf::from(r"c:\program files")];
        assert_eq!(classify(&p), Ok(Install::Msi { exe: p.exe.clone() }));
        // Even if the prefix slipped through.
        p.exe = exe.to_path_buf();
        assert_eq!(
            classify(&p),
            Ok(Install::Msi {
                exe: exe.to_path_buf()
            })
        );
    }

    #[test]
    fn packs_the_upgrade_code_like_windows_installer() {
        // Known pair from the Windows Installer documentation.
        assert_eq!(
            packed_guid("{12345678-ABCD-EF01-2345-6789ABCDEF01}").as_deref(),
            Some("87654321DCBA10FE32547698BADCFE10")
        );
        assert_eq!(
            packed_guid(MSI_UPGRADE_CODE).as_deref(),
            Some("22A4576535A49B742BC4933E9E090B88")
        );
        assert_eq!(packed_guid("nope"), None);
    }
}
