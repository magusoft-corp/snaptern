//! `snaptern update [--check] [--open]`: the in-app updater from a terminal (same
//! download, signature, checksum and install steps as "Update Now", without a window).

use super::install;
use super::kind;
use super::net::DownloadError;
use super::signature;
use super::{Progress, current_version, endpoint, extra_origin, fetch_and_prepare, fetch_with};
use std::io::Write;
use std::sync::atomic::AtomicBool;

pub fn run(args: &[String]) -> anyhow::Result<()> {
    let mut check_only = false;
    let mut open = false;
    for arg in args {
        match arg.as_str() {
            "--check" => check_only = true,
            "--open" => open = true,
            other => anyhow::bail!(
                "unknown argument: {other}\n\nUsage: snaptern update [--check] [--open]"
            ),
        }
    }
    let release = fetch_with(&endpoint(), extra_origin().as_deref())
        .map_err(|e| anyhow::anyhow!("Couldn't check for updates: {e}"))?;
    let current = current_version();
    if !super::is_newer(&release.version, current) {
        println!("Snaptern {current} is up to date.");
        return Ok(());
    }
    println!(
        "Snaptern {} is available (you have {current}).",
        release.version
    );
    if check_only {
        return Ok(());
    }
    let install = kind::detect().map_err(|b| anyhow::anyhow!("{} {}", b.reason(), release.url))?;
    println!("Updating {}", install.path().display());
    let cancel = AtomicBool::new(false);
    let mut last = 0u64;
    let mut progress = |p: Progress| match p {
        Progress::Downloading(done, total) => {
            // A line per 10 MB keeps logs readable.
            if done == total || done / 10_000_000 != last / 10_000_000 {
                eprint!("\rDownloading… {}   ", super::megabytes(done, total));
                let _ = std::io::stderr().flush();
            }
            last = done;
        }
        Progress::Preparing => eprintln!("\nChecking and unpacking…"),
    };
    let staged = fetch_and_prepare(
        signature::PUBLIC_KEY,
        &release,
        &install,
        &install::updates_dir(),
        extra_origin().as_deref(),
        &cancel,
        &mut progress,
    )
    .map_err(|e| match e {
        DownloadError::Cancelled => anyhow::anyhow!("Cancelled"),
        DownloadError::Failed(m) => anyhow::anyhow!("{m}"),
    })?;
    super::install_staged(&staged, open).map_err(|e| anyhow::anyhow!("{e}"))?;
    println!("Installed Snaptern {}.", release.version);
    if !open {
        println!("Quit and reopen Snaptern to use it.");
    }
    Ok(())
}
