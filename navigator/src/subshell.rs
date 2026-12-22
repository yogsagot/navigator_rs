//! The shell behind the command line: one, long-lived, and never shown its
//! prompt.
//!
//! Python's `navigator/subshell.py`.  DOS Navigator ran each command line by
//! quitting to its loader, which handed the string to `COMSPEC /C` and
//! restarted the file manager afterwards (`RUNCMD.INC`'s `ExecString`,
//! `DN.ASM`).  The current directory survived the round trip because DOS kept
//! it globally, so a `cd` typed on the command line moved the panel the file
//! manager came back to.  A POSIX process cannot change its parent's
//! directory, so the nearest thing that keeps that property is a shell that
//! outlives every command: the user's `$SHELL`, on the console's pty, with
//! their own rc files loaded -- aliases, functions and variables included --
//! and one hook added after them.
//!
//! **The hook is how the shell talks back.**  Before every prompt it prints a
//! private OSC carrying the last command's status and the shell's `$PWD`, and
//! it brackets the prompt itself between two more.  So Navigator learns
//!
//! * *when a command finished*, which is when the panels come back;
//! * *where the shell is*, which is how a typed `cd` moves the active panel;
//! * *which bytes are the prompt*, which are **held back** rather than
//!   painted.  The command line is the prompt the user types at; a second one
//!   sitting in the console would be a lie about where the keys go.  The
//!   held-back prompt is painted only when a command is sent, immediately
//!   before the shell echoes it, so the console log reads `/home/user>ls` --
//!   which is what DOS Navigator's `DosWrite(ActiveDir + '>' + S)` left on the
//!   user screen.
//!
//! Each mark is `ESC ] 6973 ; <nonce> ; <kind> [; <data>] BEL`.  The nonce is
//! random per shell, so a program that happens to print something
//! mark-shaped -- a nested shell with the same rc, a `cat` of this file --
//! cannot forge a finished command.  A mark with a foreign nonce is not a mark
//! and goes to the screen, where the emulator drops an OSC it does not know.
//!
//! **The directory flows both ways.**  The shell tells Navigator where it is
//! after every command; Navigator tells the shell where the active panel is
//! before one, with a *silent* `cd`: a leading space keeps it out of the
//! history, and everything the shell prints until its next prompt is
//! swallowed.  Only when the two differ, so an ordinary command costs no extra
//! round trip.
//!
//! Python's `Subshell` calls back (`on_output`, `on_finished`, `on_exit`);
//! here the pty's handlers reach the loop with an `AppContext` and nothing
//! else, so the owner ([`crate::widgets::console::Console`]) hands them over
//! as a [`Connection`], and each step answers with a [`Report`] of what
//! happened rather than calling anybody.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use navkit::application::{AppContext, Waker};
use navkit::console::ConsoleScreen;
use navkit::events::CustomEvent;
use navkit::process::PtyProcess;
use navkit::reactive::Reactive;

/// The OSC number the marks are carried under.  Private: no terminal assigns
/// it.
pub const MARK: u32 = 6973;

/// Bracketed paste on and off, as the shell's line editor announces them.
const PASTE_ON: &[u8] = b"\x1b[?2004h";
const PASTE_OFF: &[u8] = b"\x1b[?2004l";

/// The shell is back at its prompt after a command the command line sent.
///
/// Emitted from the console rather than acted on in the pty's handler, so
/// whatever it changes -- the panels coming back, the focus, a panel's
/// directory -- is dispatched and painted like any keystroke.  Python posts
/// it to the application; here it walks up from the console to the `Shell`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandFinished {
    pub status: i32,
    pub cwd: Option<PathBuf>,
}

impl CustomEvent for CommandFinished {}

/// What one step of the conversation did, for the owner to act on.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Something reached the screen: the console's revision moves.
    pub fed: bool,
    /// A command the command line sent is done.
    pub finished: Option<CommandFinished>,
}

/// A handler the pty reaches the loop with.
pub type Handler<T> = Arc<dyn Fn(&mut AppContext, T) + Send + Sync>;

/// How a started shell's output and exit get back to whoever owns it.
#[derive(Clone)]
pub struct Connection {
    pub waker: Waker,
    pub on_output: Handler<Vec<u8>>,
    pub on_exit: Handler<i32>,
    /// The shell has said nothing for [`LINE_EDITOR_WAIT`] since a prompt:
    /// the owner hands the number back to [`Subshell::on_quiet`].
    pub on_quiet: Handler<u64>,
}

/// How long a command waits after the prompt for the line editor to say
/// whether it takes bracketed paste.
///
/// **Not in Python**, which sends at the prompt's end and decides on brackets
/// from the read the mark came in.  zsh's line editor turns bracketed paste
/// on *after* the prompt it printed, so whether the two share a read is
/// timing: when they do not, a tab in the command is a completion request.
/// Here a command waits until bracketed paste is turned on, or until the
/// shell has said nothing for this long -- each read starts the wait again,
/// since zsh writes its line editor's start in several (`dash` has no line
/// editor to start, and says nothing).
pub const LINE_EDITOR_WAIT: std::time::Duration = std::time::Duration::from_millis(50);

/// bash: its own rc files, then a `PROMPT_COMMAND` hook.  `NONCE` and `{MARK}`
/// are filled in by [`filled`].
const BASH_RC: &str = r#"[ -r /etc/bash.bashrc ] && . /etc/bash.bashrc
[ -r ~/.bashrc ] && . ~/.bashrc
__nav_prompt() {
    local p=${PWD//\\/\\\\}
    p=${p//\$/\\\$}
    p=${p//\`/\\\`}
    printf '\033]{MARK};NONCE;D;%s;%s\007' "$__nav_status" "$PWD"
    PS1="\[\033]{MARK};NONCE;A\007\]$p>\[\033]{MARK};NONCE;B\007\]"
    PS2=''
}
if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
    PROMPT_COMMAND=('__nav_status=$?' "${PROMPT_COMMAND[@]}" __nav_prompt)
else
    PROMPT_COMMAND="__nav_status=\$?;${PROMPT_COMMAND:+$PROMPT_COMMAND;}__nav_prompt"
fi
HISTCONTROL="ignorespace${HISTCONTROL:+:$HISTCONTROL}"
"#;

/// zsh reads every startup file from `$ZDOTDIR`, so it is pointed here and
/// each of these reads the user's own from where it really is.
const ZSH_ENV: &str = r#"__nav_zdotdir=$ZDOTDIR
ZDOTDIR=${NAV_USER_ZDOTDIR:-$HOME}
[[ -r $ZDOTDIR/.zshenv ]] && source $ZDOTDIR/.zshenv
NAV_USER_ZDOTDIR=$ZDOTDIR
ZDOTDIR=$__nav_zdotdir
"#;

/// zsh: the user's `.zshrc`, then `precmd_functions` around theirs.
const ZSH_RC: &str = r#"ZDOTDIR=$NAV_USER_ZDOTDIR
unset NAV_USER_ZDOTDIR __nav_zdotdir
[[ -r $ZDOTDIR/.zshrc ]] && source $ZDOTDIR/.zshrc
[[ $ZDOTDIR == $HOME ]] && unset ZDOTDIR
__nav_status() { __nav_s=$? }
__nav_prompt() {
    printf '\e]{MARK};NONCE;D;%s;%s\a' "$__nav_s" "$PWD"
    PS1=$'%{\e]{MARK};NONCE;A\a%}%/>%{\e]{MARK};NONCE;B\a%}'
    PS2='' RPS1='' RPROMPT=''
}
precmd_functions=(__nav_status $precmd_functions __nav_prompt)
setopt HIST_IGNORE_SPACE
"#;

/// Variables added to the shell's environment, by name.
pub type Environment = Vec<(String, String)>;

/// `rc` with this shell's nonce and the mark's number filled in.
fn filled(rc: &str, nonce: &str) -> String {
    rc.replace("{MARK}", &MARK.to_string())
        .replace("NONCE", nonce)
}

/// A POSIX shell has no prompt hook, so the mark lives in `PS1` itself, which
/// every shell here expands parameters in.  One that does not reports a
/// status that is not a number and a directory that is not absolute, and
/// both are ignored rather than trusted.
fn sh_rc(nonce: &str) -> String {
    let mark = format!("\x1b]{MARK};{nonce}");
    format!("PS1='{mark};D;$?;$PWD\x07{mark};A\x07$PWD>{mark};B\x07'\nPS2=''\n")
}

/// `name` on `PATH`, as `shutil.which` finds it.
fn which(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    std::env::var_os("PATH")?
        .as_bytes()
        .split(|&byte| byte == b':')
        .map(|directory| Path::new(OsStr::from_bytes(directory)).join(name))
        .find(|path| {
            path.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            })
        })
}

/// The command line and extra environment that start `shell` with the hook.
///
/// The rc files are written into `directory`.  bash and zsh are integrated in
/// their own terms; anything else -- fish, tcsh -- has no hook written for
/// it, so bash stands in if it is installed and a POSIX `sh` otherwise.
pub fn shell_argv(
    shell: &str,
    directory: &Path,
    nonce: &str,
) -> std::io::Result<(Vec<String>, Environment)> {
    let file_name = |shell: &str| {
        Path::new(shell)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let mut shell = shell.to_string();
    let mut name = file_name(&shell);
    if !["bash", "zsh", "sh", "dash"].contains(&name.as_str()) {
        shell = which("bash")
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/bin/sh".to_string());
        name = file_name(&shell);
    }
    if name == "bash" {
        let rc = directory.join("bashrc");
        std::fs::write(&rc, filled(BASH_RC, nonce))?;
        let rc = rc.to_string_lossy().into_owned();
        return Ok((
            vec![shell, "--rcfile".to_string(), rc, "-i".to_string()],
            vec![],
        ));
    }
    if name == "zsh" {
        std::fs::write(directory.join(".zshenv"), ZSH_ENV)?;
        std::fs::write(directory.join(".zshrc"), filled(ZSH_RC, nonce))?;
        let mut environment = vec![(
            "ZDOTDIR".to_string(),
            directory.to_string_lossy().into_owned(),
        )];
        if let Ok(user) = std::env::var("ZDOTDIR") {
            environment.push(("NAV_USER_ZDOTDIR".to_string(), user));
        }
        return Ok((vec![shell, "-i".to_string()], environment));
    }
    let rc = directory.join("shrc");
    std::fs::write(&rc, sh_rc(nonce))?;
    Ok((
        vec![shell, "-i".to_string()],
        vec![("ENV".to_string(), rc.to_string_lossy().into_owned())],
    ))
}

/// `text` quoted for a POSIX shell, as `shlex.quote` quotes it.
pub fn shell_quote(text: &str) -> String {
    if text.is_empty() {
        return "''".to_string();
    }
    let safe = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c);
    if text.chars().all(safe) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\"'\"'"))
}

/// Sixteen hex digits from the kernel's random source: `secrets.token_hex(8)`.
fn nonce() -> String {
    use std::io::Read;

    let mut bytes = [0u8; 8];
    let read = std::fs::File::open("/dev/urandom").and_then(|mut file| file.read_exact(&mut bytes));
    if read.is_err() {
        // No random source: the time and the process id, which still differ
        // between two shells and are still not printed by anybody.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos() as u64)
            .unwrap_or_default();
        bytes = (now ^ (u64::from(std::process::id()) << 32)).to_le_bytes();
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A mark found in the output: where it lies, its kind and its data.
#[derive(Debug, PartialEq, Eq)]
struct Mark {
    start: usize,
    end: usize,
    kind: u8,
    data: Option<Vec<u8>>,
}

/// Every mark carrying `nonce` in `data`, left to right: Python's
/// `\x1b\]6973;<nonce>;([ABD])(?:;([^\x07\x1b]*))?(?:\x07|\x1b\\)`, matched
/// by hand.
fn marks(data: &[u8], nonce: &str) -> Vec<Mark> {
    let prefix = format!("\x1b]{MARK};{nonce};").into_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at + prefix.len() <= data.len() {
        if !data[at..].starts_with(&prefix) {
            at += 1;
            continue;
        }
        match mark_at(data, at, prefix.len()) {
            Some(mark) => {
                at = mark.end;
                found.push(mark);
            }
            None => at += 1,
        }
    }
    found
}

fn mark_at(data: &[u8], start: usize, prefix: usize) -> Option<Mark> {
    let mut at = start + prefix;
    let kind = *data.get(at).filter(|kind| b"ABD".contains(kind))?;
    at += 1;
    let mut payload = None;
    if data.get(at) == Some(&b';') {
        let from = at + 1;
        let mut to = from;
        while to < data.len() && data[to] != 0x07 && data[to] != 0x1b {
            to += 1;
        }
        payload = Some(data[from..to].to_vec());
        at = to;
    }
    let end = match (data.get(at), data.get(at + 1)) {
        (Some(0x07), _) => at + 1,
        (Some(0x1b), Some(b'\\')) => at + 2,
        _ => return None,
    };
    Some(Mark {
        start,
        end,
        kind,
        data: payload,
    })
}

fn rfind(data: &[u8], needle: &[u8]) -> Option<usize> {
    (0..=data.len().checked_sub(needle.len())?)
        .rev()
        .find(|&at| data[at..].starts_with(needle))
}

fn contains(data: &[u8], needle: &[u8]) -> bool {
    rfind(data, needle).is_some()
}

/// The user's shell on a pty, driven by the command line.
///
/// `screen` is the console's; everything the shell prints goes there except
/// the marks and the prompt.
pub struct Subshell {
    pub screen: Rc<RefCell<ConsoleScreen>>,
    /// The shell to start: `$SHELL`, else `/bin/sh`, unless a caller says.
    pub shell: String,
    /// The shell's pty process, or `None` while no shell is running.  Shared,
    /// so the console's size effect can reach it without the widget.
    pub process: Rc<RefCell<Option<PtyProcess>>>,
    /// Where the shell last said it was, or `None` before its first prompt.
    pub cwd: Option<PathBuf>,
    /// The status of the last command, as the shell reported it.
    pub status: i32,
    /// A command the command line sent is running.  Reactive, so what asks
    /// it -- the key bar's enablement, the caret -- follows it.
    pub busy: Reactive<bool>,
    nonce: String,
    directory: Option<PathBuf>,
    /// Bytes that may be the start of a mark, kept for the next read.
    tail: Vec<u8>,
    /// Inside the prompt, between the A and B marks.
    in_prompt: bool,
    /// The last prompt the shell printed, held back from the screen.
    prompt: Vec<u8>,
    /// The shell is at its prompt, reading.
    ready: bool,
    /// Swallow everything until the next D mark: a silent `cd` is running.
    silent: bool,
    /// What to send once the shell is ready: `(text, silent)`.
    queue: VecDeque<(String, bool)>,
    paste: bool,
    /// A prompt ended with bracketed paste off: the next command waits for
    /// it to come on, or for [`LINE_EDITOR_WAIT`] of quiet (see there).
    is_waiting: bool,
    /// Which wait the last timer was started for: an older one's quiet is
    /// not quiet any more.
    wait: u64,
    /// The started shell's connection, for the wait's timer.
    connection: Option<Connection>,
}

impl Subshell {
    pub fn new(screen: Rc<RefCell<ConsoleScreen>>) -> Subshell {
        Subshell {
            screen,
            shell: std::env::var("SHELL")
                .ok()
                .filter(|shell| !shell.is_empty())
                .unwrap_or_else(|| "/bin/sh".to_string()),
            process: Rc::new(RefCell::new(None)),
            cwd: None,
            status: 0,
            busy: Reactive::new(false).named("Subshell.busy"),
            nonce: String::new(),
            directory: None,
            tail: Vec::new(),
            in_prompt: false,
            prompt: Vec::new(),
            ready: false,
            silent: false,
            queue: VecDeque::new(),
            paste: false,
            is_waiting: false,
            wait: 0,
            connection: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.process
            .borrow()
            .as_ref()
            .is_some_and(PtyProcess::is_running)
    }

    /// Listen for marks carrying `nonce`, without starting anything: what a
    /// test feeds by hand.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn listen(&mut self, nonce: &str) {
        self.nonce = nonce.to_string();
    }

    // -- the process --------------------------------------------------------

    /// Start the shell if it is not running already.  `connection` is how its
    /// output reaches the loop; with none (no application, or a test's quiet
    /// console) nothing starts.
    pub fn start(
        &mut self,
        cwd: Option<&Path>,
        columns: u16,
        lines: u16,
        connection: Option<&Connection>,
    ) {
        if self.is_running() {
            return;
        }
        let Some(connection) = connection else {
            return;
        };
        self.cleanup();
        self.nonce = nonce();
        let directory = std::env::temp_dir().join(format!("navigator-shell-{}", self.nonce));
        let made = {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&directory)
        };
        if made.is_err() {
            return;
        }
        self.directory = Some(directory.clone());
        let Ok((argv, extra)) = shell_argv(&self.shell, &directory, &self.nonce) else {
            self.cleanup();
            return;
        };
        let mut environment: Vec<(String, String)> = std::env::vars()
            .filter(|(name, _)| !extra.iter().any(|(added, _)| added == name))
            .collect();
        environment.extend(extra);
        self.tail.clear();
        self.prompt.clear();
        self.in_prompt = false;
        self.ready = false;
        self.silent = false;
        self.paste = false;
        self.is_waiting = false;
        self.connection = Some(connection.clone());
        self.busy.set(false);
        let (on_output, on_exit) = (connection.on_output.clone(), connection.on_exit.clone());
        let mut process = PtyProcess::new(&argv)
            .with_environment(environment)
            .with_size(columns, lines)
            .on_output(move |context, data| on_output(context, data))
            .on_exit(move |context, status| on_exit(context, status));
        if let Some(cwd) = cwd {
            process = process.with_cwd(cwd);
        }
        match process.start(&connection.waker) {
            Ok(()) => *self.process.borrow_mut() = Some(process),
            Err(_) => self.cleanup(),
        }
    }

    pub fn stop(&mut self) {
        if let Some(mut process) = self.process.borrow_mut().take() {
            process.terminate();
            process.close();
        }
        self.queue.clear();
        self.busy.set(false);
        self.cleanup();
    }

    fn cleanup(&mut self) {
        if let Some(directory) = self.directory.take() {
            let _ = std::fs::remove_dir_all(directory);
        }
    }

    /// Type `data` at whatever is running -- a key while a command runs.
    pub fn write(&self, data: &[u8]) {
        if let Some(process) = self.process.borrow().as_ref() {
            process.write(data);
        }
    }

    /// Paste `text` at whatever is running, bracketed if it asked for that.
    pub fn paste(&self, text: &str) {
        let mut data = text.as_bytes().to_vec();
        if self.paste {
            data = [b"\x1b[200~".as_slice(), &data, b"\x1b[201~"].concat();
        }
        self.write(&data);
    }

    // -- commands -----------------------------------------------------------

    /// Run `command` in `cwd`, starting the shell if it has to be.
    ///
    /// Sent at once if the shell is at its prompt, and queued until it is
    /// otherwise -- which is every time on the first command, while the rc
    /// files are still loading.  A shell that cannot be started finishes the
    /// command at once, with 127.
    pub fn run(
        &mut self,
        command: &str,
        cwd: Option<&Path>,
        connection: Option<&Connection>,
    ) -> Report {
        if !self.is_running() {
            // Started where the command is to run, so no cd is needed first.
            let (columns, lines) = {
                let screen = self.screen.borrow();
                (screen.columns(), screen.lines())
            };
            self.start(cwd, clamp_u16(columns), clamp_u16(lines), connection);
            if !self.is_running() {
                return Report {
                    fed: false,
                    finished: Some(CommandFinished {
                        status: 127,
                        cwd: self.cwd.clone(),
                    }),
                };
            }
        } else if let Some(cwd) = cwd
            && Some(cwd) != self.cwd.as_deref()
        {
            let quoted = shell_quote(&cwd.to_string_lossy());
            self.queue.push_back((format!(" cd -- {quoted}"), true));
        }
        self.queue.push_back((command.to_string(), false));
        self.busy.set(true);
        self.send_next()
    }

    /// The timer for wait number `wait` ran out: if the shell has said
    /// nothing since, its line editor has had its chance.
    pub fn on_quiet(&mut self, wait: u64) -> Report {
        if wait != self.wait {
            return Report::default();
        }
        self.flush()
    }

    /// Stop waiting for the line editor and send what waits.
    fn flush(&mut self) -> Report {
        if !self.is_waiting {
            return Report::default();
        }
        self.is_waiting = false;
        self.send_next()
    }

    fn send_next(&mut self) -> Report {
        let mut report = Report::default();
        if !self.ready || self.is_waiting || self.process.borrow().is_none() {
            return report;
        }
        let Some((text, silent)) = self.queue.pop_front() else {
            return report;
        };
        self.ready = false;
        self.silent = silent;
        if !silent {
            // The prompt the shell printed and we kept back, so the command
            // it is about to echo lands after it, as it would have typed.
            let prompt = std::mem::take(&mut self.prompt);
            report.fed |= self.feed(&prompt);
            self.prompt = prompt;
        }
        let mut data = text.into_bytes();
        if self.paste && !silent {
            // A tab is a completion request and a newline an Enter to a line
            // editor; pasted, the line is taken as written.
            data = [b"\x1b[200~".as_slice(), &data, b"\x1b[201~"].concat();
        }
        data.push(b'\r');
        self.write(&data);
        report
    }

    // -- output -------------------------------------------------------------

    /// What the shell wrote: marks acted on, the prompt kept back, the rest
    /// fed to the screen.
    pub fn on_output(&mut self, data: &[u8]) -> Report {
        if contains(data, PASTE_ON) || contains(data, PASTE_OFF) {
            let on = rfind(data, PASTE_ON).map_or(-1, |at| at as isize);
            let off = rfind(data, PASTE_OFF).map_or(-1, |at| at as isize);
            self.paste = on > off;
        }
        // Waiting for the line editor: it has turned bracketed paste on, or
        // it is still talking and the quiet starts again.
        let mut report = Report::default();
        if self.is_waiting {
            if self.paste {
                report = self.flush();
            } else {
                self.start_timer();
            }
        }
        let mut data = [std::mem::take(&mut self.tail).as_slice(), data].concat();
        // A mark cut off by the end of the read is kept for the next one.
        if !self.nonce.is_empty()
            && let Some(cut) = rfind(&data, b"\x1b]")
        {
            let rest = &data[cut..];
            if !rest.contains(&0x07) && !contains(rest, b"\x1b\\") && rest.len() < 4096 {
                self.tail = rest.to_vec();
                data.truncate(cut);
            }
        }
        let mut position = 0;
        if !self.nonce.is_empty() {
            for mark in marks(&data, &self.nonce) {
                report.fed |= self.text(&data[position..mark.start]);
                position = mark.end;
                let step = self.mark(mark.kind, mark.data.as_deref());
                report.fed |= step.fed;
                if step.finished.is_some() {
                    report.finished = step.finished;
                }
            }
        }
        report.fed |= self.text(&data[position..]);
        report
    }

    fn text(&mut self, data: &[u8]) -> bool {
        if data.is_empty() {
            return false;
        }
        if self.in_prompt {
            self.prompt.extend_from_slice(data);
            false
        } else if !self.silent {
            self.feed(data)
        } else {
            false
        }
    }

    fn feed(&self, data: &[u8]) -> bool {
        if data.is_empty() {
            return false;
        }
        let answers = {
            let mut screen = self.screen.borrow_mut();
            screen.feed(data);
            screen.take_answers()
        };
        // What the program asked the terminal -- where the cursor is, what
        // the terminal is -- is answered by the screen, back down the pty.
        if !answers.is_empty() {
            self.write(&answers);
        }
        true
    }

    fn mark(&mut self, kind: u8, data: Option<&[u8]>) -> Report {
        match kind {
            b'D' => {
                let data = data.unwrap_or_default();
                let (status, cwd) = match data.iter().position(|&byte| byte == b';') {
                    Some(at) => (&data[..at], &data[at + 1..]),
                    None => (data, &[][..]),
                };
                self.status = std::str::from_utf8(status)
                    .ok()
                    .and_then(|status| status.trim().parse().ok())
                    .unwrap_or(0);
                let path = (!cwd.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(cwd)));
                if let Some(path) = path.filter(|path| path.is_absolute()) {
                    self.cwd = Some(path);
                }
                if self.silent {
                    self.silent = false;
                } else if self.busy.get_untracked() && self.queue.is_empty() {
                    self.busy.set(false);
                    return Report {
                        fed: false,
                        finished: Some(CommandFinished {
                            status: self.status,
                            cwd: self.cwd.clone(),
                        }),
                    };
                }
                Report::default()
            }
            b'A' => {
                self.in_prompt = true;
                self.prompt.clear();
                Report::default()
            }
            _ => {
                self.in_prompt = false;
                self.ready = true;
                if !self.paste && !self.queue.is_empty() {
                    self.wait_for_line_editor();
                }
                self.send_next()
            }
        }
    }

    fn wait_for_line_editor(&mut self) {
        if self.connection.is_some() {
            self.is_waiting = true;
            self.start_timer();
        }
    }

    fn start_timer(&mut self) {
        let Some(connection) = self.connection.clone() else {
            return;
        };
        self.wait += 1;
        let wait = self.wait;
        std::thread::spawn(move || {
            std::thread::sleep(LINE_EDITOR_WAIT);
            let on_quiet = connection.on_quiet.clone();
            connection
                .waker
                .call(move |context| on_quiet(context, wait));
        });
    }

    /// The shell itself went: the next command starts another.  A command it
    /// was running is finished by the exit, with the wait status.
    pub fn on_exit(&mut self, status: i32) -> Report {
        // Only the shell that finished: a newer one may have been started
        // while its exit was on its way here.
        let mut process = self.process.borrow_mut();
        if process.as_ref().is_some_and(PtyProcess::is_running) {
            return Report::default();
        }
        *process = None;
        drop(process);
        self.ready = false;
        self.is_waiting = false;
        self.connection = None;
        self.queue.clear();
        self.cleanup();
        let was_busy = self.busy.get_untracked();
        self.busy.set(false);
        Report {
            fed: false,
            finished: was_busy.then(|| CommandFinished {
                status,
                cwd: self.cwd.clone(),
            }),
        }
    }
}

/// The shell goes with its owner, and so do the rc files.  Not [`Subshell::stop`],
/// which writes `busy`: a drop may come after the thread's reactive state has.
impl Drop for Subshell {
    fn drop(&mut self) {
        if let Some(mut process) = self.process.borrow_mut().take() {
            process.terminate();
            process.close();
        }
        self.cleanup();
    }
}

fn clamp_u16(value: i32) -> u16 {
    value.clamp(1, i32::from(u16::MAX)) as u16
}

#[cfg(test)]
mod tests {
    //! Python's `test_subshell.py`.  Like navkit's process tests these fork:
    //! the integration is a conversation with a real shell's prompt hook, and
    //! nothing short of one says whether the rc file it is handed says what it
    //! means.  Each shell that is installed is exercised; one that is not is
    //! passed over rather than faked.

    use super::*;
    use std::cell::RefCell as Cell_;
    use std::time::Duration;

    use navkit::Application;
    use navkit::testing::{FakeTerminal, NoHooks};

    const SHELLS: [&str; 3] = ["bash", "zsh", "sh"];

    fn text(screen: &ConsoleScreen) -> Vec<String> {
        screen
            .display()
            .into_iter()
            .map(|line| line.trim_end().to_string())
            .filter(|line| !line.trim().is_empty())
            .collect()
    }

    /// A finished command: its status and directory.
    type Finished = (i32, Option<PathBuf>);

    /// The running session: the handlers reach it here, since they are handed
    /// only the application's context.
    struct Session {
        subshell: Subshell,
        connection: Option<Connection>,
        commands: VecDeque<(String, Option<PathBuf>)>,
        finished: Vec<Finished>,
    }

    thread_local! {
        static SESSION: Cell_<Option<Session>> = const { Cell_::new(None) };
    }

    /// Act on `report`: record a finished command and send the next, or stop.
    fn advance(context: &mut AppContext, report: Report) {
        let Some(finished) = report.finished else {
            return;
        };
        let more = SESSION.with_borrow_mut(|session| {
            let session = session.as_mut().unwrap();
            session.finished.push((finished.status, finished.cwd));
            next(session)
        });
        if !more {
            context.exit();
        }
    }

    /// Send the next command; false when there is none.
    fn next(session: &mut Session) -> bool {
        let Some((command, cwd)) = session.commands.pop_front() else {
            return false;
        };
        let report = session
            .subshell
            .run(&command, cwd.as_deref(), session.connection.as_ref());
        // A start that failed finishes at once; nothing else does.
        assert!(report.finished.is_none(), "{report:?}");
        true
    }

    /// Run `commands` one after another in `shell`; the screen's text, what
    /// finished, and whether the shell is still running.
    fn session(shell: &str, commands: &[(&str, &Path)]) -> (Vec<String>, Vec<Finished>, bool) {
        let mut app = Application::new(NoHooks).with_terminal(FakeTerminal::new(80, 24));
        let connection = Connection {
            waker: app.waker(),
            on_output: Arc::new(|context, data: Vec<u8>| {
                let report = SESSION
                    .with_borrow_mut(|session| session.as_mut().unwrap().subshell.on_output(&data));
                advance(context, report);
            }),
            on_exit: Arc::new(|context, status| {
                let report = SESSION
                    .with_borrow_mut(|session| session.as_mut().unwrap().subshell.on_exit(status));
                advance(context, report);
            }),
            on_quiet: Arc::new(|context, wait| {
                let report = SESSION
                    .with_borrow_mut(|session| session.as_mut().unwrap().subshell.on_quiet(wait));
                advance(context, report);
            }),
        };
        let mut subshell = Subshell::new(Rc::new(RefCell::new(ConsoleScreen::new(80, 24))));
        subshell.shell = which(shell).unwrap().to_string_lossy().into_owned();
        SESSION.set(Some(Session {
            subshell,
            connection: Some(connection),
            commands: commands
                .iter()
                .map(|(command, cwd)| (command.to_string(), Some(cwd.to_path_buf())))
                .collect(),
            finished: Vec::new(),
        }));
        app.waker().call(|_| {
            SESSION.with_borrow_mut(|session| next(session.as_mut().unwrap()));
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(20), app.run_async()).await
            })
            .expect("the shell never finished")
            .unwrap();
        let mut session = SESSION.take().unwrap();
        let running = session.subshell.is_running();
        session.subshell.stop();
        let screen = text(&session.subshell.screen.borrow());
        (screen, session.finished, running)
    }

    fn installed() -> Vec<&'static str> {
        SHELLS
            .into_iter()
            .filter(|name| which(name).is_some())
            .collect()
    }

    fn directory() -> PathBuf {
        let directory = std::env::temp_dir().join(format!("navigator-subshell-test-{}", nonce()));
        std::fs::create_dir(&directory).unwrap();
        directory.canonicalize().unwrap()
    }

    #[test]
    fn a_command_finishes_with_its_status_and_directory() {
        for shell in installed() {
            let root = directory();
            let (screen, finished, _) = session(shell, &[("echo hi; false", &root)]);
            assert_eq!(finished, [(1, Some(root.clone()))], "{shell}");
            // The prompt the shell printed and was held back, then its echo,
            // then the output -- DOS Navigator's `DosWrite(ActiveDir + '>' + S)`.
            assert_eq!(
                screen,
                [
                    format!("{}>echo hi; false", root.display()),
                    "hi".to_string()
                ],
                "{shell}"
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn a_cd_on_the_command_line_is_reported() {
        for shell in installed() {
            let root = directory();
            std::fs::create_dir(root.join("sub")).unwrap();
            let (_, finished, _) = session(shell, &[("cd sub", &root)]);
            assert_eq!(finished, [(0, Some(root.join("sub")))], "{shell}");
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn the_panel_s_directory_reaches_the_shell_silently() {
        for shell in installed() {
            let root = directory();
            let (a, b) = (root.join("a"), root.join("b"));
            std::fs::create_dir(&a).unwrap();
            std::fs::create_dir(&b).unwrap();
            // A different directory: a silent cd first.
            let (screen, finished, _) = session(shell, &[("pwd", &a), ("pwd", &b)]);
            let places: Vec<_> = finished.into_iter().map(|(_, cwd)| cwd).collect();
            assert_eq!(places, [Some(a.clone()), Some(b.clone())], "{shell}");
            // Nothing of the cd is on the screen: not its echo, not a second
            // prompt.
            assert_eq!(
                screen,
                [
                    format!("{}>pwd", a.display()),
                    a.display().to_string(),
                    format!("{}>pwd", b.display()),
                    b.display().to_string(),
                ],
                "{shell}"
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn a_line_with_a_tab_in_it_is_not_completed() {
        for shell in installed() {
            let root = directory();
            let (screen, finished, _) = session(shell, &[("printf '%s|' a\tb", &root)]);
            assert_eq!(finished[0].0, 0, "{shell}");
            assert!(
                screen.last().unwrap().contains("a|b|"),
                "{shell}: {screen:?}"
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    /// No prompt comes back, so the command is finished by the exit instead,
    /// with the wait status -- and the next command starts another shell.
    #[test]
    fn a_shell_that_exits_finishes_the_command() {
        let root = directory();
        let (_, finished, running) = session("sh", &[("exit 3", &root)]);
        assert_eq!(finished, [(3 << 8, Some(root.clone()))]);
        assert!(!running);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A subshell that never forks, listening for marks with the nonce `n`.
    fn detached() -> Subshell {
        let mut subshell = Subshell::new(Rc::new(RefCell::new(ConsoleScreen::new(40, 5))));
        subshell.listen("n");
        subshell.busy.set(true);
        subshell
    }

    #[test]
    fn a_mark_split_across_two_reads_is_still_a_mark() {
        let mut subshell = detached();
        let mark = format!("\x1b]{MARK};n;D;0;/tmp\x07").into_bytes();
        let first = subshell.on_output(&[b"out\r\n".as_slice(), &mark[..9]].concat());
        assert_eq!(first.finished, None);
        let second = subshell.on_output(&mark[9..]);
        assert_eq!(
            second.finished,
            Some(CommandFinished {
                status: 0,
                cwd: Some(PathBuf::from("/tmp"))
            })
        );
        assert_eq!(text(&subshell.screen.borrow()), ["out"]);
    }

    #[test]
    fn a_mark_with_the_wrong_nonce_is_only_output() {
        let mut subshell = detached();
        let report = subshell.on_output(format!("\x1b]{MARK};forged;D;0;/tmp\x07").as_bytes());
        assert_eq!(report.finished, None);
        assert!(subshell.busy.get_untracked());
    }

    #[test]
    fn a_mark_is_found_with_either_terminator() {
        let data = b"a\x1b]6973;n;D;0;/tmp\x07b\x1b]6973;n;B\x1b\\c";
        let found = marks(data, "n");
        assert_eq!(found.len(), 2);
        assert_eq!(
            (found[0].kind, found[0].data.as_deref()),
            (b'D', Some(&b"0;/tmp"[..]))
        );
        assert_eq!((found[1].kind, found[1].data.as_deref()), (b'B', None));
        assert_eq!(&data[found[0].end..found[1].start], b"b");
    }

    #[test]
    fn a_mark_with_another_nonce_or_kind_is_none() {
        assert!(marks(b"\x1b]6973;m;D;0;/\x07", "n").is_empty());
        assert!(marks(b"\x1b]6973;n;Q\x07", "n").is_empty());
        assert!(marks(b"\x1b]6973;n;A;x", "n").is_empty());
    }

    #[test]
    fn quoting_is_shlex_s() {
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("/tmp/a-b_c.d"), "/tmp/a-b_c.d");
        assert_eq!(shell_quote("it's here"), "'it'\"'\"'s here'");
    }

    #[test]
    fn a_nonce_is_sixteen_hex_digits() {
        let made = nonce();
        assert_eq!(made.len(), 16);
        assert!(made.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
