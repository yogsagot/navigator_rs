//! Observable values and the bindings between them.
//!
//! A reactive value looks like an ordinary one but remembers who read it.
//! Assigning one marks every value derived from it out of date; the next read
//! recomputes exactly those that are actually needed.  So a value is never
//! stale, and never recomputed more often than it is used.
//!
//! Three kinds of node cover everything a widget needs:
//!
//! ```
//! use navkit::reactive::{Computed, Reactive};
//!
//! let cursor = Reactive::new(0usize);
//! let entries = Reactive::new(vec!["..", "alpha"]);
//! let selected = Computed::new(move || entries.with(|list| list.get(cursor.get()).map(|name| name.to_string())));
//! assert_eq!(selected.get().as_deref(), Some(".."));
//! cursor.set(1);
//! assert_eq!(selected.get().as_deref(), Some("alpha"));
//! ```
//!
//! and one call covers what markup needs, where an expression is attached to
//! a single value at run time: `width.bind(move || parent_width.get() / 2)`.
//!
//! Dependencies are discovered by running the expression and noting what it
//! read, so nothing is declared twice and a conditional expression subscribes
//! only to the branch it actually took.
//!
//! The propagation is push-pull.  A write eagerly walks the graph marking
//! dependents stale -- cheap, and it stops at anything already marked -- but
//! recomputes nothing.  Values are recomputed lazily on read and memoised,
//! which makes the system glitch-free by construction: a diamond-shaped
//! dependency is recomputed once, from inputs that are all final.  That is
//! the same discipline the event loop uses one layer up, where a whole batch
//! of events is dispatched before a single frame is painted.
//!
//! Impure reactions -- rescanning a directory when a path changes -- cannot
//! wait to be read, so they are [`Effect`]s: the only eager part of the graph.
//! They are queued on write and drained by the application between
//! dispatching a batch of events and painting the frame, never during a
//! paint.
//!
//! How this differs from the Python original:
//!
//! * The graph lives in a thread-local runtime and the handles are `Copy`
//!   ids, so closures capture handles rather than the object that owns them.
//!   A handle used on another thread finds nothing there and panics.
//! * A value changes only by being set again: there is no way to mutate it in
//!   place, so "replace a collection to change it" holds by construction.
//! * Misuse that Python raised as an exception -- a cycle, a computed that
//!   assigns, assigning over a binding -- panics with the same message;
//!   [`Reactive::try_set`] reports the assignment errors as a `Result`.  A
//!   computation that panics is not cached: its next read runs it again.
//! * Lifetimes are explicit: a node lives until it is disposed, where Python
//!   relied on the garbage collector.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;

use slotmap::{SlotMap, new_key_type};

new_key_type! {
    /// A node in the reactive graph.
    struct CellId;
}

/// The reactive graph was used in a way that cannot be made to work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReactiveError {
    /// A value depends on itself, directly or through other values.
    Cycle(String),
    /// Effects kept rescheduling each other past the scheduler's limit.
    EffectCycle,
    /// An assignment to a value a binding is driving.
    Bound(String),
    /// An assignment made while a computed value was being computed.
    ComputedWrite { computed: String, target: String },
}

impl fmt::Display for ReactiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReactiveError::Cycle(label) => {
                write!(formatter, "CycleError: {label} depends on itself")
            }
            ReactiveError::EffectCycle => write!(
                formatter,
                "CycleError: effects kept rescheduling each other; one of them is probably assigning something it \
                 also reads"
            ),
            ReactiveError::Bound(label) => write!(
                formatter,
                "{label} is bound to an expression; call unbind() first if you mean to take it over"
            ),
            ReactiveError::ComputedWrite { computed, target } => {
                write!(
                    formatter,
                    "{computed} is computed and may not assign {target}"
                )
            }
        }
    }
}

impl std::error::Error for ReactiveError {}

/// How much a node knows about whether its value is still good.
///
/// `Check` is the interesting one: a source further upstream changed, but
/// something in between may have absorbed the change by recomputing to an
/// equal value, so this node has to ask before it recomputes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum State {
    Clean,
    Check,
    Dirty,
}

type Value = Rc<dyn Any>;
type Compute = Rc<dyn Fn() -> Value>;
type Equal = Rc<dyn Fn(&dyn Any, &dyn Any) -> bool>;

enum Kind {
    /// Holds what was assigned -- or, while bound, what its binding computes.
    Source,
    /// Derives its value; may not assign.
    Computed,
    /// Reacts eagerly; may assign.
    Effect {
        order: u64,
        scheduled: bool,
        scheduler: Scheduler,
    },
}

struct Node {
    label: Rc<str>,
    kind: Kind,
    value: Option<Value>,
    compute: Option<Compute>,
    equal: Equal,
    state: State,
    version: u64,
    /// What the last run read, in the order it read it, with the version it
    /// saw.
    deps: Vec<(CellId, u64)>,
    subscribers: Vec<CellId>,
    computing: bool,
}

impl Node {
    fn writable(&self) -> bool {
        matches!(self.kind, Kind::Effect { .. })
    }
}

/// One entry of the tracking stack: the node a read is attributed to, or a
/// marker hiding the frames below it.
#[derive(Clone, Copy)]
enum Frame {
    Tracking { cell: CellId, writable: bool },
    Untracked,
}

struct Runtime {
    cells: RefCell<SlotMap<CellId, Node>>,
    stack: RefCell<Vec<Frame>>,
    next_order: Cell<u64>,
    revision: Cell<u64>,
    wake: RefCell<Option<Rc<dyn Fn()>>>,
    wake_armed: Cell<bool>,
    scheduler: Scheduler,
}

thread_local! {
    static RUNTIME: Runtime = Runtime {
        cells: RefCell::new(SlotMap::with_key()),
        stack: RefCell::new(Vec::new()),
        next_order: Cell::new(0),
        revision: Cell::new(0),
        wake: RefCell::new(None),
        wake_armed: Cell::new(true),
        scheduler: Scheduler::new(),
    };
}

fn with_runtime<R>(call: impl FnOnce(&Runtime) -> R) -> R {
    RUNTIME.with(call)
}

/// Pops the tracking frame and tidies the node up when a computation ends,
/// whether it returned or panicked.
struct RecomputeGuard<'a> {
    runtime: &'a Runtime,
    id: CellId,
    previous: Vec<(CellId, u64)>,
}

impl Drop for RecomputeGuard<'_> {
    fn drop(&mut self) {
        let runtime = self.runtime;
        runtime.stack.borrow_mut().pop();
        let mut cells = runtime.cells.borrow_mut();
        let current: Vec<CellId> = match cells.get_mut(self.id) {
            Some(node) => {
                node.computing = false;
                if std::thread::panicking() {
                    // Not cached: the next read runs the expression again.
                    node.state = State::Dirty;
                }
                node.deps.iter().map(|(dep, _)| *dep).collect()
            }
            None => Vec::new(),
        };
        // Dependencies are rediscovered on every run, so an expression that
        // stopped reading something stops hearing about it.  The ones found
        // before a panic are kept, which is what lets a failed computation
        // recover once the input it was missing arrives.
        for (dep, _) in &self.previous {
            if !current.contains(dep)
                && let Some(node) = cells.get_mut(*dep)
            {
                node.subscribers.retain(|subscriber| *subscriber != self.id);
            }
        }
    }
}

struct UntrackedGuard<'a>(&'a Runtime);

impl Drop for UntrackedGuard<'_> {
    fn drop(&mut self) {
        self.0.stack.borrow_mut().pop();
    }
}

impl Runtime {
    fn insert(
        &self,
        label: Rc<str>,
        kind: Kind,
        value: Option<Value>,
        compute: Option<Compute>,
        equal: Equal,
    ) -> CellId {
        let state = if compute.is_some() {
            State::Dirty
        } else {
            State::Clean
        };
        self.cells.borrow_mut().insert(Node {
            label,
            kind,
            value,
            compute,
            equal,
            state,
            version: 0,
            deps: Vec::new(),
            subscribers: Vec::new(),
            computing: false,
        })
    }

    fn label(&self, id: CellId) -> Rc<str> {
        self.cells
            .borrow()
            .get(id)
            .map_or_else(|| Rc::from("<disposed>"), |node| node.label.clone())
    }

    fn version(&self, id: CellId) -> Option<u64> {
        self.cells.borrow().get(id).map(|node| node.version)
    }

    // -- reading --------------------------------------------------------------

    /// Return the current value, subscribing whoever is asking.
    fn read(&self, id: CellId, track: bool) -> Value {
        self.validate(id);
        let reader = match self.stack.borrow().last() {
            Some(Frame::Tracking { cell, .. }) if track && *cell != id => Some(*cell),
            _ => None,
        };
        let mut cells = self.cells.borrow_mut();
        let node = cells
            .get(id)
            .unwrap_or_else(|| panic!("a reactive value was read after it was disposed"));
        let value = node.value.clone().expect("a validated node has a value");
        let version = node.version;
        if let Some(reader) = reader {
            if let Some(node) = cells.get_mut(id)
                && !node.subscribers.contains(&reader)
            {
                node.subscribers.push(reader);
            }
            if let Some(reader) = cells.get_mut(reader) {
                match reader.deps.iter_mut().find(|(dep, _)| *dep == id) {
                    Some(entry) => entry.1 = version,
                    None => reader.deps.push((id, version)),
                }
            }
        }
        value
    }

    /// Bring the value up to date, doing as little work as possible.
    fn validate(&self, id: CellId) {
        let (state, computing, deps) = {
            let cells = self.cells.borrow();
            let Some(node) = cells.get(id) else { return };
            if node.compute.is_none() || node.state == State::Clean {
                return;
            }
            let deps = if node.state == State::Check {
                node.deps.clone()
            } else {
                Vec::new()
            };
            (node.state, node.computing, deps)
        };
        if computing {
            panic!("{}", ReactiveError::Cycle(self.label(id).to_string()));
        }
        if state == State::Check {
            // Something upstream moved, but perhaps not in a way that reaches
            // here: ask every dependency for its version before deciding to
            // run the expression again.
            let mut moved = false;
            for (dep, seen) in deps {
                self.validate(dep);
                if self.version(dep) != Some(seen) {
                    moved = true;
                    break;
                }
            }
            if !moved {
                if let Some(node) = self.cells.borrow_mut().get_mut(id) {
                    node.state = State::Clean;
                }
                return;
            }
        }
        self.recompute(id);
    }

    fn recompute(&self, id: CellId) {
        let (compute, writable, previous) = {
            let mut cells = self.cells.borrow_mut();
            let node = &mut cells[id];
            let Some(compute) = node.compute.clone() else {
                node.state = State::Clean;
                return;
            };
            node.computing = true;
            (compute, node.writable(), std::mem::take(&mut node.deps))
        };
        self.stack
            .borrow_mut()
            .push(Frame::Tracking { cell: id, writable });
        let guard = RecomputeGuard {
            runtime: self,
            id,
            previous,
        };
        let value = compute();
        drop(guard);

        let (old, equal) = {
            let cells = self.cells.borrow();
            let Some(node) = cells.get(id) else { return };
            (node.value.clone(), node.equal.clone())
        };
        let changed = match &old {
            Some(old) => !equal(old.as_ref(), value.as_ref()),
            None => true,
        };
        if let Some(node) = self.cells.borrow_mut().get_mut(id) {
            node.value = Some(value);
            node.state = State::Clean;
            if changed {
                node.version += 1;
            }
        }
    }

    // -- writing --------------------------------------------------------------

    /// Refuse a write made from inside a computed.
    ///
    /// Computeds have to be pure: they are recomputed at unpredictable
    /// moments, including in the middle of composing a frame, so a computed
    /// that assigns would turn painting into a source of state changes.
    /// Effects exist for exactly that job and are allowed to write.
    fn check_writable(&self, id: CellId) -> Result<(), ReactiveError> {
        let offender = self
            .stack
            .borrow()
            .iter()
            .rev()
            .find_map(|frame| match frame {
                Frame::Tracking {
                    cell,
                    writable: false,
                } => Some(*cell),
                _ => None,
            });
        match offender {
            Some(computed) => Err(ReactiveError::ComputedWrite {
                computed: self.label(computed).to_string(),
                target: self.label(id).to_string(),
            }),
            None => Ok(()),
        }
    }

    fn write(&self, id: CellId, value: Value) -> Result<(), ReactiveError> {
        self.check_writable(id)?;
        let (old, equal) = {
            let cells = self.cells.borrow();
            let node = cells
                .get(id)
                .unwrap_or_else(|| panic!("a reactive value was set after it was disposed"));
            if node.compute.is_some() {
                return Err(ReactiveError::Bound(node.label.to_string()));
            }
            (node.value.clone(), node.equal.clone())
        };
        if let Some(old) = &old
            && equal(old.as_ref(), value.as_ref())
        {
            return Ok(());
        }
        {
            let mut cells = self.cells.borrow_mut();
            let node = &mut cells[id];
            node.value = Some(value);
            node.version += 1;
        }
        self.notify(id);
        Ok(())
    }

    /// Mark everything derived from `id` as needing a second look.
    fn notify(&self, id: CellId) {
        let mut effects = Vec::new();
        {
            let mut cells = self.cells.borrow_mut();
            let mut pending = vec![(id, State::Dirty)];
            while let Some((cell, mark)) = pending.pop() {
                let subscribers = match cells.get_mut(cell) {
                    // Forget subscribers that were disposed meanwhile.
                    Some(node) => std::mem::take(&mut node.subscribers),
                    None => continue,
                };
                let mut alive = Vec::with_capacity(subscribers.len());
                for subscriber in subscribers {
                    let Some(node) = cells.get_mut(subscriber) else {
                        continue;
                    };
                    alive.push(subscriber);
                    if node.state >= mark {
                        // Already at least this suspicious, and so is
                        // everything below it -- which is what keeps a burst
                        // of writes cheap.
                        continue;
                    }
                    let was_clean = node.state == State::Clean;
                    node.state = mark;
                    if matches!(node.kind, Kind::Effect { .. }) {
                        effects.push(subscriber);
                    }
                    if was_clean {
                        pending.push((subscriber, State::Check));
                    }
                }
                if let Some(node) = cells.get_mut(cell) {
                    node.subscribers = alive;
                }
            }
        }
        for effect in effects {
            self.schedule(effect);
        }
        self.revision.set(self.revision.get() + 1);
        self.fire_wake();
    }

    fn unlink(&self, id: CellId) {
        let mut cells = self.cells.borrow_mut();
        let Some(node) = cells.get_mut(id) else {
            return;
        };
        let deps = std::mem::take(&mut node.deps);
        node.compute = None;
        node.state = State::Clean;
        for (dep, _) in deps {
            if let Some(node) = cells.get_mut(dep) {
                node.subscribers.retain(|subscriber| *subscriber != id);
            }
        }
    }

    fn dispose(&self, id: CellId) {
        self.unlink(id);
        self.cells.borrow_mut().remove(id);
    }

    // -- effects --------------------------------------------------------------

    /// Ask for an effect to be re-run at the next flush.
    fn schedule(&self, id: CellId) {
        let scheduler = {
            let mut cells = self.cells.borrow_mut();
            let Some(node) = cells.get_mut(id) else {
                return;
            };
            if node.computing || node.compute.is_none() {
                // An effect that assigns something it also reads -- clamping
                // a cursor against the list it just rebuilt -- would
                // otherwise wake itself for ever.  Its own writes are part of
                // the run it is in.
                return;
            }
            match &mut node.kind {
                Kind::Effect {
                    order,
                    scheduled,
                    scheduler,
                } if !*scheduled => {
                    *scheduled = true;
                    Some((scheduler.clone(), *order))
                }
                _ => None,
            }
        };
        if let Some((scheduler, order)) = scheduler {
            scheduler.0.pending.borrow_mut().push((order, id));
            self.fire_wake();
        }
    }

    /// Re-run an effect now.
    fn run(&self, id: CellId) {
        {
            let mut cells = self.cells.borrow_mut();
            let Some(node) = cells.get_mut(id) else {
                return;
            };
            if let Kind::Effect { scheduled, .. } = &mut node.kind {
                *scheduled = false;
            }
        }
        self.validate(id);
    }

    fn is_scheduled(&self, id: CellId) -> bool {
        matches!(
            self.cells.borrow().get(id).map(|node| &node.kind),
            Some(Kind::Effect {
                scheduled: true,
                ..
            })
        )
    }

    fn unschedule(&self, id: CellId) {
        if let Some(node) = self.cells.borrow_mut().get_mut(id)
            && let Kind::Effect { scheduled, .. } = &mut node.kind
        {
            *scheduled = false;
        }
    }

    fn fire_wake(&self) {
        if !self.wake_armed.replace(false) {
            return;
        }
        let wake = self.wake.borrow().clone();
        if let Some(wake) = wake {
            wake();
        }
    }
}

// -- the scheduler ------------------------------------------------------------

struct SchedulerInner {
    pending: RefCell<Vec<(u64, CellId)>>,
    max_passes: usize,
}

/// Collects effects whose dependencies changed and drains them in order.
///
/// Within one flush effects run in the order they were created, which is how
/// a panel says "clamp the cursor, then clamp the scroll" simply by creating
/// them that way round.  An effect queued by another effect runs in the next
/// pass of the same flush, so one batch of events settles completely before
/// the frame is composed.
#[derive(Clone)]
pub struct Scheduler(Rc<SchedulerInner>);

impl Scheduler {
    pub fn new() -> Scheduler {
        Scheduler::with_max_passes(100)
    }

    pub fn with_max_passes(max_passes: usize) -> Scheduler {
        Scheduler(Rc::new(SchedulerInner {
            pending: RefCell::new(Vec::new()),
            max_passes,
        }))
    }

    /// The scheduler effects use unless they are given another one.  The
    /// application drains it between dispatching events and painting.
    pub fn current() -> Scheduler {
        with_runtime(|runtime| runtime.scheduler.clone())
    }

    /// True if there is queued work waiting for [`Scheduler::flush`].
    pub fn pending(&self) -> bool {
        !self.0.pending.borrow().is_empty()
    }

    /// Run every queued effect, and everything they queue in turn.
    ///
    /// Panics with a cycle error if the effects are still rescheduling each
    /// other after the scheduler's limit of passes.
    pub fn flush(&self) {
        with_runtime(|runtime| {
            for _ in 0..self.0.max_passes {
                let mut batch = std::mem::take(&mut *self.0.pending.borrow_mut());
                if batch.is_empty() {
                    return;
                }
                batch.sort_by_key(|(order, _)| *order);
                for (_, id) in batch {
                    if runtime.is_scheduled(id) {
                        runtime.run(id);
                    }
                }
            }
            if self.pending() {
                panic!("{}", ReactiveError::EffectCycle);
            }
        });
    }

    /// Drop queued work without running it.
    pub fn clear(&self) {
        let pending = std::mem::take(&mut *self.0.pending.borrow_mut());
        with_runtime(|runtime| {
            for (_, id) in pending {
                runtime.unschedule(id);
            }
        });
    }
}

impl Default for Scheduler {
    fn default() -> Scheduler {
        Scheduler::new()
    }
}

/// Run every effect waiting to react on the current scheduler.
pub fn flush_effects() {
    Scheduler::current().flush();
}

// -- the tracking stack and the loop's hooks ---------------------------------

/// Run `call` reading reactive values without subscribing to them.
///
/// Nests: a tracked computation resumes tracking once `call` returns.  It
/// grants no licence to write -- a computed is still pure inside one.
pub fn untracked<R>(call: impl FnOnce() -> R) -> R {
    with_runtime(|runtime| {
        runtime.stack.borrow_mut().push(Frame::Untracked);
        let _guard = UntrackedGuard(runtime);
        call()
    })
}

/// A counter that moves whenever any source changes: how the application
/// tells that the screen may be stale without every widget telling it.
pub fn revision() -> u64 {
    with_runtime(|runtime| runtime.revision.get())
}

/// Install what the runtime calls to nudge an idle event loop -- when a
/// value changes or an effect is queued from outside a dispatch.
pub fn set_wake(wake: Option<Rc<dyn Fn()>>) {
    with_runtime(|runtime| {
        *runtime.wake.borrow_mut() = wake;
        runtime.wake_armed.set(true);
    });
}

/// Let the next change call the wake hook again.  The loop arms it before
/// it waits, so a burst of changes nudges it once.
pub fn arm_wake() {
    with_runtime(|runtime| runtime.wake_armed.set(true));
}

// -- handles -----------------------------------------------------------------

fn equal_by_partial_eq<T: PartialEq + 'static>() -> Equal {
    Rc::new(|old: &dyn Any, new: &dyn Any| {
        match (old.downcast_ref::<T>(), new.downcast_ref::<T>()) {
            (Some(old), Some(new)) => old == new,
            _ => false,
        }
    })
}

fn equal_by<T: 'static>(equal: impl Fn(&T, &T) -> bool + 'static) -> Equal {
    Rc::new(move |old: &dyn Any, new: &dyn Any| {
        match (old.downcast_ref::<T>(), new.downcast_ref::<T>()) {
            (Some(old), Some(new)) => equal(old, new),
            _ => false,
        }
    })
}

fn wrap<T: 'static>(compute: impl Fn() -> T + 'static) -> Compute {
    Rc::new(move || Rc::new(compute()) as Value)
}

fn downcast<T: 'static>(value: &Value) -> &T {
    value
        .downcast_ref::<T>()
        .expect("a reactive handle reads the type it was made with")
}

fn default_label<F>(kind: &str) -> Rc<str> {
    Rc::from(format!("{kind} {}", std::any::type_name::<F>()))
}

macro_rules! handle_traits {
    ($name:ident) => {
        impl<T> Clone for $name<T> {
            fn clone(&self) -> Self {
                *self
            }
        }

        impl<T> Copy for $name<T> {}

        impl<T> PartialEq for $name<T> {
            fn eq(&self, other: &Self) -> bool {
                self.id == other.id
            }
        }

        impl<T> Eq for $name<T> {}

        impl<T> std::hash::Hash for $name<T> {
            fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
                self.id.hash(state);
            }
        }

        impl<T> fmt::Debug for $name<T> {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                let label = with_runtime(|runtime| runtime.label(self.id));
                write!(formatter, "{}({label})", stringify!($name))
            }
        }
    };
}

/// A value that reports its reads and its writes -- or, once bound, follows
/// an expression.
///
/// Its declared type is `T`, and a write is held to it by the compiler: where
/// Python's `Reactive.__set__` checks a value against the annotation beside
/// the declaration and raises `ReactiveTypeError`, a value of another type
/// does not get as far as running.
///
/// ```compile_fail
/// use navkit::reactive::Reactive;
///
/// let width = Reactive::new(0i32);
/// width.set("wide");
/// ```
///
/// A type that admits `None` says so, as Python's `X | None` does, and a bound
/// value refuses every assignment alike -- it reports being bound, which no
/// change of type would cure:
///
/// ```
/// use navkit::reactive::{Reactive, ReactiveError};
///
/// let title = Reactive::new(Some("left".to_string()));
/// title.set(None);
/// let width = Reactive::new(0i32);
/// width.bind(|| 40);
/// assert!(matches!(width.try_set(80), Err(ReactiveError::Bound(_))));
/// ```
pub struct Reactive<T> {
    id: CellId,
    marker: PhantomData<fn() -> T>,
}

handle_traits!(Reactive);

/// Shorthand for [`Reactive::new`].
pub fn reactive<T: Clone + PartialEq + 'static>(value: T) -> Reactive<T> {
    Reactive::new(value)
}

impl<T: Clone + 'static> Reactive<T> {
    /// A value whose changes are told apart with `==`: assigning an equal
    /// value is no event.
    pub fn new(value: T) -> Reactive<T>
    where
        T: PartialEq,
    {
        Reactive::with_equal_fn(value, equal_by_partial_eq::<T>())
    }

    /// A value whose changes `equal` decides: it returns true when replacing
    /// the old value with the new one changes nothing observable.
    pub fn with_equal(value: T, equal: impl Fn(&T, &T) -> bool + 'static) -> Reactive<T> {
        Reactive::with_equal_fn(value, equal_by(equal))
    }

    fn with_equal_fn(value: T, equal: Equal) -> Reactive<T> {
        let id = with_runtime(|runtime| {
            runtime.insert(
                Rc::from("reactive"),
                Kind::Source,
                Some(Rc::new(value) as Value),
                None,
                equal,
            )
        });
        Reactive {
            id,
            marker: PhantomData,
        }
    }

    /// Name this value in error messages, such as `Panel.cursor`.
    pub fn named(self, label: &str) -> Self {
        with_runtime(|runtime| {
            if let Some(node) = runtime.cells.borrow_mut().get_mut(self.id) {
                node.label = Rc::from(label);
            }
        });
        self
    }

    /// The current value, subscribing whatever is being computed.
    pub fn get(&self) -> T {
        self.with(T::clone)
    }

    /// The current value without subscribing to it: what an effect uses to
    /// look at the value it is about to assign.
    pub fn get_untracked(&self) -> T {
        untracked(|| self.get())
    }

    /// Look at the current value without cloning it.
    pub fn with<R>(&self, call: impl FnOnce(&T) -> R) -> R {
        let value = with_runtime(|runtime| runtime.read(self.id, true));
        call(downcast::<T>(&value))
    }

    /// Assign a new value.  Panics while a binding is driving this value or
    /// when called from inside a computed; see [`Reactive::try_set`].
    pub fn set(&self, value: T) {
        if let Err(error) = self.try_set(value) {
            panic!("{error}");
        }
    }

    /// Assign a new value, or say why it may not be assigned.
    pub fn try_set(&self, value: T) -> Result<(), ReactiveError> {
        with_runtime(|runtime| runtime.write(self.id, Rc::new(value)))
    }

    /// Assign what `change` makes of the current value, read untracked.
    pub fn update(&self, change: impl FnOnce(&T) -> T) {
        let next = untracked(|| self.with(change));
        self.set(next);
    }

    /// Make this value follow `expression` from now on.
    ///
    /// This is what markup compiles to: `width: parent.width // 2` becomes a
    /// binding on that one widget.  The expression is not run until the value
    /// is read, so it may be attached before what it reads is in place.
    /// Binding again replaces the expression, but a plain assignment while a
    /// binding is live is an error rather than a silent override -- call
    /// [`Reactive::unbind`] to take the value back.
    ///
    /// Panics when called from inside a computed, as an assignment does; see
    /// [`Reactive::try_bind`].
    pub fn bind(&self, expression: impl Fn() -> T + 'static) {
        if let Err(error) = self.try_bind(expression) {
            panic!("{error}");
        }
    }

    /// [`Reactive::bind`], or say why the binding may not be installed.
    pub fn try_bind(&self, expression: impl Fn() -> T + 'static) -> Result<(), ReactiveError> {
        with_runtime(|runtime| {
            // Installing an expression changes the value as surely as
            // assigning one, so a computed may not do it either.
            runtime.check_writable(self.id)?;
            runtime.unlink(self.id);
            if let Some(node) = runtime.cells.borrow_mut().get_mut(self.id) {
                node.compute = Some(wrap(expression));
                node.state = State::Dirty;
            }
            runtime.notify(self.id);
            Ok(())
        })
    }

    /// Detach the binding, keeping the value it last produced.
    pub fn unbind(&self) {
        with_runtime(|runtime| {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                untracked(|| runtime.validate(self.id));
            }));
            runtime.unlink(self.id);
        });
    }

    /// True if an expression is driving this value.
    pub fn is_bound(&self) -> bool {
        with_runtime(|runtime| {
            runtime
                .cells
                .borrow()
                .get(self.id)
                .is_some_and(|node| node.compute.is_some())
        })
    }

    /// Take this value out of the graph.  Reading it afterwards panics.
    pub fn dispose(&self) {
        with_runtime(|runtime| runtime.dispose(self.id));
    }
}

/// A value derived from other reactive values.  It may not assign anything:
/// it is recomputed whenever something it read has changed and somebody asks
/// for the result, which may be in the middle of painting a frame.
///
/// A computed is never *bound* in the sense [`Reactive::is_bound`] and
/// [`Reactive::unbind`] mean -- it derives from its own function, not from an
/// expression attached to it -- so it has neither.  Python grew a run-time
/// refusal for both, because asking answered `True` for every computed and
/// unbinding left it frozen at its last value, deaf to its inputs for good;
/// here the question does not compile:
///
/// ```compile_fail
/// use navkit::reactive::{Computed, Reactive};
///
/// let a = Reactive::new(1);
/// let total = Computed::new(move || a.get() + 2);
/// total.unbind();
/// ```
///
/// ```compile_fail
/// use navkit::reactive::{Computed, Reactive};
///
/// let a = Reactive::new(1);
/// let total = Computed::new(move || a.get() + 2);
/// total.is_bound();
/// ```
///
/// Reading one without subscribing stays legitimate, as Python's `peek` does:
///
/// ```
/// use navkit::reactive::{Computed, Reactive};
///
/// let a = Reactive::new(1);
/// let total = Computed::new(move || a.get() + 2);
/// assert_eq!(total.get_untracked(), 3);
/// a.set(10);
/// assert_eq!(total.get(), 12);
/// ```
pub struct Computed<T> {
    id: CellId,
    marker: PhantomData<fn() -> T>,
}

handle_traits!(Computed);

/// Shorthand for [`Computed::new`].
pub fn computed<T: Clone + PartialEq + 'static, F: Fn() -> T + 'static>(compute: F) -> Computed<T> {
    Computed::new(compute)
}

impl<T: Clone + 'static> Computed<T> {
    /// A derived value whose changes are told apart with `==`.
    pub fn new<F: Fn() -> T + 'static>(compute: F) -> Computed<T>
    where
        T: PartialEq,
    {
        Computed::make(
            default_label::<F>("computed"),
            wrap(compute),
            equal_by_partial_eq::<T>(),
        )
    }

    /// A derived value whose changes `equal` decides.
    pub fn with_equal<F: Fn() -> T + 'static>(
        compute: F,
        equal: impl Fn(&T, &T) -> bool + 'static,
    ) -> Computed<T> {
        Computed::make(
            default_label::<F>("computed"),
            wrap(compute),
            equal_by(equal),
        )
    }

    fn make(label: Rc<str>, compute: Compute, equal: Equal) -> Computed<T> {
        let id = with_runtime(|runtime| {
            runtime.insert(label, Kind::Computed, None, Some(compute), equal)
        });
        Computed {
            id,
            marker: PhantomData,
        }
    }

    /// Name this value in error messages, such as `Panel.selected`.
    pub fn named(self, label: &str) -> Self {
        with_runtime(|runtime| {
            if let Some(node) = runtime.cells.borrow_mut().get_mut(self.id) {
                node.label = Rc::from(label);
            }
        });
        self
    }

    /// The current value, computing it if it is out of date.
    pub fn get(&self) -> T {
        self.with(T::clone)
    }

    pub fn get_untracked(&self) -> T {
        untracked(|| self.get())
    }

    /// Look at the current value without cloning it.
    pub fn with<R>(&self, call: impl FnOnce(&T) -> R) -> R {
        let value = with_runtime(|runtime| runtime.read(self.id, true));
        call(downcast::<T>(&value))
    }

    pub fn dispose(&self) {
        with_runtime(|runtime| runtime.dispose(self.id));
    }
}

/// A reaction that has to happen whether or not anybody reads a value.
///
/// Effects are the only eager part of the graph.  They are queued when a
/// dependency changes and run at a point the application chooses --
/// between dispatching a batch of events and painting the frame.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Effect {
    id: CellId,
}

impl fmt::Debug for Effect {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = with_runtime(|runtime| runtime.label(self.id));
        write!(formatter, "Effect({label})")
    }
}

/// React to changes with something a computed is not allowed to do.
///
/// `reaction` may assign reactive values, read the filesystem, or anything
/// else with a side effect.  It runs once now -- which is also how its
/// dependencies are discovered -- and afterwards whenever one of them
/// changes, at the next flush of the current scheduler.
pub fn effect<F: Fn() + 'static>(reaction: F) -> Effect {
    Effect::on(&Scheduler::current(), true, reaction)
}

impl Effect {
    /// An effect queued on `scheduler`.  With `immediate` false its first run
    /// waits for the next flush too.
    pub fn on<F: Fn() + 'static>(scheduler: &Scheduler, immediate: bool, reaction: F) -> Effect {
        let id = with_runtime(|runtime| {
            let order = runtime.next_order.get();
            runtime.next_order.set(order + 1);
            runtime.insert(
                default_label::<F>("effect"),
                Kind::Effect {
                    order,
                    scheduled: false,
                    scheduler: scheduler.clone(),
                },
                None,
                Some(wrap(reaction)),
                Rc::new(|_: &dyn Any, _: &dyn Any| true),
            )
        });
        if immediate {
            with_runtime(|runtime| runtime.run(id));
        } else {
            with_runtime(|runtime| runtime.schedule(id));
        }
        Effect { id }
    }

    /// Name this effect in error messages.
    pub fn named(self, label: &str) -> Self {
        with_runtime(|runtime| {
            if let Some(node) = runtime.cells.borrow_mut().get_mut(self.id) {
                node.label = Rc::from(label);
            }
        });
        self
    }

    /// Stop reacting.  Safe to call more than once.
    pub fn dispose(&self) {
        with_runtime(|runtime| runtime.dispose(self.id));
    }
}
