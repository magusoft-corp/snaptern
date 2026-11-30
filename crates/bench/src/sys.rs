use serde::Serialize;

#[cfg(unix)]
fn rusage(who: libc::c_int) -> Option<libc::rusage> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: getrusage fills the struct it is given and reports failure by its return value.
    let ok = unsafe { libc::getrusage(who, usage.as_mut_ptr()) } == 0;
    // SAFETY: zero-initialised and, on success, filled by the kernel.
    ok.then(|| unsafe { usage.assume_init() })
}

#[cfg(unix)]
fn timeval_ns(tv: libc::timeval) -> u64 {
    tv.tv_sec as u64 * 1_000_000_000 + tv.tv_usec as u64 * 1_000
}

/// User plus system CPU time of this process and of its waited-for children (ffmpeg,
/// snaptern-cli), as `(self, children)`.
#[cfg(unix)]
pub fn cpu_times() -> Option<(u64, u64)> {
    let total = |u: libc::rusage| timeval_ns(u.ru_utime) + timeval_ns(u.ru_stime);
    Some((
        total(rusage(libc::RUSAGE_SELF)?),
        total(rusage(libc::RUSAGE_CHILDREN)?),
    ))
}

#[cfg(not(unix))]
pub fn cpu_times() -> Option<(u64, u64)> {
    None
}

#[cfg(unix)]
fn maxrss_bytes(who: libc::c_int) -> Option<u64> {
    let rss = rusage(who)?.ru_maxrss as u64;
    // macOS reports bytes, Linux and the BSDs kilobytes.
    Some(if cfg!(target_os = "macos") {
        rss
    } else {
        rss * 1024
    })
}

#[cfg(unix)]
pub fn max_rss_bytes() -> Option<u64> {
    maxrss_bytes(libc::RUSAGE_SELF)
}

/// The largest max RSS of any single waited-for child, not their sum.
#[cfg(unix)]
pub fn child_max_rss_bytes() -> Option<u64> {
    maxrss_bytes(libc::RUSAGE_CHILDREN).filter(|&b| b > 0)
}

#[cfg(not(unix))]
pub fn max_rss_bytes() -> Option<u64> {
    None
}

#[cfg(not(unix))]
pub fn child_max_rss_bytes() -> Option<u64> {
    None
}

#[cfg(target_os = "macos")]
fn rusage_info(pid: i32) -> Option<libc::rusage_info_v4> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: RUSAGE_INFO_V4 tells the kernel the buffer is a rusage_info_v4.
    let ok = unsafe {
        libc::proc_pid_rusage(
            pid,
            libc::RUSAGE_INFO_V4,
            info.as_mut_ptr().cast::<libc::rusage_info_t>(),
        )
    } == 0;
    // SAFETY: zero-initialised and, on success, filled by the kernel.
    ok.then(|| unsafe { info.assume_init() })
}

/// User plus system CPU of a running process this one did not wait for yet (a persistent
/// MCP server) plus its own waited-for children (the per-call workers).
#[cfg(target_os = "macos")]
pub fn pid_cpu_ns(pid: u32) -> Option<u64> {
    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }
    unsafe extern "C" {
        fn mach_timebase_info(info: *mut Timebase) -> libc::c_int;
    }
    let i = rusage_info(pid as i32)?;
    let mut tb = Timebase { numer: 0, denom: 0 };
    // SAFETY: fills the two fields of the struct it is given.
    if unsafe { mach_timebase_info(&mut tb) } != 0 || tb.denom == 0 {
        return None;
    }
    // The ri_*_time fields are mach absolute time units, not nanoseconds, on Apple Silicon.
    let ticks = u128::from(
        i.ri_user_time + i.ri_system_time + i.ri_child_user_time + i.ri_child_system_time,
    );
    Some((ticks * u128::from(tb.numer) / u128::from(tb.denom)) as u64)
}

#[cfg(target_os = "linux")]
pub fn pid_cpu_ns(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Fields after the parenthesised command name; utime is field 14 of the full line.
    let rest = stat.rsplit_once(')')?.1;
    let fields: Vec<u64> = rest
        .split_whitespace()
        .skip(11)
        .take(4)
        .map(|f| f.parse().ok())
        .collect::<Option<_>>()?;
    // SAFETY: sysconf has no preconditions.
    let tick = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    (tick > 0 && fields.len() == 4)
        .then(|| fields.iter().sum::<u64>() * 1_000_000_000 / tick as u64)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn pid_cpu_ns(_pid: u32) -> Option<u64> {
    None
}

/// Peak physical footprint, which counts native and GPU-shared memory the Rust heap never sees.
#[cfg(target_os = "macos")]
pub fn peak_footprint_bytes() -> Option<u64> {
    // SAFETY: getpid has no preconditions.
    rusage_info(unsafe { libc::getpid() }).map(|i| i.ri_lifetime_max_phys_footprint)
}

#[cfg(not(target_os = "macos"))]
pub fn peak_footprint_bytes() -> Option<u64> {
    None
}

#[derive(Debug, Serialize)]
pub struct Environment {
    pub os: String,
    pub arch: &'static str,
    pub cpu: Option<String>,
    pub cores: usize,
    pub debug_assertions: bool,
    pub git_commit: Option<String>,
    pub load_average_start: Option<[f64; 3]>,
    pub load_average_end: Option<[f64; 3]>,
    pub runs: usize,
    pub resources: crate::resources::Resources,
}

impl Environment {
    pub fn detect() -> Self {
        Self {
            os: os_version(),
            arch: std::env::consts::ARCH,
            cpu: cpu_brand(),
            cores: std::thread::available_parallelism().map_or(1, |n| n.get()),
            debug_assertions: cfg!(debug_assertions),
            git_commit: command(
                "git",
                &["-C", env!("CARGO_MANIFEST_DIR"), "rev-parse", "HEAD"],
            ),
            load_average_start: load_average(),
            load_average_end: None,
            runs: 1,
            resources: crate::resources::Resources::default(),
        }
    }
}

pub fn command(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !text.is_empty()).then_some(text)
}

fn os_version() -> String {
    let version = if cfg!(target_os = "macos") {
        command("sw_vers", &["-productVersion"])
    } else if cfg!(unix) {
        command("uname", &["-r"])
    } else {
        None
    };
    match version {
        Some(v) => format!("{} {v}", std::env::consts::OS),
        None => std::env::consts::OS.to_owned(),
    }
}

fn cpu_brand() -> Option<String> {
    if cfg!(target_os = "macos") {
        command("sysctl", &["-n", "machdep.cpu.brand_string"])
    } else if cfg!(target_os = "linux") {
        let info = std::fs::read_to_string("/proc/cpuinfo").ok()?;
        info.lines()
            .find(|l| l.starts_with("model name"))
            .and_then(|l| l.split_once(':'))
            .map(|(_, v)| v.trim().to_owned())
    } else {
        std::env::var("PROCESSOR_IDENTIFIER").ok()
    }
}

#[cfg(unix)]
pub fn load_average() -> Option<[f64; 3]> {
    let mut load = [0f64; 3];
    // SAFETY: the buffer holds the 3 samples requested.
    (unsafe { libc::getloadavg(load.as_mut_ptr(), 3) } == 3).then_some(load)
}

#[cfg(not(unix))]
pub fn load_average() -> Option<[f64; 3]> {
    None
}
