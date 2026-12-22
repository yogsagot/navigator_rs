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
    /// The shell printed a prompt: its bytes, held back as they are, and the
    /// directory it was printed in.  Python's `on_prompt` callback.
    pub prompt: Option<(Vec<u8>, Option<PathBuf>)>,
}

impl Report {
    /// This report and `later` together: a later finish or prompt wins.
    pub fn merge(&mut self, later: Report) {
        self.fed |= later.fed;
        if later.finished.is_some() {
            self.finished = later.finished;
        }
        if later.prompt.is_some() {
            self.prompt = later.prompt;
        }
    }
}

/// A handler the pty reaches the loop with.
pub type Handler<T> = Arc<dyn Fn(&mut AppContext, T) + Send + Sync>;

/// How a started shell's output and exit get back to whoever owns it.
#[derive(Clone)]
pub struct Connection {
    pub waker: Waker,
    pub on_output: Handler<Vec<u8>>,
    pub on_exit: Handler<i32>,
}

/// bash: its own rc files, then a `PROMPT_COMMAND` hook.  `NONCE` and `{MARK}`
/// are filled in by [`filled`].
const BASH_RC: &str = r#"[ -r /etc/bash.bashrc ] && . /etc/bash.bashrc
[ -r ~/.bashrc ] && . ~/.bashrc
__nav_prompt() {
    local p=${PWD//\\/\\\\}
    p=${p//\$/\\\$}
    p=${p//\`/\\\`}
    printf '\033]{MARK};NONCE;D;%s;%s\007' "$__nav_status" "$PWD"
    # The user's own prompt, bracketed rather than replaced: whatever set it
    # -- the rc, or a prompt command that rebuilds it every time -- left
    # something other than what we set last, and that is the one to keep.
    [[ $PS1 != "$__nav_wrapped" ]] && __nav_ps1=$PS1
    local own=${__nav_ps1:-$p>}
    __nav_wrapped="\[\033]{MARK};NONCE;A\007\]$own\[\033]{MARK};NONCE;B\007\]"
    PS1=$__nav_wrapped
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
    [[ $PS1 != "$__nav_wrapped" ]] && __nav_ps1=$PS1
    __nav_wrapped=$'%{\e]{MARK};NONCE;A\a%}'"${__nav_ps1:-%/>}"$'%{\e]{MARK};NONCE;B\a%}'
    PS1=$__nav_wrapped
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
/// `user_zdotdir` is the user's own `$ZDOTDIR`, which zsh is pointed away
/// from and then back to.
pub fn shell_argv(
    shell: &str,
    directory: &Path,
    nonce: &str,
    user_zdotdir: Option<String>,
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
        if let Some(user) = user_zdotdir {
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
    /// The line editor is zsh's, which reads a bracketed paste whenever.
    is_zle: bool,
    /// Where [`Subshell::sync`] last asked the shell to be, until it is sent.
    wanted: Option<PathBuf>,
    /// Variables set (`Some`) or removed (`None`) in the shell's environment
    /// on top of Navigator's own -- what a test gives a `HOME` of its own
    /// with, where Python's monkeypatches the process's.
    pub environment: Vec<(String, Option<String>)>,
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
            is_zle: false,
            wanted: None,
            environment: Vec::new(),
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
        let user_zdotdir = match self.environment.iter().find(|(name, _)| name == "ZDOTDIR") {
            Some((_, value)) => value.clone(),
            None => std::env::var("ZDOTDIR").ok(),
        };
        let Ok((argv, extra)) = shell_argv(&self.shell, &directory, &self.nonce, user_zdotdir)
        else {
            self.cleanup();
            return;
        };
        self.is_zle = Path::new(&argv[0]).file_name() == Some(OsStr::new("zsh"));
        let changed = |name: &str| {
            extra.iter().any(|(added, _)| added == name)
                || self.environment.iter().any(|(set, _)| set == name)
        };
        let mut environment: Vec<(String, String)> = std::env::vars()
            .filter(|(name, _)| !changed(name))
            .collect();
        environment.extend(
            self.environment
                .iter()
                .filter(|(name, _)| !extra.iter().any(|(added, _)| added == name))
                .filter_map(|(name, value)| Some((name.clone(), value.clone()?))),
        );
        environment.extend(extra);
        self.tail.clear();
        self.prompt.clear();
        self.in_prompt = false;
        self.ready = false;
        self.silent = false;
        self.paste = false;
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
                    finished: Some(CommandFinished {
                        status: 127,
                        cwd: self.cwd.clone(),
                    }),
                    ..Report::default()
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

    /// Send the shell to `cwd` silently, so its next prompt is printed there.
    ///
    /// At once if it is idle, and otherwise at its next prompt: a running
    /// command owns the shell, and one that has not started yet has no
    /// prompt to print.  The prompt that follows is what [`Report::prompt`]
    /// carries.
    pub fn sync(&mut self, cwd: &Path) -> Report {
        self.wanted = Some(cwd.to_path_buf());
        self.follow()
    }

    fn follow(&mut self) -> Report {
        if self.wanted.is_none()
            || !self.is_running()
            || self.busy.get_untracked()
            || !self.queue.is_empty()
        {
            return Report::default();
        }
        // Asked for once: a directory the cd cannot reach would otherwise be
        // asked for again at every prompt the failed cd prints.
        let Some(wanted) = self.wanted.take() else {
            return Report::default();
        };
        if Some(wanted.as_path()) == self.cwd.as_deref() {
            return Report::default();
        }
        let quoted = shell_quote(&wanted.to_string_lossy());
        self.queue.push_back((format!(" cd -- {quoted}"), true));
        self.send_next()
    }

    fn send_next(&mut self) -> Report {
        let mut report = Report::default();
        if !self.ready || self.process.borrow().is_none() {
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
        // zsh turns bracketed paste on in a write of its own *after* the
        // prompt, so at the B mark it has usually not been seen yet -- and a
        // command sent unbracketed then has its tabs taken for completion.
        // ZLE binds the paste sequence whether or not it has announced it, so
        // a line for zsh is always bracketed.  bash announces it before the
        // prompt, and is taken at its word.
        if (self.paste || self.is_zle) && !silent {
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
        let mut report = Report::default();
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
                report.merge(step);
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
                        finished: Some(CommandFinished {
                            status: self.status,
                            cwd: self.cwd.clone(),
                        }),
                        ..Report::default()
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
                let mut report = Report {
                    prompt: Some((self.prompt.clone(), self.cwd.clone())),
                    ..Report::default()
                };
                report.merge(self.send_next());
                report.merge(self.follow());
                report
            }
        }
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
        self.queue.clear();
        self.cleanup();
        let was_busy = self.busy.get_untracked();
        self.busy.set(false);
        Report {
            finished: was_busy.then(|| CommandFinished {
                status,
                cwd: self.cwd.clone(),
            }),
            ..Report::default()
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

    use crate::widgets::console::console::prompt_cells;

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

    /// A prompt the shell printed: its bytes and directory.
    type Prompt = (Vec<u8>, Option<PathBuf>);

    /// The running session: the handlers reach it here, since they are handed
    /// only the application's context.
    struct Session {
        subshell: Subshell,
        connection: Option<Connection>,
        commands: VecDeque<(String, Option<PathBuf>)>,
        finished: Vec<Finished>,
        prompts: Vec<Prompt>,
        /// Stop at the first prompt printed here, rather than after the last
        /// command.
        until: Option<PathBuf>,
        /// Whether the shell was still running when the session ended.
        running: bool,
    }

    thread_local! {
        static SESSION: Cell_<Option<Session>> = const { Cell_::new(None) };
    }

    /// Act on `report`: record a prompt, and a finished command, then send
    /// the next command or stop.
    fn advance(context: &mut AppContext, report: Report) {
        let stop = SESSION.with_borrow_mut(|session| {
            let session = session.as_mut().unwrap();
            if let Some(prompt) = report.prompt {
                let arrived = session.until.is_some() && prompt.1 == session.until;
                session.prompts.push(prompt);
                if arrived {
                    return true;
                }
            }
            let Some(finished) = report.finished else {
                return false;
            };
            session.finished.push((finished.status, finished.cwd));
            !next(session)
        });
        if stop {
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

    /// A home of our own, whose rc files set the prompt DOS Navigator drew.
    ///
    /// The hook keeps whatever prompt the user's rc sets, so without this
    /// every expectation below would be the prompt of whoever runs the suite.
    fn home(bash: &str, zsh: &str) -> tempfile::TempDir {
        let home = tempfile::TempDir::new().unwrap();
        // Debian's /etc/bash.bashrc prints a sudo hint to a home without it.
        std::fs::write(home.path().join(".sudo_as_admin_successful"), "").unwrap();
        std::fs::write(home.path().join(".bashrc"), format!("{bash}\n")).unwrap();
        std::fs::write(home.path().join(".zshrc"), format!("{zsh}\n")).unwrap();
        home
    }

    fn plain_home() -> tempfile::TempDir {
        home("PS1='$PWD>'", "PS1='%/>'")
    }

    /// `shell` in `home`, driven by `prepare` -- which queues commands, or
    /// starts it -- until it is done; the session once the shell is stopped.
    fn drive(
        shell: &str,
        home: &Path,
        prepare: impl FnOnce(&mut Session) + Send + 'static,
    ) -> Session {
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
        };
        let mut subshell = Subshell::new(Rc::new(RefCell::new(ConsoleScreen::new(80, 24))));
        subshell.shell = which(shell).unwrap().to_string_lossy().into_owned();
        subshell.environment = vec![
            (
                "HOME".to_string(),
                Some(home.to_string_lossy().into_owned()),
            ),
            ("ZDOTDIR".to_string(), None),
        ];
        SESSION.set(Some(Session {
            subshell,
            connection: Some(connection),
            commands: VecDeque::new(),
            finished: Vec::new(),
            prompts: Vec::new(),
            until: None,
            running: false,
        }));
        app.waker().call(move |_| {
            SESSION.with_borrow_mut(|session| prepare(session.as_mut().unwrap()));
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
        session.running = session.subshell.is_running();
        session.subshell.stop();
        session
    }

    /// Run `commands` one after another in `shell`, in `home`; the screen's
    /// text, what finished, whether the shell is still running, and every
    /// prompt it printed.
    fn session_in(
        shell: &str,
        home: &Path,
        commands: &[(&str, &Path)],
    ) -> (Vec<String>, Vec<Finished>, bool, Vec<Prompt>) {
        let commands: VecDeque<_> = commands
            .iter()
            .map(|(command, cwd)| (command.to_string(), Some(cwd.to_path_buf())))
            .collect();
        let session = drive(shell, home, move |session| {
            session.commands = commands;
            next(session);
        });
        let screen = text(&session.subshell.screen.borrow());
        (screen, session.finished, session.running, session.prompts)
    }

    fn session(shell: &str, commands: &[(&str, &Path)]) -> (Vec<String>, Vec<Finished>, bool) {
        let home = plain_home();
        let (screen, finished, running, _) = session_in(shell, home.path(), commands);
        (screen, finished, running)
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

    /// The shells with a hook that brackets the user's own prompt.
    fn hooked() -> Vec<&'static str> {
        installed()
            .into_iter()
            .filter(|&shell| shell != "sh")
            .collect()
    }

    fn shown(data: &[u8]) -> String {
        prompt_cells(data)
            .iter()
            .map(|cell| cell.text.as_str())
            .collect()
    }

    #[test]
    fn the_prompt_is_the_user_s_own() {
        let home = home(r"PS1='[\w] \$ '", "PS1='[%~] %# '");
        for shell in hooked() {
            let root = directory();
            let (screen, _, _, prompts) = session_in(shell, home.path(), &[("echo hi", &root)]);
            let sign = if shell == "bash" { "$" } else { "%" };
            let last = prompts
                .last()
                .unwrap_or_else(|| panic!("{shell}: no prompt"));
            assert_eq!(last.1.as_ref(), Some(&root), "{shell}");
            assert_eq!(
                shown(&last.0),
                format!("[{}] {sign} ", root.display()),
                "{shell}"
            );
            // The same prompt is what the console log shows before the command.
            assert_eq!(
                screen[0],
                format!("[{}] {sign} echo hi", root.display()),
                "{shell}"
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn the_prompt_keeps_its_colours() {
        let home = home(
            r"PS1='\[\e[32m\]ok\[\e[0m\]> '",
            r"PS1=$'%{\e[32m%}ok%{\e[0m%}> '",
        );
        for shell in hooked() {
            let root = directory();
            let (_, _, _, prompts) = session_in(shell, home.path(), &[("true", &root)]);
            let cells = prompt_cells(&prompts.last().unwrap().0);
            let text: String = cells.iter().map(|cell| cell.text.as_str()).collect();
            assert_eq!(text, "ok> ", "{shell}");
            let colours: Vec<_> = cells.iter().map(|cell| cell.style.fg).collect();
            let green = Some(navkit::style::Color::Indexed(2));
            assert_eq!(colours, [green, green, None, None], "{shell}");
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn a_prompt_a_prompt_command_rebuilds_is_followed() {
        if which("bash").is_none() {
            return;
        }
        let home = home(r#"n=0; PROMPT_COMMAND='n=$((n+1)); PS1="p$n> "'"#, "");
        let root = directory();
        let (screen, _, _, prompts) =
            session_in("bash", home.path(), &[("true", &root), ("true", &root)]);
        let shown: Vec<_> = prompts.iter().map(|(data, _)| shown(data)).collect();
        // The prompt after the last command may still be on its way when the
        // session stops: a command finishes at the D mark, before the prompt.
        assert_eq!(shown[..2], ["p1> ", "p2> "]);
        assert_eq!(screen, ["p1> true", "p2> true"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_last_line_of_a_multi_line_prompt_is_the_one_typed_on() {
        let cells = prompt_cells(b"\x1b[34mfirst line\r\nsecond> ");
        let text: String = cells.iter().map(|cell| cell.text.as_str()).collect();
        assert_eq!(text, "second> ");
        // Colour set on the line above is still in force.
        assert_eq!(cells[0].style.fg, Some(navkit::style::Color::Indexed(4)));
    }

    #[test]
    fn sync_moves_an_idle_shell_and_reprompts_there() {
        for shell in installed() {
            let root = directory();
            let b = root.join("b");
            std::fs::create_dir(&b).unwrap();
            let home = plain_home();
            let (wanted, start) = (b.clone(), root.clone());
            let session = drive(shell, home.path(), move |session| {
                session.until = Some(wanted.clone());
                // Asked before the shell is up: it is sent at the first prompt.
                let report = session.subshell.sync(&wanted);
                assert!(report.prompt.is_none());
                let connection = session.connection.clone();
                session
                    .subshell
                    .start(Some(&start), 80, 24, connection.as_ref());
            });
            assert_eq!(
                session.prompts.last().unwrap().1.as_ref(),
                Some(&b),
                "{shell}"
            );
            // The silent cd left no trace.
            let screen = text(&session.subshell.screen.borrow());
            assert!(
                !screen.iter().any(|line| line.contains("cd --")),
                "{shell}: {screen:?}"
            );
            std::fs::remove_dir_all(root).unwrap();
        }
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
