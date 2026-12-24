# In-app (over-the-air) updates

Snaptern updates itself from inside the app: check, download, verify, install, reopen.
This note records how, why, and what a human has to check on macOS and Windows.
Code: `crates/app/src/update.rs` (state, UI glue) and `crates/app/src/update/` (`release`, `kind`, `net`, `install`, `signature`, `cli`).

## Flow

1. ~30 s after start and then once a day, `GET https://api.github.com/repos/magusoft-corp/snaptern/releases/latest` (unchanged from 0.5; 1 MB response cap).
   The JSON now also gives the release notes (`body`, shown as up to 6 plain lines) and the files (`assets`: name, size, `browser_download_url`).
2. A newer, non-skipped version shows on Home and in Settings › General, and is announced once (notification).
   With **Download updates automatically** (default on) the download starts right away and the notification says “ready” instead.
3. The worker thread picks the package for this install kind, OS and CPU (`Snaptern-<v>-<os>-<arch>.<ext>`), fetches `Snaptern-<v>-SHA256SUMS.txt` and its `.minisig` (64 KB cap each) and checks the signature against the built-in public key.
   Without a valid signature it stops there. Then it streams the package to `<cache dir>/snaptern/updates/` through a 64 KB buffer while hashing it, and refuses it when the size or the SHA-256 differ.
   A package already in the cache with the right checksum is reused.
4. The package is unpacked into a hidden sibling of the installation (same file system, so the switch is a rename): `.snaptern-update-<v>/` (folders, apps) or `.<name>.snaptern-update` (AppImage).
   The archive is then deleted (the MSI is kept for the installer).
5. **Restart to Update** asks about unsaved work like Quit, switches to the new files, writes `updates/result.json`, starts a waiter and quits.
   **Install on Quit** does the same when the event loop ends, without reopening.
6. The waiter opens the new version once the old process has gone.
   The next start reads `result.json`: same version as `to` → “Updated to Snaptern X” in Settings and the listed leftovers are deleted on a worker thread; still `from` → the error is shown with **Try Again** / **Download Page**.

Nothing runs at idle beyond the existing hourly timer; there is at most one worker thread, memory stays at the 64 KB buffer plus the release JSON.

## Install kinds

| Kind | Detected by | Package | Switch | Reopen |
|---|---|---|---|---|
| Linux AppImage | `$APPIMAGE` + `$APPDIR`, and our executable is inside `$APPDIR` (variables inherited from another AppImage are ignored) | `.AppImage` (ELF + `AI\x02` magic checked) | `rename` over `$APPIMAGE`: atomic, same path and file name, `chmod 755` | `/bin/sh` waits for the PID, then `exec $APPIMAGE` |
| Linux tar.gz folder | `snaptern`, `snaptern-cli` and `THIRD_PARTY_LICENSES` next to the executable; folder and its parent writable | `.tar.gz` (tar crate; `..` paths refused) | `renameat2(RENAME_EXCHANGE)` of the two folders: atomic; fallback rename pair with rollback | `<folder>/snaptern` |
| macOS app | `X.app/Contents/MacOS/snaptern` with `Resources/THIRD_PARTY_LICENSES`; parent writable | `.zip` via `ditto -x -k` (keeps symlinks, modes, signature), then `codesign --verify --deep --strict` | `renamex_np(RENAME_SWAP)` of the bundles (APFS: atomic); fallback rename pair | `open -n <bundle>` |
| Windows MSI | the MSI's UpgradeCode is registered (`HKLM\SOFTWARE\Classes\Installer\UpgradeCodes\<packed>`) and the executable is under Program Files | `.msi` | after exit: `msiexec /i <msi> /passive /norestart` (UAC prompt; `MajorUpgrade` in `Snaptern.wxs` removes the old version) | the helper starts `snaptern.exe` |
| Windows portable zip | like the Linux folder; the folder writable | `.zip` (zip crate) unpacked inside the folder | per file: old file → `*.snaptern-old` (allowed even for the running exe and loaded DLLs), new file moved in; journal undone on any error | the helper |
| Flatpak | `$FLATPAK_ID` or `/.flatpak-info` | — | — | “Update it in your software center or with flatpak update” + Release Notes |
| Read-only, source build, other CPU | write test fails; release files missing; not x86_64/aarch64 | — | — | one-line reason + **Download** (release page) |

Bundled `snaptern-cli`, `snaptern-mcp`, FFmpeg, ONNX Runtime, the models and licenses are part of each package and are replaced together.
AI agents registered with Snaptern keep working because every kind keeps its path: the AppImage path (`… mcp`), `<folder>/snaptern-mcp`, `Snaptern.app/Contents/MacOS/snaptern-mcp`, `C:\Program Files\Snaptern\snaptern-mcp.exe`.

Decisions:

- **Replace the AppImage in place**, keeping a renamed file name, so desktop entries, autostart and agent configs keep working.
  A version in the file name (`Snaptern-0.5.0-….AppImage`) then no longer matches the content; that is the lesser evil.
- **Folders keep their name** for the same reason (the tar.gz unpacks to `Snaptern-0.5.0-linux-x64/`).
  On Linux the whole folder is exchanged, so files a user put into it are not carried over; on Windows only the package's files are replaced.
- **System tools for macOS** (`ditto`, `codesign`) because they preserve bundle metadata the zip crate would lose; Linux and Windows unpack in-process.
- **No new heavy dependencies**: SHA-256 from `ring` (already linked by rustls), `flate2` and `zip` (already linked by image/project code), plus the small `tar` crate (no default features) and `minisign-verify` (no dependencies of its own).
- **Windows helper = a copy of `snaptern.exe`** (with its VC++ runtime DLLs) in `<cache>/updates/helper/`, run as `snaptern --finish-update --wait PID [--msi FILE] [--launch EXE] --marker DIR`.
  A copy, because the MSI replaces the files in Program Files; it waits for the old process (`WaitForSingleObject`, 60 s), runs `msiexec`, writes an error into `result.json` if it failed (1602 cancelled, 1625 not allowed …) and starts Snaptern.
- **Unix waiter = `/bin/sh`** (`kill -0` loop, at most 60 s), so the relaunch works whatever the new version's command line is.
- **The new process waits for the old one** so the single-instance socket doesn't forward the start to the quitting process.

## Crash safety

Unpacking happens before anything is touched; failures there just delete the staging folder.
The switch is one atomic rename or exchange on Linux and macOS; Windows renames are journaled and undone in reverse on error.
`result.json` is written before the switch (and again with the leftovers after), so an interrupted update is reported at the next start.
Cleanup only ever deletes paths named `.snaptern-update*` / `*.snaptern-old`.
Residual risk: on file systems without `RENAME_EXCHANGE`/`RENAME_SWAP` the fallback rename pair has a window of two syscalls in which the folder is missing.

## Trust model

The same as downloading the release by hand from GitHub over HTTPS: we trust GitHub's TLS certificate (rustls with the bundled web PKI roots) and the release assets the maintainers uploaded.
Only `https://github.com`, `https://api.github.com` and `https://*.githubusercontent.com` (port 443) are contacted; redirects are followed by hand, at most 5, and every hop is checked.
The SHA-256 list is signed with minisign and the app has the public key built in, so replacing the files of a release is not enough to reach installed copies.
The list names the packages with their version, so the signed list of an old release can't pass for a newer one.
Signing does not help against someone who can run a changed release workflow with access to the signing key; the `release-signing` environment and its reviewers guard that (`docs/RELEASE_SIGNING.md`).
Versions up to 0.15.0 don't check signatures.
macOS additionally verifies the bundle's code signature (ad-hoc today, so this is an integrity check, not an identity check).

## Testing

- Unit tests (`cargo test -p snaptern update`): package choice for every OS/CPU/kind, SHA256SUMS parsing, host allow list and redirects, version compare, release notes to text, install-kind detection (temp dirs), packed GUID, folder exchange, rename-pair rollback, per-file replace with rollback after a mid-way failure, AppImage magic, tar.gz/zip unpacking, result file, helper waiting for a PID, the whole download → verify → unpack pipeline against a local HTTP server including releases that must be refused (no signature, altered checksums, another key, a signed list that doesn't match the package).
  They sign with a throwaway key.
- `SNAPTERN_UPDATE_URL=http://127.0.0.1:PORT/latest` points the check at a test feed; packages are then also accepted from exactly that origin (for tests and mirrors).
- A build made with `SNAPTERN_TEST_UPDATE_KEY=/absolute/path/test.pub` trusts that throwaway key instead of `crates/app/update-key.pub`; release builds refuse the variable.
- `OTA_KEY=test.key scripts/ota-e2e.sh BIN RELEASE.tar.gz RELEASE.AppImage` republishes a real release as 9.9.9 on a local feed and checks with `snaptern update`: `--check`, an altered checksum list and a checksum mismatch (refused, old binary untouched, no leftovers), a tar.gz folder update with relaunch, an AppImage update in place with relaunch, and a source build falling back.
- `scripts/gnome-headless/scenario-update-install.sh` (with `OTA_TARBALL=…` and `OTA_KEY=…`) runs the real window in headless GNOME: background download, “ready” notification, **Restart to Update** pressed through AT-SPI, old process gone, folder swapped, new version running.

## What a human must check

macOS (zip and dmg installs, arm64):

- Update from `~/Applications` and from `/Applications` as an admin; as a non-admin with a root-owned `/Applications` the banner must say the folder can't be changed and offer Download.
- Running from the mounted DMG must offer Download.
- After **Restart to Update**: the new version opens, Finder shows one `Snaptern.app`, no `.snaptern-update-*` folder remains after the second start, Gatekeeper doesn't complain, and Screen Recording permission (may need to be granted again because the signature is ad-hoc).

Windows (x64 and arm64):

- MSI install: **Restart to Update** → UAC prompt → passive installer → Snaptern reopens with the new version; only one entry in Apps & features; cancel the UAC prompt → next start shows “The installation was cancelled.” with Try Again.
- Portable zip in a user folder: update while Snaptern is running, the folder contains the new files, `*.snaptern-old` files disappear after the next start; a portable copy in a read-only folder offers Download.
- The helper copy in `%LOCALAPPDATA%\snaptern\updates\helper` starts without missing-DLL errors.
- Agents set up with Snaptern still start `snaptern-mcp` after an update.
