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
//! else, so the owner ([`crate::widgets::shell::console::Console`]) hands them over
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

/// What bash sets only while a `bind -x` binding or a completion function
/// runs -- and exports to whatever is started from there, which is `nav`
/// itself when atuin's search runs it with `enter_accept`.  Inherited by the
/// shell, they tell bash-preexec that every command is a keybinding, so its
/// `preexec` never fires and atuin records nothing.
const LINE_EDITOR_VARIABLES: [&str; 9] = [
    "READLINE_LINE",
    "READLINE_POINT",
    "READLINE_MARK",
    "COMP_LINE",
    "COMP_POINT",
    "COMP_WORDS",
    "COMP_CWORD",
    "COMP_KEY",
    "COMP_TYPE",
];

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

/// The shell's history, newest first, for Up on the idle console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryReady {
    pub entries: Vec<String>,
}

impl CustomEvent for HistoryReady {}

/// What atuin's search handed back: empty if it was cancelled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryChosen {
    pub text: String,
}

impl CustomEvent for HistoryChosen {}

/// The shell answered Tab: `candidates` for `line[start..point]`.
///
/// Raised, like [`CommandFinished`], so it is applied in a batch.  It
/// carries the line and caret it was asked about, and is dropped if the
/// command line has moved on since.  Positions count characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionsReady {
    pub line: String,
    pub point: usize,
    pub start: usize,
    pub candidates: Vec<String>,
}

impl CustomEvent for CompletionsReady {}

/// How a queued line is sent; see [`Subshell`]'s queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Echoed after the held-back prompt, as typed.
    Command,
    /// Nothing shown until the prompt.
    Silent,
    /// A silent `cd` from [`Subshell::sync`]: its prompt ends the catching up.
    Follow,
    /// Nothing shown until the `O` mark: the line that ran it stays hidden,
    /// what it draws does not.
    Reveal,
}

/// What the real terminal shows last, as far as the relay knows
/// ([`Subshell::start_relay`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relayed {
    /// The shell's prompt, nothing after it.
    Prompt,
    /// Keys typed at that prompt.
    Typed,
    Other,
}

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
    /// Answers to [`Subshell::complete`], in the order they were asked.
    pub completions: Vec<CompletionsReady>,
    /// Answers to [`Subshell::history`], in the order they were asked.
    pub histories: Vec<Vec<String>>,
    /// What [`Subshell::search_history`]'s search chose.
    pub chosen: Option<String>,
}

impl Report {
    /// This report and `later` together: a later finish, prompt or choice
    /// wins, and answers are kept in order.
    pub fn merge(&mut self, later: Report) {
        self.fed |= later.fed;
        if later.finished.is_some() {
            self.finished = later.finished;
        }
        if later.prompt.is_some() {
            self.prompt = later.prompt;
        }
        self.completions.extend(later.completions);
        self.histories.extend(later.histories);
        if later.chosen.is_some() {
            self.chosen = later.chosen;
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
/// are filled in by [`filled`].  `__nav_keys` says, once, whether the user's
/// Up and Ctrl+R are atuin's, from `bind -X`: bash 5.3 prints a binding
/// `"\e[A" "command"`, without the colon earlier ones put after the key, so
/// the colon form is rewritten into it first (Python's `dae43e3f3`).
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
    PROMPT_COMMAND=('__nav_status=$?;__nav_forget' "${PROMPT_COMMAND[@]}" __nav_prompt)
else
    # bash-preexec installs itself from the first prompt, and anything run
    # after its installer in that prompt takes preexec's place, so the first
    # command would never reach preexec -- or atuin.  It is kept last.
    __nav_bp=
    if [[ -n ${__bp_install_string-} && $PROMPT_COMMAND == *"$__bp_install_string"* ]]; then
        __nav_bp=$__bp_install_string
        PROMPT_COMMAND=${PROMPT_COMMAND//"$__bp_install_string"/}
        PROMPT_COMMAND=${PROMPT_COMMAND%$'\n'}
    fi
    PROMPT_COMMAND="__nav_status=\$?;__nav_forget;${PROMPT_COMMAND:+$PROMPT_COMMAND;}__nav_prompt${__nav_bp:+$'\n'$__nav_bp}"
    unset __nav_bp
fi
HISTCONTROL="ignorespace${HISTCONTROL:+:$HISTCONTROL}"

__nav_complete() {
    local line point left cur cmd spec func
    line=$(printf '%s' "$1" | base64 -d 2>/dev/null) point=$2
    left=${line:0:point}
    local -a words reply=()
    read -ra words <<< "$left"
    [[ -z $left || $left =~ [[:space:]]$ ]] && words+=("")
    local cword=$(( ${#words[@]} - 1 ))
    cur=${words[cword]}
    if (( cword == 0 )) && [[ $cur != */* ]]; then
        mapfile -t reply < <(compgen -c -- "$cur" 2>/dev/null | sort -u)
    else
        cmd=${words[0]}
        spec=$(complete -p -- "$cmd" 2>/dev/null)
        if [[ -z $spec ]]; then
            if declare -F _comp_load >/dev/null; then
                _comp_load -- "$cmd" >/dev/null 2>&1
            elif declare -F _completion_loader >/dev/null; then
                _completion_loader "$cmd" >/dev/null 2>&1
            fi
            spec=$(complete -p -- "$cmd" 2>/dev/null)
        fi
        if [[ $spec =~ \ -F\ ([^ ]+) ]]; then
            func=${BASH_REMATCH[1]}
            local COMP_LINE=$left COMP_POINT=${#left} COMP_CWORD=$cword
            local COMP_KEY=9 COMP_TYPE=9
            local -a COMP_WORDS=("${words[@]}") COMPREPLY=()
            "$func" "$cmd" "$cur" "${words[cword-1]}" >/dev/null 2>&1
            reply=("${COMPREPLY[@]}")
        elif [[ -n $spec ]]; then
            spec=${spec#complete }
            spec=${spec% *}
            mapfile -t reply < <(eval "compgen $spec -- \"\$cur\"" 2>/dev/null)
        fi
        if (( ${#reply[@]} == 0 )) && [[ -z $spec || $spec == *default* ]]; then
            mapfile -t reply < <(compgen -f -- "$cur" 2>/dev/null)
        fi
    fi
    printf '\033]{MARK};NONCE;C;%s;%s\007' "$(( ${#left} - ${#cur} ))" \
        "$( (( ${#reply[@]} )) && printf '%s\0' "${reply[@]}" | base64 -w0)"
}

__nav_forget() {
    local re='^ *([0-9]+)[ *]  ' last
    last=$(HISTTIMEFORMAT= builtin history 1)
    [[ $last =~ $re ]] && builtin history -d "${BASH_REMATCH[1]}"
    return "${__nav_status:-0}"
}
__nav_history() {
    __nav_forget
    local -a entries
    mapfile -t entries < <(HISTTIMEFORMAT= fc -lnr -1000 2>/dev/null | sed 's/^[[:space:]]*//')
    printf '\033]{MARK};NONCE;H;%s\007' \
        "$( (( ${#entries[@]} )) && printf '%s\0' "${entries[@]}" | base64 -w0)"
}
__nav_atuin() {
    local line out
    line=$(printf '%s' "$1" | base64 -d 2>/dev/null)
    shift
    printf '\033]{MARK};NONCE;O\007'
    out=$(ATUIN_SHELL_BASH=t ATUIN_LOG=error ATUIN_QUERY="$line" atuin search "$@" -i 3>&1 1>&2 2>&3)
    printf '\033]{MARK};NONCE;R;%s\007' "$(printf '%s' "$out" | base64 -w0)"
}
__nav_keys() {
    local keys up= search=
    keys=$(bind -X 2>/dev/null)
    keys=${keys//'": "'/'" "'}
    [[ $keys == *'"\e[A" "__atuin_history'* ]] && up=atuin
    [[ $keys == *'"\C-r" "__atuin_history'* ]] && search=atuin
    printf '\033]{MARK};NONCE;U;%s;%s\007' "$up" "$search"
}
__nav_keys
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

__nav_complete() {
    local line=$(print -rn -- $1 | base64 -d 2>/dev/null) point=$2
    local left=${line[1,point]}
    local -a words reply
    words=(${=left})
    [[ -z $left || $left == *[[:space:]] ]] && words+=('')
    local cur=${words[-1]}
    local pat=${(b)cur}
    if (( ${#words} == 1 )) && [[ $cur != */* ]]; then
        reply=(${(M)${(k)aliases}:#${~pat}*} ${(M)${(k)functions}:#${~pat}*}
               ${(M)${(k)builtins}:#${~pat}*} ${(M)${(k)commands}:#${~pat}*})
        reply=(${(u)reply})
    else
        [[ $cur == '~'* ]] && pat="~${(b)cur[2,-1]}"
        reply=(${~pat}*(N))
    fi
    printf '\e]{MARK};NONCE;C;%s;%s\a' "$(( ${#left} - ${#cur} ))" \
        "$( (( ${#reply} )) && print -rn -- ${(pj:\0:)reply} | base64 -w0)"
}

__nav_history() {
    local -a entries
    entries=("${(@f)$(fc -lnr -1000 2>/dev/null)}")
    printf '\e]{MARK};NONCE;H;%s\a' \
        "$( (( ${#entries} )) && print -rn -- ${(pj:\0:)entries} | base64 -w0)"
}
__nav_atuin() {
    local line=$(print -rn -- $1 | base64 -d 2>/dev/null) out
    shift
    printf '\e]{MARK};NONCE;O\a'
    out=$(ATUIN_SHELL_ZSH=t ATUIN_LOG=error ATUIN_QUERY=$line atuin search "$@" -i 3>&1 1>&2 2>&3)
    printf '\e]{MARK};NONCE;R;%s\a' "$(print -rn -- $out | base64 -w0)"
}
__nav_keys() {
    local up= search=
    [[ $(bindkey '^[[A') == *atuin* || $(bindkey '^[OA') == *atuin* ]] && up=atuin
    [[ $(bindkey '^R') == *atuin* ]] && search=atuin
    printf '\e]{MARK};NONCE;U;%s;%s\a' "$up" "$search"
}
__nav_keys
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
    let kind = *data.get(at).filter(|kind| b"ABCDHORU".contains(kind))?;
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

/// A mark's base64 of NUL-separated strings, or `None` if it is not one.
fn decode_list(data: Option<&[u8]>) -> Option<Vec<String>> {
    let bytes = navkit::base64::decode(data.unwrap_or_default())?;
    let text = String::from_utf8_lossy(&bytes);
    Some(
        text.split('\0')
            .filter(|entry| !entry.is_empty())
            .map(str::to_string)
            .collect(),
    )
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
    /// What to send once the shell is ready, and how.
    queue: VecDeque<(String, Mode)>,
    /// A [`Mode::Reveal`] line is running: hidden until the O mark, and its
    /// end is no command finishing.
    is_revealing: bool,
    /// The lines and carets [`Subshell::complete`] asked about, oldest
    /// first: the shell answers queries in the order they were sent, and
    /// typing can send the next before the last is answered.
    completions: VecDeque<(String, usize)>,
    /// How many [`Subshell::history`] questions wait for an answer.
    histories: usize,
    /// A [`Subshell::search_history`] search waits for its choice.
    is_searching: bool,
    /// What the user's Up and Ctrl+R run in their own terminal: `"atuin"`,
    /// or `None` for readline's history walk and reverse search.
    pub up_binding: Option<String>,
    pub search_binding: Option<String>,
    /// Whether the running shell can answer [`Subshell::complete`]: the
    /// hooks for bash and zsh define `__nav_complete`.
    pub can_complete: bool,
    paste: bool,
    /// The line editor is zsh's, which reads a bracketed paste whenever.
    is_zle: bool,
    /// Where [`Subshell::sync`] last asked the shell to be, until it is sent.
    wanted: Option<PathBuf>,
    /// Where the silent `cd` [`Subshell::sync`] sent is taking the shell,
    /// until the prompt it prints; and whether that `cd` is the line the
    /// shell is running now.
    following: Option<PathBuf>,
    is_following_sent: bool,
    /// Variables set (`Some`) or removed (`None`) in the shell's environment
    /// on top of Navigator's own -- what a test gives a `HOME` of its own
    /// with, where Python's monkeypatches the process's.
    pub environment: Vec<(String, Option<String>)>,
    /// Whether the real terminal is lent to the shell
    /// ([`Subshell::start_relay`]), and what is waiting to be written to it.
    /// Python hands the subshell a callable; here the owner collects the
    /// bytes with [`Subshell::take_relayed`] after each step.
    is_relaying: bool,
    relayed_out: Vec<u8>,
    relayed: Relayed,
    /// What [`Subshell::write`] would have sent, kept instead while `Some`
    /// -- Python's tests replace the process with a recorder.
    pub written: RefCell<Option<Vec<Vec<u8>>>>,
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
            is_revealing: false,
            completions: VecDeque::new(),
            histories: 0,
            is_searching: false,
            up_binding: None,
            search_binding: None,
            can_complete: false,
            paste: false,
            is_zle: false,
            wanted: None,
            following: None,
            is_following_sent: false,
            environment: Vec::new(),
            is_relaying: false,
            relayed_out: Vec::new(),
            relayed: Relayed::Other,
            written: RefCell::new(None),
        }
    }

    /// A shell is running -- or a test's recorder stands in for one
    /// ([`Subshell::written`]), as Python's tests put a recorder in place of
    /// the process.
    pub fn is_running(&self) -> bool {
        self.written.borrow().is_some()
            || self
                .process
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
        let directory = crate::tempdir::temp_root().join(format!("navigator-shell-{}", self.nonce));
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
        let name = Path::new(&argv[0]).file_name();
        self.is_zle = name == Some(OsStr::new("zsh"));
        self.can_complete = name == Some(OsStr::new("bash")) || self.is_zle;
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
        // Removed whether inherited or set on top: they are never the
        // shell's to start with.
        environment.retain(|(name, _)| !LINE_EDITOR_VARIABLES.contains(&name.as_str()));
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
        self.forget_questions();
        self.busy.set(false);
        self.cleanup();
    }

    /// Nobody waits for an answer any more: the shell went, or was stopped.
    fn forget_questions(&mut self) {
        self.completions.clear();
        self.histories = 0;
        self.is_searching = false;
        self.is_revealing = false;
    }

    fn cleanup(&mut self) {
        if let Some(directory) = self.directory.take() {
            let _ = std::fs::remove_dir_all(directory);
        }
    }

    /// Type `data` at whatever is running -- a key while a command runs.
    pub fn write(&self, data: &[u8]) {
        if let Some(written) = self.written.borrow_mut().as_mut() {
            written.push(data.to_vec());
            return;
        }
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
            self.queue_cd(cwd);
        }
        self.queue.push_back((command.to_string(), Mode::Command));
        self.busy.set(true);
        self.send_next()
    }

    fn queue_cd(&mut self, cwd: &Path) {
        let quoted = shell_quote(&cwd.to_string_lossy());
        self.queue
            .push_back((format!(" cd -- {quoted}"), Mode::Silent));
    }

    /// Whether the shell can be asked something now: running, idle, and one
    /// with a hook.
    fn can_ask(&self) -> bool {
        self.is_running() && !self.busy.get_untracked() && self.can_complete
    }

    /// Ask the shell what the word at `point` in `line` could become.
    ///
    /// Asked silently, like the `cd`: the query never reaches the history
    /// or the screen.  The answer is a [`Report::completions`] entry, once,
    /// when the shell answers -- in `cwd`, where the command would run.
    /// False, and no answer, if the shell cannot be asked: not running,
    /// running a command, or a shell with no hook.
    pub fn complete(&mut self, line: &str, point: usize, cwd: Option<&Path>) -> bool {
        if !self.can_ask() {
            return false;
        }
        if let Some(cwd) = cwd
            && Some(cwd) != self.cwd.as_deref()
        {
            self.queue_cd(cwd);
        }
        // The hook counts characters, as bash's `${line:0:point}` does.
        let encoded = navkit::base64::encode(line.as_bytes());
        self.queue
            .push_back((format!(" __nav_complete {encoded} {point}"), Mode::Silent));
        self.completions.push_back((line.to_string(), point));
        self.send_next();
        true
    }

    /// Ask for the shell's history, newest first -- what readline's Up walks.
    ///
    /// Silent, like [`Subshell::complete`]; the answer is a
    /// [`Report::histories`] entry.  False if the shell cannot be asked.
    pub fn history(&mut self) -> bool {
        if !self.can_ask() {
            return false;
        }
        self.queue
            .push_back((" __nav_history".to_string(), Mode::Silent));
        self.histories += 1;
        self.send_next();
        true
    }

    /// Run atuin's search on the console, as the user's Up or Ctrl+R would.
    ///
    /// Its interface is drawn on the console and gets every key while it
    /// runs -- [`Subshell::busy`] is set, as for a command -- but the line
    /// that started it is never shown and its end finishes no command.  What
    /// was chosen is [`Report::chosen`]: empty if the search was cancelled,
    /// and prefixed `__atuin_accept__:` if the user asked for it to run at
    /// once.
    pub fn search_history(&mut self, line: &str, arguments: &[&str]) -> bool {
        if !self.can_ask() {
            return false;
        }
        let encoded = navkit::base64::encode(line.as_bytes());
        let words: Vec<String> = arguments.iter().map(|word| shell_quote(word)).collect();
        self.queue.push_back((
            format!(" __nav_atuin {encoded} {}", words.join(" ")),
            Mode::Reveal,
        ));
        self.is_searching = true;
        self.busy.set(true);
        self.send_next();
        true
    }

    /// Send the shell to `cwd` silently, so its next prompt is printed there.
    ///
    /// At once if it is idle, and otherwise at its next prompt: a running
    /// command owns the shell, and one that has not started yet has no
    /// prompt to print.  The prompt that follows is what [`Report::prompt`]
    /// carries.
    /// A [`Subshell::sync`] is on its way: the next prompt is printed where
    /// it asked.
    pub fn catching_up(&self) -> bool {
        self.is_running() && (self.wanted.is_some() || self.following.is_some())
    }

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
        self.following = Some(wanted);
        self.queue
            .push_back((format!(" cd -- {quoted}"), Mode::Follow));
        self.send_next()
    }

    fn send_next(&mut self) -> Report {
        let mut report = Report::default();
        if !self.ready || (self.process.borrow().is_none() && self.written.borrow().is_none()) {
            return report;
        }
        let Some((text, mode)) = self.queue.pop_front() else {
            return report;
        };
        self.ready = false;
        let silent = mode != Mode::Command;
        self.silent = silent;
        self.is_revealing = mode == Mode::Reveal;
        self.is_following_sent = mode == Mode::Follow;
        if !silent {
            // The prompt the shell printed and we kept back, so the command
            // it is about to echo lands after it, as it would have typed.
            let prompt = std::mem::take(&mut self.prompt);
            report.fed |= self.show(&prompt, false);
            self.prompt = prompt;
            self.relay_prompt();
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
            if self.is_relaying {
                // Typed at directly, the shell shows its own prompt.
                self.relayed_out.extend_from_slice(data);
                self.relayed = Relayed::Prompt;
            }
            false
        } else if !self.silent {
            self.show(data, true)
        } else {
            false
        }
    }

    /// Feed `data` to the screen, and to the real terminal too while it is
    /// lent out, unless `relay` says not.
    fn show(&mut self, data: &[u8], relay: bool) -> bool {
        let fed = self.feed(data);
        if fed && relay && self.is_relaying {
            self.relayed_out.extend_from_slice(data);
            if self.relayed != Relayed::Typed {
                self.relayed = Relayed::Other;
            }
        }
        fed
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
        // the terminal is -- is answered by the screen, back down the pty;
        // while the real terminal is lent out, by the real terminal.
        if !answers.is_empty() && !self.is_relaying {
            self.write(&answers);
        }
        true
    }

    // -- the real terminal --------------------------------------------------

    /// Lend the shell the real terminal: Midnight Commander's subshell.
    ///
    /// From now on whatever the console would show -- the prompt included,
    /// which is no longer held back -- also waits in
    /// [`Subshell::take_relayed`] for the real terminal, and the keys come
    /// from [`Subshell::relay_input`].  The real terminal answers the
    /// program's queries itself, so the screen stops answering them.  An
    /// idle shell's prompt is shown at once, unless it is the last thing the
    /// terminal already shows.
    pub fn start_relay(&mut self) {
        self.is_relaying = true;
        if self.ready && !self.busy.get_untracked() {
            self.relay_prompt();
        }
    }

    /// Show the held-back prompt on the real terminal, once.
    fn relay_prompt(&mut self) {
        if !self.is_relaying || self.relayed == Relayed::Prompt {
            return;
        }
        if self.relayed == Relayed::Typed {
            // What was typed at the last one was abandoned with it: a new line.
            self.relayed_out.extend_from_slice(b"\r\n");
        }
        self.relayed_out.extend_from_slice(&self.prompt);
        self.relayed = Relayed::Prompt;
    }

    /// Take the real terminal back from the shell.
    ///
    /// A line typed at the prompt and not entered is cleared from the
    /// shell's editor (Ctrl+E, Ctrl+U -- end of line, then kill it back to
    /// the start, in both bash and zsh), so the next command the command
    /// line sends is not appended to it.
    pub fn stop_relay(&mut self) {
        self.is_relaying = false;
        self.relayed_out.clear();
        if self.ready && !self.busy.get_untracked() && self.relayed == Relayed::Typed {
            self.write(b"\x05\x15");
        }
    }

    /// Keys typed at the real terminal while the shell has it.
    ///
    /// A line entered at the prompt starts something this side did not send,
    /// so the shell is not taken to be ready again until its next prompt.
    pub fn relay_input(&mut self, data: &[u8]) {
        self.write(data);
        if self.ready && !self.busy.get_untracked() {
            if data.contains(&b'\r') || data.contains(&b'\n') {
                self.ready = false;
                self.relayed = Relayed::Other;
            } else {
                self.relayed = Relayed::Typed;
            }
        }
    }

    /// What is waiting for the real terminal, taken.
    pub fn take_relayed(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.relayed_out)
    }

    /// Whether the shell is at its prompt, reading.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// A shell at its prompt with `prompt` printed, and nothing behind it --
    /// what Python's relay tests set up by hand.
    #[cfg(test)]
    pub(crate) fn pretend_ready(&mut self, prompt: &[u8]) {
        self.ready = true;
        self.prompt = prompt.to_vec();
        *self.written.borrow_mut() = Some(Vec::new());
    }

    fn mark(&mut self, kind: u8, data: Option<&[u8]>) -> Report {
        match kind {
            b'U' => {
                let data = String::from_utf8_lossy(data.unwrap_or_default()).into_owned();
                let (up, search) = data.split_once(';').unwrap_or((&data, ""));
                self.up_binding = (!up.is_empty()).then(|| up.to_string());
                self.search_binding = (!search.is_empty()).then(|| search.to_string());
                Report::default()
            }
            b'H' => {
                let mut report = Report::default();
                if let Some(entries) = decode_list(data)
                    && self.histories > 0
                {
                    self.histories -= 1;
                    report.histories.push(entries);
                }
                report
            }
            b'O' => {
                // What the revealed line draws from here on is the console's.
                self.silent = false;
                Report::default()
            }
            b'R' => {
                let text = navkit::base64::decode(data.unwrap_or_default())
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .unwrap_or_default();
                let mut report = Report::default();
                if std::mem::take(&mut self.is_searching) {
                    report.chosen = Some(text);
                }
                report
            }
            b'C' => {
                let data = data.unwrap_or_default();
                let (start, encoded) = match data.iter().position(|&byte| byte == b';') {
                    Some(at) => (&data[..at], &data[at + 1..]),
                    None => (data, &[][..]),
                };
                let start = std::str::from_utf8(start)
                    .ok()
                    .and_then(|start| start.parse::<usize>().ok());
                let (Some(start), Some(candidates)) = (start, decode_list(Some(encoded))) else {
                    return Report::default();
                };
                let mut report = Report::default();
                if let Some((line, point)) = self.completions.pop_front() {
                    report.completions.push(CompletionsReady {
                        line,
                        point,
                        start,
                        candidates,
                    });
                }
                report
            }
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
                if self.is_revealing {
                    // The history search is over, and it was no command: the
                    // keys go back, and nothing is re-read.
                    self.is_revealing = false;
                    self.silent = false;
                    self.busy.set(false);
                } else if self.silent {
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
                if self.is_following_sent {
                    self.following = None;
                    self.is_following_sent = false;
                }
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
        self.forget_questions();
        self.ready = false;
        self.following = None;
        self.is_following_sent = false;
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

    use crate::widgets::shell::console::console::prompt_cells;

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
        /// Every answer to a question, as it arrived.
        completions: Vec<CompletionsReady>,
        histories: Vec<Vec<String>>,
        chosen: Vec<String>,
        /// When set, asked after every report in place of the command
        /// queue: whether the session is over.
        react: Option<Reaction>,
    }

    /// What a session does as reports arrive; `has_prompt` says whether
    /// this one carried a prompt.
    type Reaction = Box<dyn FnMut(&mut Session, bool) -> bool + Send>;

    thread_local! {
        static SESSION: Cell_<Option<Session>> = const { Cell_::new(None) };
    }

    /// Act on `report`: record a prompt, and a finished command, then send
    /// the next command or stop.
    fn advance(context: &mut AppContext, report: Report) {
        let stop = SESSION.with_borrow_mut(|session| {
            let session = session.as_mut().unwrap();
            session.completions.extend(report.completions);
            session.histories.extend(report.histories);
            session.chosen.extend(report.chosen);
            if let Some(mut react) = session.react.take() {
                let has_prompt = report.prompt.is_some();
                session.prompts.extend(report.prompt);
                if let Some(finished) = report.finished {
                    session.finished.push((finished.status, finished.cwd));
                }
                let stop = react(session, has_prompt);
                session.react = Some(react);
                return stop;
            }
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
            completions: Vec::new(),
            histories: Vec::new(),
            chosen: Vec::new(),
            react: None,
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
    fn a_line_editor_s_variables_are_not_inherited() {
        // `nav` run from atuin's search with enter_accept inherits these from
        // the bind -x binding, and bash-preexec would then never fire
        // preexec.  Python sets them in the process's environment; set on
        // top here, they go all the same.
        for shell in installed() {
            let root = directory();
            let home = plain_home();
            let commands: VecDeque<_> = [(
                r#"echo "${READLINE_POINT-unset} ${COMP_POINT-unset}" >out"#.to_string(),
                Some(root.clone()),
            )]
            .into();
            drive(shell, home.path(), move |session| {
                for name in ["READLINE_POINT", "COMP_POINT"] {
                    session
                        .subshell
                        .environment
                        .push((name.to_string(), Some("0".to_string())));
                }
                session.commands = commands;
                next(session);
            });
            assert_eq!(
                std::fs::read_to_string(root.join("out")).unwrap(),
                "unset unset\n",
                "{shell}"
            );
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
    fn bash_preexec_s_installer_stays_the_last_prompt_command() {
        // bash-preexec installs itself from the first prompt; anything run
        // after its installer there switches preexec off for the first
        // command, which atuin then never records.  This stands in for it:
        // the installer notes whether our prompt command has already run.
        // Appended, beyond Python's, so the installer must have run once,
        // and last: left in the middle as well, it runs twice.
        if which("bash").is_none() {
            return;
        }
        let home = home(
            concat!(
                "__bp_install_string=$'__bp_trap_string=x\\n__fake_install'\n",
                "__fake_install() { echo ${__nav_wrapped:+after} >>~/installed; ",
                "PROMPT_COMMAND=${PROMPT_COMMAND//$__bp_install_string/:}; }\n",
                "PROMPT_COMMAND=$'true\\n'\"$__bp_install_string\""
            ),
            "",
        );
        let root = directory();
        let (_, finished, _, _) = session_in("bash", home.path(), &[("false", &root)]);
        assert_eq!(
            std::fs::read_to_string(home.path().join("installed")).unwrap(),
            "after\n"
        );
        assert_eq!(finished, [(1, Some(root.clone()))]);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Beyond Python's: the history clean-up runs first in the prompt, and
    /// hands the command's status on, so a prompt command that shows `$?`
    /// still sees the command's, not the clean-up's.
    #[test]
    fn a_prompt_command_still_sees_the_command_s_status() {
        if which("bash").is_none() {
            return;
        }
        let home = home(r#"PROMPT_COMMAND='s=$?; PS1="[$s]$ "'"#, "");
        let root = directory();
        let (_, _, _, prompts) =
            session_in("bash", home.path(), &[("true", &root), ("false", &root)]);
        let shown: Vec<_> = prompts.iter().map(|(data, _)| shown(data)).collect();
        assert_eq!(shown[..2], ["[0]$ ", "[0]$ "]);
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

    /// `shell` in `home`, started in `cwd`, `react` asked after every report.
    fn reacting(
        shell: &str,
        home: &Path,
        cwd: &Path,
        react: impl FnMut(&mut Session, bool) -> bool + Send + 'static,
    ) -> Session {
        let cwd = cwd.to_path_buf();
        drive(shell, home, move |session| {
            session.react = Some(Box::new(react));
            let connection = session.connection.clone();
            session
                .subshell
                .start(Some(&cwd), 80, 24, connection.as_ref());
        })
    }

    /// Start `shell` in `cwd`, ask it to complete, and wait for the prompt
    /// after the answer: the answer and the screen.
    fn completion(
        shell: &str,
        home: &Path,
        line: &'static str,
        point: usize,
        cwd: &Path,
    ) -> (CompletionsReady, Vec<String>) {
        let at = cwd.to_path_buf();
        let mut phase = 0;
        let session = reacting(shell, home, cwd, move |session, has_prompt| {
            if phase == 0 && has_prompt {
                assert!(session.subshell.complete(line, point, Some(&at)));
                phase = 1;
                return false;
            }
            if phase == 1 && !session.completions.is_empty() {
                // And the shell is back at its prompt, ready for a command.
                phase = 2;
                return has_prompt;
            }
            phase == 2 && has_prompt
        });
        let screen = text(&session.subshell.screen.borrow());
        let answer = session.completions.into_iter().next().expect("no answer");
        (answer, screen)
    }

    #[test]
    fn the_first_word_completes_to_a_command() {
        for shell in hooked() {
            let (home, root) = (plain_home(), directory());
            let (answer, _) = completion(shell, home.path(), "ech", 3, &root);
            assert_eq!(answer.start, 0, "{shell}");
            assert!(answer.candidates.iter().any(|c| c == "echo"), "{shell}");
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn a_later_word_completes_to_a_file_where_the_command_would_run() {
        for shell in hooked() {
            let (home, root) = (plain_home(), directory());
            std::fs::create_dir(root.join("subdir")).unwrap();
            std::fs::write(root.join("subway.txt"), "").unwrap();
            let (answer, screen) = completion(shell, home.path(), "ls sub", 6, &root);
            assert_eq!(answer.start, 3, "{shell}");
            let mut found = answer.candidates.clone();
            found.sort();
            assert_eq!(found, ["subdir", "subway.txt"], "{shell}");
            // Asked silently: nothing of the query reached the console.
            assert!(
                !screen.iter().any(|line| line.contains("__nav_complete")),
                "{shell}: {screen:?}"
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn a_complete_function_is_asked_for_its_command() {
        if which("bash").is_none() {
            return;
        }
        let home = home(
            "PS1='$ '\n_greet() { COMPREPLY=($(compgen -W 'hello help' -- \"$2\")); }\n\
             complete -F _greet greet",
            "",
        );
        let root = directory();
        let (answer, _) = completion("bash", home.path(), "greet he", 8, &root);
        assert_eq!(answer.start, 6);
        let mut found = answer.candidates.clone();
        found.sort();
        assert_eq!(found, ["hello", "help"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_query_stays_out_of_the_history() {
        if which("bash").is_none() {
            return;
        }
        let (home, root) = (plain_home(), directory());
        completion("bash", home.path(), "ech", 3, &root);
        let history = home.path().join(".bash_history");
        assert!(
            !history.exists()
                || !std::fs::read_to_string(&history)
                    .unwrap()
                    .contains("__nav_complete")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sh_cannot_complete() {
        if which("sh").is_none() {
            return;
        }
        let (home, root) = (plain_home(), directory());
        let at = root.clone();
        let answers = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = answers.clone();
        reacting("sh", home.path(), &root, move |session, has_prompt| {
            if !has_prompt {
                return false;
            }
            let subshell = &mut session.subshell;
            let asked = subshell.complete("ech", 3, Some(&at));
            kept.lock().unwrap().push((subshell.can_complete, asked));
            true
        });
        assert_eq!(*answers.lock().unwrap(), [(false, false)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Typing sends the next query before the last is answered; each answer
    /// has to reach the one that asked it, not the latest.
    #[test]
    fn two_queries_in_a_row_are_each_answered_their_own() {
        for shell in hooked() {
            let (home, root) = (plain_home(), directory());
            std::fs::create_dir_all(root.join("navml").join("widgets")).unwrap();
            let at = root.clone();
            let mut asked = false;
            let session = reacting(shell, home.path(), &root, move |session, has_prompt| {
                if !asked && has_prompt {
                    asked = true;
                    session.subshell.complete("ls navm", 7, Some(&at));
                    session.subshell.complete("ls navml/", 9, Some(&at));
                }
                session.completions.len() == 2
            });
            let answers: Vec<_> = session
                .completions
                .iter()
                .map(|ready| (ready.line.as_str(), ready.candidates.clone()))
                .collect();
            assert_eq!(
                answers,
                [
                    ("ls navm", vec!["navml".to_string()]),
                    ("ls navml/", vec!["navml/widgets".to_string()]),
                ],
                "{shell}"
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn the_history_is_the_shell_s_own_newest_first() {
        for shell in hooked() {
            let root = directory();
            let scratch = tempfile::TempDir::new().unwrap();
            let file = scratch.path().join(format!("hist.{shell}"));
            std::fs::write(&file, "echo first\necho second\n").unwrap();
            let file = file.display();
            let home = home(
                &format!("PS1='$ '; HISTFILE={file}; history -r"),
                &format!("PS1='$ '; HISTFILE={file}; fc -R"),
            );
            let mut asked = false;
            let session = reacting(shell, home.path(), &root, move |session, has_prompt| {
                if !asked && has_prompt {
                    asked = true;
                    assert!(session.subshell.history());
                }
                !session.histories.is_empty()
            });
            let entries = &session.histories[0];
            assert_eq!(entries[..2], ["echo second", "echo first"], "{shell}");
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn silent_lines_stay_out_of_the_history_without_ignorespace() {
        // bash-preexec strips ignorespace from HISTCONTROL at its first
        // prompt, so the silent cd and the history query itself would
        // otherwise be listed.
        if which("bash").is_none() {
            return;
        }
        let home = home(
            "PS1='$ '; PROMPT_COMMAND='HISTCONTROL=${HISTCONTROL//ignorespace}'",
            "",
        );
        let root = directory();
        let sub = root.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let mut phase = 0;
        let session = reacting("bash", home.path(), &root, move |session, has_prompt| {
            if phase == 0 && has_prompt {
                phase = 1;
                // A silent cd first.
                let connection = session.connection.clone();
                session
                    .subshell
                    .run("echo typed", Some(&sub), connection.as_ref());
                return false;
            }
            if phase == 1 && !session.finished.is_empty() {
                phase = 2;
                assert!(session.subshell.history());
                return false;
            }
            phase == 2 && !session.histories.is_empty()
        });
        assert_eq!(session.histories[0], ["echo typed"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_atuin_binding_means_readline_s_keys() {
        for shell in hooked() {
            let (home, root) = (plain_home(), directory());
            let session = reacting(shell, home.path(), &root, |_, has_prompt| has_prompt);
            let subshell = &session.subshell;
            assert_eq!(
                (subshell.up_binding.clone(), subshell.search_binding.clone()),
                (None, None),
                "{shell}"
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    /// An `atuin` that draws on the terminal and chooses `chosen command`.
    ///
    /// atuin's own shell integration swaps descriptors, so what it chooses is
    /// written to its standard error and what it draws to its standard
    /// output.
    fn fake_atuin(home: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let atuin = bin.join("atuin");
        std::fs::write(
            &atuin,
            "#!/bin/sh\necho \"FAKE ATUIN $ATUIN_QUERY\"\necho \"chosen command\" >&2\n",
        )
        .unwrap();
        std::fs::set_permissions(&atuin, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    #[test]
    fn an_atuin_up_binding_is_recognised_and_run() {
        if which("bash").is_none() {
            return;
        }
        let home = home(
            "PS1='$ '\n__atuin_history() { :; }\n\
             bind -x '\"\\e[A\": __atuin_history --shell-up-key-binding'\n\
             bind -x '\"\\C-r\": __atuin_history'",
            "",
        );
        let bin = fake_atuin(home.path());
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let root = directory();
        let start = root.clone();
        let bindings = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = bindings.clone();
        let mut searching = false;
        let session = drive("bash", home.path(), move |session| {
            session
                .subshell
                .environment
                .push(("PATH".to_string(), Some(path)));
            session.react = Some(Box::new(move |session, has_prompt| {
                if !has_prompt {
                    return false;
                }
                if searching {
                    return true;
                }
                let subshell = &mut session.subshell;
                kept.lock()
                    .unwrap()
                    .push((subshell.up_binding.clone(), subshell.search_binding.clone()));
                assert!(subshell.search_history("ls", &["--shell-up-key-binding"]));
                // The search has the keys while it runs.
                assert!(subshell.busy.get_untracked());
                searching = true;
                false
            }));
            let connection = session.connection.clone();
            session
                .subshell
                .start(Some(&start), 80, 24, connection.as_ref());
        });
        let atuin = Some("atuin".to_string());
        assert_eq!(*bindings.lock().unwrap(), [(atuin.clone(), atuin)]);
        assert_eq!(session.chosen, ["chosen command"]);
        // No command finished.
        assert!(!session.subshell.busy.get_untracked());
        assert!(session.finished.is_empty());
        let shown = text(&session.subshell.screen.borrow());
        assert!(
            shown.iter().any(|line| line.contains("FAKE ATUIN ls")),
            "{shown:?}"
        );
        assert!(!shown.iter().any(|line| line.contains("__nav_atuin")));
        std::fs::remove_dir_all(root).unwrap();
    }
}
