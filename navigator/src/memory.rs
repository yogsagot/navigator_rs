//! Whether a file fits in memory: DN's `MemAvail` check and `OutOfMemory`.
//!
//! DN's editor refused a file before reading it if it was larger than the
//! memory left (`S^.GetSize > MemAvail - $4000`), and again after counting
//! its lines (`4*(LCount+50)+FFSize`), with `erNotEnoughMemory`.  A 13 GB
//! file read into lines does not fail politely: the allocator aborts the
//! process, or the kernel's OOM killer takes it, or swap takes the machine.
//! So the editor asks first, here.
//!
//! What is asked is Linux's `MemAvailable` -- what can be allocated without
//! swapping -- and the system's free pages where there is no `/proc`.
//! Nothing known is no guard: a refusal on a guess would be worse than DN's
//! silence.

use navkit::{Frame, Waker};
use navml::widgets::dialog::dialog::Dialog;

/// DN's `erNotEnoughMemory`.
pub const NOT_ENOUGH_MEMORY: &str = "Not enough memory to complete operation.";

/// The share of available memory a text may take: the rest is the undo
/// stack's, the rest of Navigator's, and other programs'.  DN's `$4000`.
pub const EDIT_BUDGET: f64 = 0.75;

/// `MemAvailable` from a `/proc/meminfo`, in bytes, or None if absent.
pub fn parse_meminfo(text: &str) -> Option<u64> {
    let line = text
        .lines()
        .find(|line| line.starts_with("MemAvailable:"))?;
    let mut fields = line.split_whitespace().skip(1);
    let value: u64 = fields.next()?.parse().ok()?;
    let unit = fields
        .next()
        .map(str::to_lowercase)
        .unwrap_or_else(|| "kb".to_string());
    Some(if unit == "kb" {
        value.saturating_mul(1024)
    } else {
        value
    })
}

/// How many bytes can be allocated without swapping, or None if not known.
pub fn available_memory() -> Option<u64> {
    if let Some(found) = hooks::MEMINFO
        .with(|meminfo| meminfo.borrow().clone())
        .unwrap_or_else(|| std::fs::read("/proc/meminfo").ok())
        .and_then(|data| parse_meminfo(&String::from_utf8_lossy(&data)))
    {
        return Some(found);
    }
    let (pages, size) = hooks::SYSCONF
        .with(|sysconf| *sysconf.borrow())
        .unwrap_or_else(|| {
            // SAFETY: sysconf has no preconditions; a failure is -1.
            unsafe {
                (
                    libc::sysconf(libc::_SC_AVPHYS_PAGES),
                    libc::sysconf(libc::_SC_PAGESIZE),
                )
            }
        });
    if pages <= 0 || size <= 0 {
        return None;
    }
    Some((pages as u64).saturating_mul(size as u64))
}

/// How many bytes a text read into the editor may take, or None for no limit.
pub fn edit_budget() -> Option<u64> {
    if let Some(budget) = hooks::BUDGET.with(|budget| *budget.borrow()) {
        return budget;
    }
    available_memory().map(|available| (available as f64 * EDIT_BUDGET) as u64)
}

/// `TApplication.OutOfMemory`: say so, and nothing else happens.
pub async fn out_of_memory(waker: &Waker) {
    let _ = Dialog::execute(waker, |tree| {
        let id = Dialog::insert(tree, Frame::default());
        let dialog = tree.get::<Dialog>(id).expect("a Dialog");
        dialog.modal().title.set("Error".to_string());
        dialog.prompt.set(NOT_ENOUGH_MEMORY.to_string());
        dialog.buttons.set("ok".to_string());
        id
    })
    .await;
}

/// What a test puts in place of the system's answers, on its own thread:
/// Python's monkeypatched `open`, `os.sysconf` and `edit_budget`.
pub mod hooks {
    use std::cell::RefCell;

    thread_local! {
        /// `Some(None)`: no `/proc/meminfo`; `Some(Some(data))`: these bytes.
        pub static MEMINFO: RefCell<Option<Option<Vec<u8>>>> = const { RefCell::new(None) };
        /// The free pages and the page size.
        pub static SYSCONF: RefCell<Option<(i64, i64)>> = const { RefCell::new(None) };
        /// The editor's budget, `Some(None)` for none.
        pub static BUDGET: RefCell<Option<Option<u64>>> = const { RefCell::new(None) };
    }
}
