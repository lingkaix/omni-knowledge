//! Bounded owned Git/SSH tool collection; the caller's existing claim pays the entire native call.
//! No scheduler, quota pool, PID rediscovery authority, or automatic retry of Git effects is created here.

use super::*;
use rustix::process::{Pid, WaitId, WaitIdOptions};
#[cfg(all(test, target_os = "macos"))]
#[path = "native_darwin_tests.rs"]
mod darwin_tests;
use std::io;
use std::process::{Child, ExitStatus};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

/// Native child identity captured before any reap, not a persistent authority token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessIdentity {
    /// Exact owned PID/group leader.
    pub pid: u32,
    /// Native process start ticks or macOS start microseconds.
    pub start: Option<u64>,
}

/// Real pending child and its owned I/O, writer locks, and scratch evidence.
struct Pending {
    /// Unreaped child pins the native leader identity.
    child: Child,
    /// Fork inheritance is not native collection/unlock authority for this original owner.
    owner_pid: u32,
    /// Captured native start identity.
    identity: ProcessIdentity,
    /// Cooperating writer locks cannot be released while this child remains unknown.
    locks: Vec<File>,
    /// Recognized private scratch directories retained for inspection.
    artifacts: Vec<PathBuf>,
    /// Only set after actual group absence, pipe EOF and native reap.
    collected: bool,
    /// Same-Claim actual prepaid work retained through whole native collection.
    funding: Vec<(knowledge_core::admission::Holding, Arc<Claim>)>,
}

/// Actual machine-only retained native owner; never serialize/reconstruct it from PID data.
#[derive(Clone)]
pub struct UnsettledChild {
    inner: Arc<Mutex<Pending>>,
    /// Completion belongs only to this exact native owner, never a reusable runtime-wide flag.
    settled: Arc<AtomicBool>,
}
/// One public call's actual unresolved owner; guards bind here before they can unwind.
pub(crate) type Retention = Arc<std::sync::OnceLock<UnsettledChild>>;
impl std::fmt::Debug for UnsettledChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UnsettledChild")
    }
}
impl std::fmt::Display for UnsettledChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("history native owner unsettled")
    }
}
impl std::error::Error for UnsettledChild {}
impl PartialEq for UnsettledChild {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}
impl Eq for UnsettledChild {}
impl UnsettledChild {
    /// Inspect actual retained identity/evidence; None explicitly means the native start sample is still unavailable.
    pub fn inspect(&self) -> Result<(ProcessIdentity, Vec<PathBuf>), Error> {
        let pending = self.inner.try_lock().map_err(|_| Error::Busy)?;
        Ok((pending.identity, pending.artifacts.clone()))
    }
    /// Finite retry of actual collection, without replaying Git or declaring the causing claim complete.
    pub fn collect(&self) -> Result<(), Error> {
        let mut pending = self.inner.try_lock().map_err(|_| Error::Busy)?;
        if pending.owner_pid != std::process::id() {
            return Err(Error::ContextMismatch);
        }
        if !pending.collected {
            let identity = pending.identity;
            if collect(&mut pending.child, identity, Duration::from_secs(2)).is_err() {
                return Err(Error::Unsettled(self.clone()));
            }
            pending.collected = true;
        }
        while let Some(lock) = pending.locks.pop() {
            if FileExt::unlock(&lock).is_err() {
                pending.locks.push(lock);
                return Err(Error::Unsettled(self.clone()));
            }
        }
        while let Some((mut credit, claim)) = pending.funding.pop() {
            if credit.finish().is_err() {
                pending.funding.push((credit, claim));
                return Err(Error::Unsettled(self.clone()));
            }
        }
        self.settled.store(true, Ordering::Release);
        Ok(())
    }

    /// The runtime may retire only this exact owner after whole native/lock collection.
    fn is_settled(&self) -> bool {
        self.settled.load(Ordering::Acquire)
    }

    /// Attach this call's actual loan, never a numerical promise or another worker's credit.
    pub(crate) fn retain_funding(
        &self,
        mut credit: knowledge_core::admission::Holding,
        claim: Arc<Claim>,
    ) {
        match self.inner.lock() {
            Ok(mut pending) if pending.owner_pid == std::process::id() => {
                if self.is_settled() {
                    let _ = credit.finish();
                } else {
                    pending.funding.push((credit, claim));
                }
            }
            _ => {
                std::mem::forget((credit, claim));
            }
        }
    }

    /// Attach only this call's actual descriptor, serialized against this owner's whole collection.
    pub(crate) fn retain_lock(&self, file: File) {
        match self.inner.lock() {
            Ok(mut pending) if pending.owner_pid == std::process::id() => {
                if self.is_settled() {
                    let _ = FileExt::unlock(&file);
                } else {
                    pending.locks.push(file);
                }
            }
            _ => std::mem::forget(file),
        }
    }

    /// Keep this call's recognized directory until its actual owner is wholly collected; no later runtime owner is consulted.
    fn retain_directory(&self, directory: tempfile::TempDir) {
        match self.inner.lock() {
            Ok(mut pending) if pending.owner_pid == std::process::id() => {
                if !self.is_settled() {
                    pending.artifacts.push(directory.keep());
                }
            }
            _ => {
                let _ = directory.keep();
            }
        }
    }
}
impl Drop for Pending {
    /// A lost unknown owner strands actual native handles, not merely a counter or a false completion bit.
    fn drop(&mut self) {
        for lock in self.locks.drain(..) {
            std::mem::forget(lock);
        }
        if let Some(pipe) = self.child.stdout.take() {
            std::mem::forget(pipe);
        }
        if let Some(pipe) = self.child.stderr.take() {
            std::mem::forget(pipe);
        }
    }
}

/// Private scratch retained whenever an actual child can still access its paths.
pub(crate) struct Scratch {
    directory: Option<tempfile::TempDir>,
    retention: Retention,
}
impl Scratch {
    /// Create only below the selected external state directory, bound to this exact call's native owner.
    pub fn new(parent: &Path, call: &Call) -> Result<Self, Error> {
        call.check()?;
        let directory = tempfile::tempdir_in(parent)?;
        if call.current.is_some() {
            let mut roots = call.artifacts.borrow_mut();
            if !roots.iter().any(|root| directory.path().starts_with(root)) {
                roots.retain(|root| !root.starts_with(directory.path()));
                roots.push(directory.path().to_owned());
            }
        }
        Ok(Self {
            directory: Some(directory),
            retention: call.retention.clone(),
        })
    }
    /// Borrow the live private path; the directory exists until this owning guard is dropped.
    pub fn path(&self) -> &Path {
        self.directory.as_ref().expect("live owned scratch").path()
    }
}
impl Drop for Scratch {
    /// A stale/different runtime generation cannot decide this call's directory lifetime.
    fn drop(&mut self) {
        if let Some(owner) = self.retention.get()
            && let Some(directory) = self.directory.take()
        {
            owner.retain_directory(directory);
        }
    }
}

/// At most one actual child per selected History handle; try-lock refuses rather than creating another queue.
#[derive(Default)]
pub(crate) struct Runtime {
    /// Actual unresolved process owner, not a transaction registry.
    pending: Mutex<Option<UnsettledChild>>,
    /// One native installed provider per History owner; never reselect midway through effects.
    git: std::sync::OnceLock<&'static str>,
}

/// Bounded actual native result, including nonzero status for verification/refusal classification.
pub(crate) struct Output {
    /// Collected native exit status.
    pub status: ExitStatus,
    /// Complete capped stdout.
    pub stdout: Vec<u8>,
    /// Complete capped stderr; never automatically reflected to service errors.
    pub stderr: Vec<u8>,
}

impl Runtime {
    /// Native host code selects an existing installed Git, not a remote/config/manifest executable.
    /// Selection inspection is inside the SAME already paid call. On Darwin /usr/bin/git is a
    /// developer-tools launcher: actual hosted observations show it spawning xcodebuild under the
    /// owned Git group. Prefer the installed real tool without that unnecessary launcher work.
    /// Retain this choice for the actual owner; disappearance refuses rather than switching engines.
    pub(crate) fn git_program(&self, call: &Call) -> Result<&'static str, Error> {
        call.check()?;
        let program = self.git.get_or_init(|| {
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::fs::PermissionsExt;
                for candidate in [
                    "/opt/homebrew/bin/git",
                    "/usr/local/bin/git",
                    "/Library/Developer/CommandLineTools/usr/bin/git",
                    "/Applications/Xcode.app/Contents/Developer/usr/bin/git",
                ] {
                    if std::fs::metadata(candidate)
                        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                    {
                        if std::env::var_os("OMNI_NATIVE_TRACE").is_some() {
                            eprintln!("omni-native selected installed Git: {candidate}");
                        }
                        return candidate;
                    }
                }
            }
            "/usr/bin/git"
        });
        call.check()?;
        Ok(program)
    }
    /// Inspect actual retained native identity/evidence without signalling it.
    pub fn pending(&self) -> Result<Option<(ProcessIdentity, Vec<PathBuf>)>, Error> {
        let slot = self.pending.try_lock().map_err(|_| Error::Busy)?;
        slot.as_ref().map(UnsettledChild::inspect).transpose()
    }

    /// Retry only exact native collection, never the Git command or a remote effect.
    pub fn collect(&self) -> Result<(), Error> {
        let mut slot = self.pending.try_lock().map_err(|_| Error::Busy)?;
        let Some(pending) = slot.as_mut() else {
            return Ok(());
        };
        pending.collect()?;
        slot.take();
        Ok(())
    }

    /// Execute a real tool using bounded nonblocking pipes, continuous resident observation, and finite collection.
    pub fn execute(
        &self,
        mut command: Command,
        input: &[u8],
        call: &Call,
    ) -> Result<Output, Error> {
        call.check()?;
        // An uncertain public call aborts; retry is a new explicit call, never a second owner in its guard scope.
        if call.retention.get().is_some() {
            return Err(Error::Recovery);
        }
        let mut slot = self.pending.try_lock().map_err(|_| Error::Busy)?;
        if let Some(pending) = slot.as_ref() {
            if !pending.is_settled() {
                return Err(Error::Unsettled(pending.clone()));
            }
            slot.take();
        }
        if input.len() > call.limit {
            return Err(Error::Capacity);
        }
        call.account_bytes(input.len())?;
        let cap = call
            .limit
            .min(usize::try_from(call.bytes_left.get()).unwrap_or(usize::MAX));
        // The existing claim covers capture, kernel pipes/native scratch and the explicit child RSS remainder.
        let mut stdout_bytes = Vec::with_capacity(cap);
        let mut stderr_bytes = Vec::with_capacity(cap);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure(&mut command, call.file_limit).map_err(|e| trace_io("configure", e))?;
        let mut child = command.spawn().map_err(|e| trace_io("spawn", e))?;
        let identity = match process_identity(child.id()) {
            Ok(identity) => identity,
            Err(_) => {
                let identity = ProcessIdentity {
                    pid: child.id(),
                    start: None,
                };
                // An exact unreaped exit still pins this owned PID/group when
                // Darwin no longer exposes BSD information for the zombie.
                if !matches!(exited(identity.pid), Ok(true)) {
                    return self.abandon(&mut slot, child, identity, call);
                }
                identity
            }
        };
        let Some(mut stdout) = child.stdout.take() else {
            return self.abandon(&mut slot, child, identity, call);
        };
        let Some(mut stderr) = child.stderr.take() else {
            return self.abandon(&mut slot, child, identity, call);
        };
        let mut stdin = child.stdin.take();
        let mut out_done = false;
        let mut err_done = false;
        let mut sent = 0usize;
        let mut unseen = 0u8;
        let setup = nonblocking(&stdout)
            .and_then(|_| nonblocking(&stderr))
            .and_then(|_| stdin.as_ref().map(nonblocking).transpose().map(|_| ()));
        let result = (|| -> Result<(), Error> {
            setup.map_err(|e| trace_io("pipe-setup", e))?;
            #[cfg(test)]
            if TEST_EXIT_BEFORE_DRAIN.with(|v| v.get()) {
                while !exited(identity.pid)? {
                    call.check()?;
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            loop {
                call.check()?;
                match group_sample(identity) {
                    Ok(sample) => {
                        unseen = 0;
                        if sample.rss > call.rss_limit {
                            if std::env::var_os("OMNI_NATIVE_TRACE").is_some() {
                                eprintln!(
                                    "omni-native git capacity: pid={} observed_group_rss={} limit={}",
                                    identity.pid, sample.rss, call.rss_limit
                                );
                            }
                            return Err(Error::Capacity);
                        }
                    }
                    Err(_) if unseen < 5 => unseen += 1,
                    Err(error) => return Err(trace_io("group-sample", error)),
                }
                out_done |= drain(&mut stdout, &mut stdout_bytes, cap)
                    .map_err(|e| trace_error("stdout-drain", e))?;
                err_done |= drain(&mut stderr, &mut stderr_bytes, cap)
                    .map_err(|e| trace_error("stderr-drain", e))?;
                if let Some(pipe) = &mut stdin {
                    let end = input.len().min(sent.saturating_add(8192));
                    match pipe.write(&input[sent..end]) {
                        Ok(n) => sent += n,
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                            ) => {}
                        Err(error)
                            if error.kind() == io::ErrorKind::BrokenPipe
                                && exited(identity.pid)
                                    .map_err(|e| trace_io("stdin-peer-exit", e))? =>
                        {
                            stdin.take();
                        }
                        Err(error) => return Err(trace_io("stdin-write", error)),
                    }
                    if sent == input.len() {
                        stdin.take();
                    }
                }
                if exited(identity.pid).map_err(|e| trace_io("owned-exit-observe", e))? {
                    let sample =
                        group_sample(identity).map_err(|e| trace_io("exited-group-sample", e))?;
                    if sample.live > 0 {
                        signal(identity).map_err(|e| trace_io("live-group-signal", e))?;
                        return Err(Error::Recovery);
                    }
                    // Exact leader exit and no live group members do NOT prove pipe EOF.
                    // Keep the same foreground owner draining queued bytes; signalling this
                    // empty/zombie group is unnecessary and may return EPERM on Darwin.
                    if sample.live == 0 && out_done && err_done {
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(())
        })();
        drop(stdin);
        child.stdout = Some(stdout);
        child.stderr = Some(stderr);
        if collect(&mut child, identity, Duration::from_secs(2)).is_err() {
            return self.abandon(&mut slot, child, identity, call);
        }
        result?;
        let status = child
            .try_wait()
            .map_err(|e| trace_io("final-owned-wait", e))?
            .ok_or(Error::Recovery)?;
        call.account_bytes(stdout_bytes.len())?;
        call.account_bytes(stderr_bytes.len())?;
        Ok(Output {
            status,
            stdout: stdout_bytes,
            stderr: stderr_bytes,
        })
    }

    /// Transfer the actual child into retained state before an error can unwind its caller's scratch/lock guards.
    fn abandon<T>(
        &self,
        slot: &mut Option<UnsettledChild>,
        child: Child,
        identity: ProcessIdentity,
        call: &Call,
    ) -> Result<T, Error> {
        let pending = UnsettledChild {
            inner: Arc::new(Mutex::new(Pending {
                child,
                identity,
                locks: Vec::new(),
                artifacts: Vec::new(),
                owner_pid: std::process::id(),
                collected: false,
                funding: Vec::new(),
            })),
            settled: Arc::new(AtomicBool::new(false)),
        };
        // execute checks an empty call scope before spawning, and aborts on its first unresolved child.
        assert!(
            call.retention.set(pending.clone()).is_ok(),
            "one native owner per public call"
        );
        *slot = Some(pending.clone());
        Err(Error::Unsettled(pending))
    }
}

#[cfg(test)]
std::thread_local! {static TEST_EXIT_BEFORE_DRAIN:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};static TEST_EMPTY_SIGNALS:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}
#[cfg(all(test, target_os = "linux"))]
pub(crate) struct QueuedExitFixture;
#[cfg(all(test, target_os = "linux"))]
impl QueuedExitFixture {
    pub fn start() -> Self {
        TEST_EMPTY_SIGNALS.with(|v| v.set(0));
        TEST_EXIT_BEFORE_DRAIN.with(|v| v.set(true));
        Self
    }
    pub fn empty_signals(&self) -> usize {
        TEST_EMPTY_SIGNALS.with(|v| v.get())
    }
}
#[cfg(all(test, target_os = "linux"))]
impl Drop for QueuedExitFixture {
    fn drop(&mut self) {
        TEST_EXIT_BEFORE_DRAIN.with(|v| v.set(false));
    }
}

/// Numeric native-origin evidence only; do not expose paths, arguments or Git stderr.
fn trace_io(stage: &'static str, error: io::Error) -> Error {
    if std::env::var_os("OMNI_NATIVE_TRACE").is_some() {
        eprintln!(
            "omni-native history io-stage: {stage} kind={:?} errno={:?}",
            error.kind(),
            error.raw_os_error()
        );
    }
    error.into()
}
fn trace_error(stage: &'static str, error: Error) -> Error {
    if matches!(&error, &Error::Io) && std::env::var_os("OMNI_NATIVE_TRACE").is_some() {
        eprintln!("omni-native history io-stage: {stage}");
    }
    error
}
/// Set nonblocking only on a live owned pipe, through the safe rustix descriptor API.
fn nonblocking(pipe: &impl std::os::fd::AsFd) -> io::Result<()> {
    let flags = rustix::fs::fcntl_getfl(pipe)?;
    rustix::fs::fcntl_setfl(pipe, flags | rustix::fs::OFlags::NONBLOCK)?;
    Ok(())
}

/// Drain a bounded batch per observation tick; output cannot grow the preallocated vector past its promise.
fn drain(reader: &mut impl Read, output: &mut Vec<u8>, cap: usize) -> Result<bool, Error> {
    let mut bytes = [0u8; 8192];
    #[cfg(test)]
    let batch = if TEST_EXIT_BEFORE_DRAIN.with(|v| v.get()) {
        1
    } else {
        8
    };
    #[cfg(not(test))]
    let batch = 8;
    for _ in 0..batch {
        let remaining = cap.saturating_sub(output.len());
        let bound = bytes.len().min(remaining.saturating_add(1));
        match reader.read(&mut bytes[..bound]) {
            Ok(0) => return Ok(true),
            Ok(n) if n > remaining => return Err(Error::Capacity),
            Ok(n) => output.extend_from_slice(&bytes[..n]),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(false)
}

/// Bounded discard after a failed child; no output allocation or detached I/O survives collection.
fn discard(reader: &mut impl Read) -> io::Result<bool> {
    let mut buffer = [0u8; 8192];
    for _ in 0..8 {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(true),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

/// Observe exit without reaping, pinning the exact original PID until group and I/O settlement.
fn exited(pid: u32) -> io::Result<bool> {
    let pid = Pid::from_raw(pid as i32).ok_or_else(|| io::Error::other("invalid native PID"))?;
    Ok(rustix::process::waitid(
        WaitId::Pid(pid),
        WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG,
    )?
    .is_some())
}

/// An exact owned WNOWAIT exit pins the original PID until the final reap.
/// Missing BSD information alone is never evidence of exit or settlement.
fn checked_leader_exit(identity: ProcessIdentity) -> io::Result<bool> {
    let done = exited(identity.pid)?;
    if !done
        && (identity.start.is_none() || process_identity(identity.pid)?.start != identity.start)
    {
        return Err(io::Error::other("owned identity changed"));
    }
    Ok(done)
}

/// Signal only the captured live leader or its exact owned, still-unreaped exit.
fn signal(identity: ProcessIdentity) -> io::Result<()> {
    checked_leader_exit(identity)?;
    #[cfg(test)]
    if TEST_EXIT_BEFORE_DRAIN.with(|v| v.get())
        && exited(identity.pid)?
        && group_sample(identity)?.live == 0
    {
        TEST_EMPTY_SIGNALS.with(|v| v.set(v.get() + 1));
    }
    let pid =
        Pid::from_raw(identity.pid as i32).ok_or_else(|| io::Error::other("invalid native PID"))?;
    match rustix::process::kill_process_group(pid, rustix::process::Signal::KILL) {
        Ok(()) => Ok(()),
        Err(error) => {
            let error = io::Error::from(error);
            if error.raw_os_error() == Some(libc::ESRCH) {
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

/// Finite collection retains the owner on every unresolved kill/wait/native-I/O condition.
fn collect(
    child: &mut Child,
    mut identity: ProcessIdentity,
    timeout: Duration,
) -> Result<(), Error> {
    if identity.pid != child.id() {
        return Err(Error::Recovery);
    }
    if identity.start.is_none() && !exited(identity.pid)? {
        identity = process_identity(child.id())?;
    }
    drop(child.stdin.take());
    if child
        .stdout
        .as_ref()
        .is_some_and(|pipe| nonblocking(pipe).is_err())
        || child
            .stderr
            .as_ref()
            .is_some_and(|pipe| nonblocking(pipe).is_err())
    {
        return Err(Error::Recovery);
    }
    let end = Instant::now() + timeout;
    loop {
        let complete = (|| -> io::Result<bool> {
            if exited(identity.pid)? && group_sample(identity)?.live == 0 {
                let out = child
                    .stdout
                    .as_mut()
                    .map(discard)
                    .transpose()?
                    .unwrap_or(true);
                let err = child
                    .stderr
                    .as_mut()
                    .map(discard)
                    .transpose()?
                    .unwrap_or(true);
                if out && err && child.try_wait()?.is_some() {
                    drop(child.stdout.take());
                    drop(child.stderr.take());
                    return Ok(true);
                }
            }
            Ok(false)
        })();
        if matches!(complete, Ok(true)) {
            return Ok(());
        }
        let _signal_result = signal(identity); // Never accepted as settlement; the next iteration must prove every fact.
        if Instant::now() >= end {
            return Err(Error::Recovery);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Kernel regular-file extent ceiling before exec; no address-space rlimit is substituted for RSS observation.
fn configure(command: &mut Command, limit: u64) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
    // SAFETY: only async-signal-safe setrlimit is called between fork/exec, with a checked native constant.
    unsafe {
        command.pre_exec(move || {
            let value = libc::rlimit {
                rlim_cur: limit as libc::rlim_t,
                rlim_max: limit as libc::rlim_t,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &value) != 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    Ok(())
}

/// Bounded native process/group observation, not a one-shot peak measurement.
struct Sample {
    live: usize,
    rss: u64,
}

#[cfg(target_os = "linux")]
/// Minimal bounded Linux stat fields; no command lines, environment or user credentials are read.
struct Stat {
    group: u32,
    state: char,
    start: u64,
    rss: u64,
}

/// Read the bounded procfs record for this PID and propagate I/O or format errors.
#[cfg(target_os = "linux")]
fn stat(pid: u32) -> io::Result<Stat> {
    let mut value = String::new();
    File::open(format!("/proc/{pid}/stat"))?
        .take(4096)
        .read_to_string(&mut value)?;
    parse_stat(&value)
}

/// Decode fields 3, 5, 22 and 24 after the parenthesized command name.
/// Linux can drop VmRSS from status before the task becomes a zombie.
/// Stat still reports resident pages. Zero resident bytes do not establish exit.
/// Refuse missing or invalid fields and overflow in the conversion to bytes.
#[cfg(target_os = "linux")]
fn parse_stat(value: &str) -> io::Result<Stat> {
    let mut parts = value
        .rsplit_once(')')
        .ok_or_else(|| io::Error::other("invalid stat"))?
        .1
        .split_whitespace();
    let state = parts
        .next()
        .and_then(|v| v.chars().next())
        .ok_or_else(|| io::Error::other("missing state"))?;
    let group = parts
        .nth(1)
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| io::Error::other("missing group"))?;
    let start = parts
        .nth(16)
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| io::Error::other("missing start"))?;
    let rss = parts
        .nth(1)
        .and_then(|v| v.parse::<u64>().ok())
        .and_then(|pages| pages.checked_mul(rustix::param::page_size() as u64))
        .ok_or_else(|| io::Error::other("invalid RSS"))?;
    Ok(Stat {
        group,
        state,
        start,
        rss,
    })
}

fn process_identity(pid: u32) -> io::Result<ProcessIdentity> {
    #[cfg(target_os = "linux")]
    {
        Ok(ProcessIdentity {
            pid,
            start: Some(stat(pid)?.start),
        })
    }
    #[cfg(target_os = "macos")]
    {
        let info = bsd(pid)?;
        Ok(ProcessIdentity {
            pid,
            start: Some(
                info.pbi_start_tvsec
                    .saturating_mul(1_000_000)
                    .saturating_add(info.pbi_start_tvusec),
            ),
        })
    }
}

#[cfg(target_os = "linux")]
fn group_sample(identity: ProcessIdentity) -> io::Result<Sample> {
    if identity.start.is_none() || process_identity(identity.pid)?.start != identity.start {
        return Err(io::Error::other("owned identity changed"));
    }
    let mut sample = Sample { live: 0, rss: 0 };
    for (index, entry) in fs::read_dir("/proc")?.enumerate() {
        if index > 131_072 {
            return Err(io::Error::other("native process observation bound"));
        }
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|v| v.parse::<u32>().ok())
        else {
            continue;
        };
        // Kernel threads may have PGID zero; rustix getpgid assumes a nonzero group, so use the checked native query here.
        // SAFETY: getpgid takes only a bounded numeric PID, writes no memory and returns a native scalar.
        let group = unsafe {
            libc::getpgid(i32::try_from(pid).map_err(|_| io::Error::other("invalid PID"))?)
        };
        if group < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ESRCH) {
                continue;
            }
            return Err(error);
        }
        if group as u32 != identity.pid {
            continue;
        }
        let current = match stat(pid) {
            Ok(value) => value,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if current.group != identity.pid || matches!(current.state, 'Z' | 'X') {
            continue;
        }
        sample.live += 1;
        sample.rss = sample
            .rss
            .checked_add(current.rss)
            .ok_or_else(|| io::Error::other("RSS overflow"))?;
    }
    Ok(sample)
}

#[cfg(target_os = "macos")]
fn bsd(pid: u32) -> io::Result<libc::proc_bsdinfo> {
    // SAFETY: fixed-size native buffer; success requires an exact native result length.
    unsafe {
        let mut value: libc::proc_bsdinfo = std::mem::zeroed();
        let n = libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut value as *mut libc::proc_bsdinfo).cast(),
            std::mem::size_of_val(&value) as i32,
        );
        if n != std::mem::size_of_val(&value) as i32 {
            return Err(io::Error::last_os_error());
        }
        Ok(value)
    }
}
#[cfg(target_os = "macos")]
fn group_sample(identity: ProcessIdentity) -> io::Result<Sample> {
    let leader_done = checked_leader_exit(identity)?;
    let mut pids = [0i32; 4096];
    // SAFETY: fixed PID array for the one owned group, libproc PROC_PGRP_ONLY=2.
    let bytes = unsafe {
        libc::proc_listpids(
            2,
            identity.pid,
            pids.as_mut_ptr().cast(),
            std::mem::size_of_val(&pids) as i32,
        )
    };
    if bytes < 0 || bytes as usize >= std::mem::size_of_val(&pids) {
        return Err(io::Error::other("native group observation bound"));
    }
    let mut sample = Sample { live: 0, rss: 0 };
    for &pid in &pids[..bytes as usize / std::mem::size_of::<i32>()] {
        if pid <= 0 || (pid as u32 == identity.pid && leader_done) {
            continue;
        }
        if bsd(pid as u32)?.pbi_status == 5 {
            continue;
        }
        // SAFETY: fixed-size native task buffer; exact result length is required.
        let rss = unsafe {
            let mut task: libc::proc_taskinfo = std::mem::zeroed();
            let n = libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTASKINFO,
                0,
                (&mut task as *mut libc::proc_taskinfo).cast(),
                std::mem::size_of_val(&task) as i32,
            );
            if n != std::mem::size_of_val(&task) as i32 {
                return Err(io::Error::last_os_error());
            }
            task.pti_resident_size
        };
        sample.live += 1;
        sample.rss = sample
            .rss
            .checked_add(rss)
            .ok_or_else(|| io::Error::other("RSS overflow"))?;
    }
    Ok(sample)
}

/// Failure while querying a directory descriptor's lasting filesystem volume identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VolumeIdError {
    /// The filesystem does not expose a tested lasting volume or subvolume identity.
    UnsupportedFilesystem,
    /// Operating-system metadata query failed.
    Io,
}

/// Convert a `(seconds, nanoseconds)` pair into signed nanoseconds since the Unix epoch when valid.
fn stamp_ns(sec: impl TryInto<i64>, nsec: impl TryInto<u64>) -> Option<i128> {
    let sec: i64 = sec.try_into().ok()?;
    let nsec: u64 = nsec.try_into().ok()?;
    if nsec >= 1_000_000_000 {
        return None;
    }
    i128::from(sec)
        .checked_mul(1_000_000_000)?
        .checked_add(i128::from(nsec))
}

/// Observe the directory creation timestamp in signed nanoseconds when the filesystem reports one.
pub(crate) fn directory_birth_ns(file: &File) -> io::Result<Option<i128>> {
    #[cfg(target_os = "linux")]
    {
        let flags = rustix::fs::AtFlags::EMPTY_PATH
            | rustix::fs::AtFlags::SYMLINK_NOFOLLOW
            | rustix::fs::AtFlags::NO_AUTOMOUNT;
        let sample = match rustix::fs::statx(file, c"", flags, rustix::fs::StatxFlags::BTIME) {
            Ok(sample) => sample,
            Err(errno)
                if errno == rustix::io::Errno::NOSYS || errno == rustix::io::Errno::OPNOTSUPP =>
            {
                return Ok(None);
            }
            Err(errno) => return Err(io::Error::from(errno)),
        };
        if (sample.stx_mask & rustix::fs::StatxFlags::BTIME.bits()) == 0 {
            return Ok(None);
        }
        Ok(stamp_ns(
            sample.stx_btime.tv_sec,
            u64::from(sample.stx_btime.tv_nsec),
        ))
    }
    #[cfg(target_os = "macos")]
    {
        let stat = rustix::fs::fstat(file).map_err(io::Error::from)?;
        if stat.st_birthtime == 0 && stat.st_birthtime_nsec == 0 {
            Ok(None)
        } else {
            Ok(stamp_ns(stat.st_birthtime, stat.st_birthtime_nsec))
        }
    }
}

/// Return a canonical filesystem, subvolume, or live `tmpfs` mount-instance identifier for an open directory descriptor.
pub(crate) fn lasting_volume_id(file: &File) -> Result<String, VolumeIdError> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        const EXT4_SUPER_MAGIC: u64 = 0x0000_ef53;
        const BTRFS_SUPER_MAGIC: u64 = 0x9123_683e;
        const TMPFS_MAGIC: u64 = 0x0102_1994;

        // SAFETY: zero-initialized libc::statfs has no Rust invariants; fstatfs writes its native layout.
        let mut fs: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatfs(file.as_raw_fd(), &mut fs) } != 0 {
            return Err(VolumeIdError::Io);
        }
        let magic = (fs.f_type as u64) & 0xffff_ffff;
        if !matches!(magic, EXT4_SUPER_MAGIC | BTRFS_SUPER_MAGIC | TMPFS_MAGIC) {
            return Err(VolumeIdError::UnsupportedFilesystem);
        }
        // SAFETY: libc::fsid_t is a two-word 64-bit POD value across all Linux ABIs.
        let words: [u32; 2] = unsafe { std::mem::transmute::<libc::fsid_t, [u32; 2]>(fs.f_fsid) };
        if words == [0, 0] {
            return Err(VolumeIdError::UnsupportedFilesystem);
        }
        Ok(format!(
            "linux-fsid:{magic:08x}:{:08x}{:08x}",
            words[0], words[1]
        ))
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        const ATTR_BIT_MAP_COUNT: u16 = 5;
        const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
        const ATTR_VOL_INFO: u32 = 0x8000_0000;
        const ATTR_VOL_UUID: u32 = 0x0004_0000;

        /// Returned attribute bitmaps populated by `fgetattrlist` when `ATTR_CMN_RETURNED_ATTRS` is set.
        #[repr(C)]
        #[derive(Copy, Clone, Default)]
        struct AttributeSet {
            commonattr: u32,
            volattr: u32,
            dirattr: u32,
            fileattr: u32,
            forkattr: u32,
        }

        /// Request bitmap structure passed to macOS `fgetattrlist`.
        #[repr(C)]
        struct AttrList {
            bitmapcount: u16,
            reserved: u16,
            commonattr: u32,
            volattr: u32,
            dirattr: u32,
            fileattr: u32,
            forkattr: u32,
        }

        /// Output buffer layout for `ATTR_CMN_RETURNED_ATTRS` plus `ATTR_VOL_UUID`.
        #[repr(C)]
        #[derive(Copy, Clone, Default)]
        struct VolUuidBuf {
            length: u32,
            returned: AttributeSet,
            uuid: [u8; 16],
        }

        unsafe extern "C" {
            /// Query filesystem volume attributes directly from an open descriptor on macOS.
            fn fgetattrlist(
                fd: libc::c_int,
                attr_list: *const libc::c_void,
                attr_buf: *mut libc::c_void,
                attr_buf_size: libc::size_t,
                options: libc::c_ulong,
            ) -> libc::c_int;
        }

        let req = AttrList {
            bitmapcount: ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: ATTR_CMN_RETURNED_ATTRS,
            volattr: ATTR_VOL_INFO | ATTR_VOL_UUID,
            dirattr: 0,
            fileattr: 0,
            forkattr: 0,
        };
        let mut out = VolUuidBuf::default();
        // SAFETY: req and out are valid stack-allocated repr(C) buffers sized to VolUuidBuf.
        let rc = unsafe {
            fgetattrlist(
                file.as_raw_fd(),
                (&raw const req).cast(),
                (&raw mut out).cast(),
                std::mem::size_of::<VolUuidBuf>(),
                0,
            )
        };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if matches!(err.raw_os_error(), Some(libc::ENOTSUP | libc::EOPNOTSUPP)) {
                return Err(VolumeIdError::UnsupportedFilesystem);
            }
            return Err(VolumeIdError::Io);
        }
        if (out.length as usize) < std::mem::size_of::<VolUuidBuf>()
            || (out.returned.volattr & ATTR_VOL_UUID) == 0
            || out.uuid == [0u8; 16]
        {
            return Err(VolumeIdError::UnsupportedFilesystem);
        }
        let mut text = String::with_capacity(42);
        text.push_str("macos-vol:");
        for byte in out.uuid {
            use std::fmt::Write as _;
            let _ = write!(text, "{byte:02x}");
        }
        Ok(text)
    }
}

/// Linux can report a running task with its address space already released.
/// Check that observation, a charged live task and incomplete or overflowing records.
#[cfg(all(test, target_os = "linux"))]
#[test]
fn observes_resident_pages_through_address_space_release() {
    let fields =
        "12 (name with ) inside) R 1 12 6 7 8 4194316 10 11 12 13 14 15 16 17 18 19 20 21 81";
    let exiting = parse_stat(&format!("{fields} 0 0 25")).unwrap();
    assert_eq!((exiting.group, exiting.state, exiting.start), (12, 'R', 81));
    assert_eq!(exiting.rss, 0);
    let live = parse_stat(&format!("{fields} 65536 3 25")).unwrap();
    assert_eq!(live.rss, 3 * rustix::param::page_size() as u64);
    assert!(parse_stat(&format!("{fields} 0")).is_err());
    assert!(parse_stat(&format!("{fields} 0 invalid")).is_err());
    assert!(parse_stat(&format!("{fields} 0 {}", u64::MAX)).is_err());
}
