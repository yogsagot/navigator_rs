//! Printing: the system's spooler, where DOS Navigator had its own.
//!
//! Python's `navigator/printing.py`.  DN's `Print` (`EDITOR.PAS`) wrote what
//! was to be printed to a `.PRN` file and posted `cmFilePrint`, and
//! `PRINTMAN.PAS`'s print manager fed the file to the printer port set up
//! under Options.  A POSIX system has that manager already -- CUPS, or the
//! BSD spooler -- so the text is handed to `lp`, or `lpr` where there is no
//! `lp`, which print on `$PRINTER` or the default destination.  No temporary
//! file, no queue window, and no form feed at the end: the spooler ejects the
//! page itself.
//!
//! The spooler may take its time, so a job runs on a thread of its own
//! ([`Spooler::run_off_loop`]); a [`Spooler`] is made on the loop's thread,
//! which is where a test's stand-in ([`hooks::SPOOLER`]) is read, as the
//! viewer's `Finder` takes its hook when made.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the spooler may take to accept a job.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// What says there is nothing to print with.
pub const NO_SPOOLER: &str = "No print command: neither lp nor lpr is installed";

/// Whether a program of that name is on the `PATH`.
pub type Which = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Run `argv` with `input` on its standard input: its exit status and what it
/// wrote to standard error, or why it could not be run.
pub type Run =
    Arc<dyn Fn(&[String], Option<&[u8]>) -> Result<(i32, Vec<u8>), String> + Send + Sync>;

/// What Python's tests monkeypatch, `shutil.which` and `subprocess.run`.
pub mod hooks {
    use std::cell::RefCell;

    use super::{Run, Which};

    thread_local! {
        /// A stand-in for the spooler, read when a [`super::Spooler`] is made.
        pub static SPOOLER: RefCell<Option<(Which, Run)>> = const { RefCell::new(None) };
    }
}

/// The command that prints its standard input, if there is one.
pub fn print_command(which: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
    ["lp", "lpr"]
        .into_iter()
        .find(|name| which(name))
        .map(|name| vec![name.to_string()])
}

/// The spooler as the loop's thread finds it: the real one, or a test's.
#[derive(Clone)]
pub struct Spooler {
    which: Which,
    run: Run,
}

impl Spooler {
    /// Made on the loop's thread, where a test's stand-in is.
    pub fn new() -> Spooler {
        hooks::SPOOLER
            .with(|hook| hook.borrow().clone())
            .map(|(which, run)| Spooler { which, run })
            .unwrap_or_else(|| Spooler {
                which: Arc::new(|name: &str| navkit::clipboard::which(name).is_some()),
                run: Arc::new(run_command),
            })
    }

    fn run(&self, argv: &[String], data: Option<&[u8]>) -> Option<String> {
        match (self.run)(argv, data) {
            Err(error) => Some(format!("{}: {error}", argv[0])),
            Ok((0, _)) => None,
            Ok((code, stderr)) => {
                let message = String::from_utf8_lossy(&stderr).trim().to_string();
                Some(if message.is_empty() {
                    format!("{} failed ({code})", argv[0])
                } else {
                    message
                })
            }
        }
    }

    /// Print the file at `path` as it is on disk; None once queued, else why
    /// not.
    ///
    /// The file manager's Ctrl+F9: the spooler is given the name, as DN's
    /// print manager was given `cmFilePrint`'s, and reads the file itself.
    pub fn spool_file(&self, path: &Path) -> Option<String> {
        let Some(mut argv) = print_command(&*self.which) else {
            return Some(NO_SPOOLER.to_string());
        };
        // Absolute, so the name can never be read as an option.
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        argv.push(path.display().to_string());
        self.run(&argv, None)
    }

    /// Print `data`; None once the spooler has the job, else why not.
    ///
    /// Blocks for as long as the spooler takes to answer, so it is run off
    /// the loop.  A byte that was not UTF-8 in the file goes out as it was.
    pub fn spool(&self, data: &[u8]) -> Option<String> {
        let Some(argv) = print_command(&*self.which) else {
            return Some(NO_SPOOLER.to_string());
        };
        self.run(&argv, Some(data))
    }

    /// `work` on a thread of its own, awaited: Python's `run_in_executor`.
    pub async fn run_off_loop<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Spooler) -> T + Send + 'static,
    ) -> Option<T> {
        let spooler = self.clone();
        let (answer, answered) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = answer.send(work(&spooler));
        });
        answered.await.ok()
    }
}

impl Default for Spooler {
    fn default() -> Spooler {
        Spooler::new()
    }
}

/// `subprocess.run(argv, input=data, capture_output=True, timeout=TIMEOUT)`.
fn run_command(argv: &[String], data: Option<&[u8]>) -> Result<(i32, Vec<u8>), String> {
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(if data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    // Fed and drained on threads, so a spooler that fills one pipe while we
    // write the other cannot hang us.
    let feeder = data.map(|data| {
        let data = data.to_vec();
        let mut stdin = child.stdin.take().expect("a piped stdin");
        std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
        })
    });
    let mut stderr = child.stderr.take().expect("a piped stderr");
    let drainer = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stderr.read_to_end(&mut out);
        out
    });
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait().map_err(|error| error.to_string())? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "Command '{argv:?}' timed out after {} seconds",
                    TIMEOUT.as_secs()
                ));
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    if let Some(feeder) = feeder {
        let _ = feeder.join();
    }
    let stderr = drainer.join().unwrap_or_default();
    // A signal leaves no code; Python's `returncode` is then minus the signal.
    let code = status.code().unwrap_or_else(|| {
        use std::os::unix::process::ExitStatusExt;
        -status.signal().unwrap_or(1)
    });
    Ok((code, stderr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lpr_stands_in_where_there_is_no_lp() {
        assert_eq!(
            print_command(&|name| name == "lp"),
            Some(vec!["lp".to_string()])
        );
        assert_eq!(
            print_command(&|name| name == "lpr"),
            Some(vec!["lpr".to_string()])
        );
        assert_eq!(print_command(&|_| false), None);
    }

    // Beyond Python's: the real runner, on programs every system has.

    #[test]
    fn the_runner_feeds_the_input_and_reads_the_status_and_errors() {
        let argv = |words: &[&str]| {
            words
                .iter()
                .map(|word| word.to_string())
                .collect::<Vec<_>>()
        };
        let (code, stderr) =
            run_command(&argv(&["sh", "-c", "cat >&2; exit 3"]), Some(b"hello")).unwrap();
        assert_eq!((code, stderr), (3, b"hello".to_vec()));
        assert!(run_command(&argv(&["navigator-no-such-program"]), None).is_err());
    }

    #[test]
    fn a_refusal_is_its_message_or_its_status() {
        let spooler = |code: i32, stderr: &'static [u8]| Spooler {
            which: Arc::new(|name: &str| name == "lp"),
            run: Arc::new(move |_: &[String], _: Option<&[u8]>| Ok((code, stderr.to_vec()))),
        };
        assert_eq!(spooler(0, b"").spool(b"x"), None);
        assert_eq!(
            spooler(1, b" no printer \n").spool(b"x").as_deref(),
            Some("no printer")
        );
        assert_eq!(
            spooler(2, b"").spool(b"x").as_deref(),
            Some("lp failed (2)")
        );
        let none = Spooler {
            which: Arc::new(|_: &str| false),
            run: Arc::new(|_: &[String], _: Option<&[u8]>| Ok((0, Vec::new()))),
        };
        assert_eq!(
            none.spool_file(Path::new("/x")).as_deref(),
            Some(NO_SPOOLER)
        );
    }

    #[test]
    fn a_file_is_named_absolutely_so_it_is_never_an_option() {
        let given = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = given.clone();
        let spooler = Spooler {
            which: Arc::new(|name: &str| name == "lp"),
            run: Arc::new(move |argv: &[String], _: Option<&[u8]>| {
                seen.lock().unwrap().push(argv.to_vec());
                Ok((0, Vec::new()))
            }),
        };
        assert_eq!(spooler.spool_file(Path::new("-x.txt")), None);
        let wanted = std::env::current_dir().unwrap().join("-x.txt");
        assert_eq!(
            *given.lock().unwrap(),
            [vec!["lp".to_string(), wanted.display().to_string()]]
        );
    }
}
