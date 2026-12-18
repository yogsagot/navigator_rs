//! Running a child program on a pty this application owns.
//!
//! The counterpart to [`crate::console`]: that module turns a program's
//! output into cells, this one is where the output comes from.  Owning the pty
//! is the whole trick.  A program started the ordinary way writes to the real
//! terminal and the bytes are gone; started here it writes to a pty whose
//! other end we hold, so its output can be kept, painted behind the panels,
//! and scrolled back through.
//!
//! There is a cost, and it is worth stating plainly: a program only ever
//! talks to what [`crate::console`] can emulate.  For the line-oriented output
//! a file manager runs -- listings, compilers, version control -- that is
//! everything.  A full-screen program wanting the terminal to itself is better
//! served by [`run_on_terminal`], which hands it the real one and accepts that
//! its output cannot then be captured.
//!
//! The pty is read on a thread of its own, as the tty is, and what it reads
//! reaches the event loop through a [`Waker`]: the handlers run on the loop,
//! with the application's context, as Python's `loop.add_reader` callbacks
//! did.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::application::{AppContext, Waker};
use crate::terminal::TerminalDevice;

/// What a child is told it is talking to.  The console implements the xterm
/// sequences a program is likely to reach for; claiming anything richer would
/// invite escapes it would drop on the floor.
pub const DEFAULT_TERM: &str = "xterm-256color";

/// Set in every child's environment, the way DOS Navigator set its own
/// marker, so a shell profile can tell it is running inside the file manager.
pub const MARKER: &str = "NAVIGATOR";

/// How often the reader looks up from the pty to see whether it was closed.
const READ_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The wait status of a child that could not be executed: what a forked child
/// reports when its `exec` fails and it exits 127, as a shell does.
const NOT_EXECUTED: i32 = 127 << 8;

/// Handed each chunk the child writes, on the event loop.
pub type OutputHandler = Arc<dyn Fn(&mut AppContext, Vec<u8>) + Send + Sync>;

/// Handed the child's raw wait status once it has finished, on the event loop.
pub type ExitHandler = Arc<dyn Fn(&mut AppContext, i32) + Send + Sync>;

/// Tell the pty at `fd` how big it is.
///
/// Setting it on the master is enough: the kernel carries the size to the
/// slave and raises `SIGWINCH` on the foreground process group itself, so
/// nothing here has to signal the child by hand.
pub fn set_winsize(fd: &impl AsRawFd, columns: u16, lines: u16) -> io::Result<()> {
    let size = winsize(columns, lines);
    // SAFETY: TIOCSWINSZ reads one `winsize` through the pointer, which
    // outlives the call.
    let result = unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCSWINSZ, &size) };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn winsize(columns: u16, lines: u16) -> libc::winsize {
    libc::winsize {
        ws_row: lines.max(1),
        ws_col: columns.max(1),
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

/// Mark `fd` close-on-exec, so a child never inherits the master by accident.
fn set_cloexec(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY: plain fcntl calls on a descriptor this process owns.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFD);
        if flags == -1 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, flags | libc::FD_CLOEXEC) == -1
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn set_nonblocking(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY: plain fcntl calls on a descriptor this process owns.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags == -1 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) == -1
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// A fresh pty pair, `(master, slave)`, sized `columns` x `lines`.
fn open_pty(columns: u16, lines: u16) -> io::Result<(OwnedFd, OwnedFd)> {
    let mut master = -1;
    let mut slave = -1;
    let size = winsize(columns, lines);
    // SAFETY: openpty writes two descriptors through the pointers and reads
    // the size; the name and termios arguments may be null.
    let result = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            &size,
        )
    };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openpty succeeded, so both are open descriptors nobody else owns.
    let pair = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    set_cloexec(&pair.0)?;
    set_cloexec(&pair.1)?;
    Ok(pair)
}

/// A child program on a pty, read on a thread and reported on the loop.
///
/// `on_output` is handed each chunk the child writes -- normally to feed a
/// [`crate::console::ConsoleScreen`] -- and `on_exit` is called once with the
/// wait status when it finishes.
pub struct PtyProcess {
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub term: String,
    /// The environment to start in; `None` is this process's own.
    environment: Option<Vec<(String, String)>>,
    pub columns: u16,
    pub lines: u16,
    pub on_output: Option<OutputHandler>,
    pub on_exit: Option<ExitHandler>,
    pid: Option<i32>,
    is_started: bool,
    /// Set by the reader once the child has been waited for.
    status: Arc<Mutex<Option<i32>>>,
    master: Option<OwnedFd>,
    stop: Arc<AtomicBool>,
}

impl PtyProcess {
    pub fn new(argv: &[impl AsRef<str>]) -> PtyProcess {
        PtyProcess {
            argv: argv.iter().map(|word| word.as_ref().to_string()).collect(),
            cwd: None,
            term: DEFAULT_TERM.to_string(),
            environment: None,
            columns: 80,
            lines: 24,
            on_output: None,
            on_exit: None,
            pid: None,
            is_started: false,
            status: Arc::new(Mutex::new(None)),
            master: None,
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> PtyProcess {
        self.cwd = Some(cwd.into());
        self
    }

    /// Start in exactly `environment`, rather than this process's own.
    pub fn with_environment(mut self, environment: Vec<(String, String)>) -> PtyProcess {
        self.environment = Some(environment);
        self
    }

    pub fn with_size(mut self, columns: u16, lines: u16) -> PtyProcess {
        self.columns = columns.max(1);
        self.lines = lines.max(1);
        self
    }

    pub fn with_term(mut self, term: impl Into<String>) -> PtyProcess {
        self.term = term.into();
        self
    }

    pub fn on_output(
        mut self,
        handler: impl Fn(&mut AppContext, Vec<u8>) + Send + Sync + 'static,
    ) -> PtyProcess {
        self.on_output = Some(Arc::new(handler));
        self
    }

    pub fn on_exit(
        mut self,
        handler: impl Fn(&mut AppContext, i32) + Send + Sync + 'static,
    ) -> PtyProcess {
        self.on_exit = Some(Arc::new(handler));
        self
    }

    pub fn pid(&self) -> Option<i32> {
        self.pid
    }

    /// The child's raw wait status, once it has finished.
    pub fn status(&self) -> Option<i32> {
        *self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn is_running(&self) -> bool {
        self.pid.is_some() && self.status().is_none()
    }

    /// The environment the child is started in.
    pub fn environment(&self) -> Vec<(String, String)> {
        let mut environment: Vec<(String, String)> = match &self.environment {
            Some(environment) => environment.clone(),
            None => std::env::vars().collect(),
        };
        let mut set = |name: &str, value: String| {
            environment.retain(|(key, _)| key != name);
            environment.push((name.to_string(), value));
        };
        set("TERM", self.term.clone());
        set("COLUMNS", self.columns.to_string());
        set("LINES", self.lines.to_string());
        set(MARKER, "1".to_string());
        environment
    }

    /// Start the child and start reading from it; what it writes and its
    /// exit reach the loop `waker` belongs to.
    ///
    /// A program that cannot be executed is not an error here, any more than
    /// it is for a forked child whose `exec` fails: it is reported through
    /// `on_exit`, with status 127.  Starting twice is refused.
    pub fn start(&mut self, waker: &Waker) -> io::Result<()> {
        if self.is_started {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "process already started",
            ));
        }
        self.is_started = true;
        let (master, slave) = open_pty(self.columns, self.lines)?;

        let mut command = Command::new(&self.argv[0]);
        command
            .args(&self.argv[1..])
            .env_clear()
            .envs(self.environment())
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        if let Some(cwd) = &self.cwd {
            command.current_dir(cwd);
        }
        // SAFETY: only async-signal-safe calls between fork and exec.  This is
        // the part that is easy to get wrong: a new session, then the slave
        // -- already standard input -- as its controlling terminal.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = match command.spawn() {
            Ok(child) => child,
            Err(_) => {
                // What a forked child that cannot exec reports.
                *self
                    .status
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(NOT_EXECUTED);
                if let Some(on_exit) = self.on_exit.clone() {
                    waker.call(move |context| on_exit(context, NOT_EXECUTED));
                }
                return Ok(());
            }
        };
        drop(command); // lets go of the parent's copies of the slave

        self.pid = i32::try_from(child.id()).ok();
        set_nonblocking(&master)?;
        let reader = master.try_clone()?;
        self.master = Some(master);
        spawn_reader(
            reader,
            child,
            waker.clone(),
            self.on_output.clone(),
            self.on_exit.clone(),
            self.status.clone(),
            self.stop.clone(),
        );
        Ok(())
    }

    pub fn set_size(&mut self, columns: u16, lines: u16) {
        self.columns = columns.max(1);
        self.lines = lines.max(1);
        if let Some(master) = &self.master {
            let _ = set_winsize(master, self.columns, self.lines);
        }
    }

    /// Send `data` to the child as though it had been typed.
    pub fn write(&self, data: &[u8]) {
        let Some(master) = &self.master else {
            return;
        };
        if data.is_empty() {
            return;
        }
        // SAFETY: writes from a live slice to a descriptor this process owns.
        // A full pty drops the rest, as a non-blocking write would.
        let _ = unsafe { libc::write(master.as_raw_fd(), data.as_ptr().cast(), data.len()) };
    }

    /// Signal the child's whole process group.
    pub fn signal(&self, signal: i32) {
        let Some(pid) = self.pid.filter(|_| self.is_running()) else {
            return;
        };
        // SAFETY: plain syscalls with integer arguments.
        unsafe {
            let group = libc::getpgid(pid);
            if group != -1 {
                libc::killpg(group, signal);
            }
        }
    }

    pub fn terminate(&self) {
        self.signal(libc::SIGTERM);
    }

    pub fn kill(&self) {
        self.signal(libc::SIGKILL);
    }

    /// Stop reading and let go of the pty, without waiting for the child.
    pub fn close(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.master = None;
    }
}

impl Drop for PtyProcess {
    fn drop(&mut self) {
        self.close();
    }
}

/// Read the pty until the child is gone or `stop` is set, posting what
/// arrives to the loop; then wait for the child and post its status.
#[allow(clippy::too_many_arguments)]
fn spawn_reader(
    master: OwnedFd,
    mut child: Child,
    waker: Waker,
    on_output: Option<OutputHandler>,
    on_exit: Option<ExitHandler>,
    status: Arc<Mutex<Option<i32>>>,
    stop: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let mut buffer = vec![0u8; 65536];
        loop {
            if stop.load(Ordering::Relaxed) {
                // Closed: nobody is listening for the exit any more.
                return;
            }
            let mut poll = libc::pollfd {
                fd: master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let timeout = READ_POLL_INTERVAL.as_millis() as i32;
            // SAFETY: one pollfd, which outlives the call.
            if unsafe { libc::poll(&mut poll, 1, timeout) } <= 0 {
                continue;
            }
            // SAFETY: reads into a live buffer of the length given.
            let count =
                unsafe { libc::read(master.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
            if count > 0 {
                if let Some(on_output) = on_output.clone() {
                    let data = buffer[..count as usize].to_vec();
                    waker.call(move |context| on_output(context, data));
                }
                continue;
            }
            if count == -1 && io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock {
                continue;
            }
            // A pty master reports EIO rather than end of input once the last
            // process holding the slave has gone.  That is this loop's exit.
            break;
        }
        drop(master);
        let code = child.wait().map_or(0, |exit| exit.into_raw());
        *status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(code);
        if let Some(on_exit) = on_exit {
            waker.call(move |context| on_exit(context, code));
        }
    });
}

/// Run `argv` on the real terminal, with the application stood down, and
/// return its exit code -- the signal's number negated if one killed it.
///
/// The escape hatch for a program that wants the terminal to itself.  Its
/// output goes to the terminal rather than into a console screen, so it
/// cannot afterwards be shown behind the panels -- which is precisely the
/// limitation Ctrl+O exists to avoid, and the reason this is the exception
/// rather than the rule.
pub fn run_on_terminal(
    terminal: &mut dyn TerminalDevice,
    argv: &[impl AsRef<str>],
    cwd: Option<&std::path::Path>,
) -> io::Result<i32> {
    terminal.stop();
    let mut command = Command::new(argv[0].as_ref());
    command.args(argv[1..].iter().map(AsRef::as_ref));
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let outcome = command.status();
    terminal.start();
    let status = outcome?;
    Ok(status
        .code()
        .unwrap_or_else(|| -status.signal().unwrap_or(0)))
}
