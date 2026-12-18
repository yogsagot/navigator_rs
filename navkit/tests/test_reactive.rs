//! Observable values: tracking, propagation, bindings and effects.
//!
//! Python declared reactive attributes on classes and stored one cell per
//! instance; here each value is its own handle, so "per instance" tests
//! become tests of two handles.  Python tests with no counterpart: a class
//! without `__dict__`, a mutable default shared between instances, assigning
//! a computed, binding a non-reactive attribute and a computed's docstring --
//! the type system rules each of them out, as it does naming an attribute by
//! a string or by another class's declaration (Python's `bind()` commit made
//! those errors; a handle names its own value).  Python's garbage-collection
//! tests become tests of `dispose()`.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use navkit::reactive::{
    Computed, Effect, Reactive, ReactiveError, Scheduler, effect, flush_effects, untracked,
};

/// Run `call`, expecting it to panic; return the panic message.
fn panic_message(call: impl FnOnce()) -> String {
    let payload = catch_unwind(AssertUnwindSafe(call)).expect_err("expected a panic");
    if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else if let Some(message) = payload.downcast_ref::<&str>() {
        message.to_string()
    } else {
        String::from("<non-text panic>")
    }
}

/// A counter shared with a closure.
fn counter() -> Rc<Cell<u32>> {
    Rc::new(Cell::new(0))
}

/// Two sources with the derived values a test needs, and a log of runs.
struct Sums {
    a: Reactive<i32>,
    b: Reactive<i32>,
    total: Computed<i32>,
    doubled: Computed<i32>,
    runs: Rc<RefCell<Vec<&'static str>>>,
}

fn sums() -> Sums {
    let (a, b) = (Reactive::new(1), Reactive::new(2));
    let runs = Rc::new(RefCell::new(Vec::new()));
    let log = runs.clone();
    let total = Computed::new(move || {
        log.borrow_mut().push("total");
        a.get() + b.get()
    });
    let log = runs.clone();
    let doubled = Computed::new(move || {
        log.borrow_mut().push("doubled");
        total.get() * 2
    });
    Sums {
        a,
        b,
        total,
        doubled,
        runs,
    }
}

// -- per-instance state -------------------------------------------------------

#[test]
fn each_value_keeps_its_own_state() {
    let (first, second) = (sums(), sums());
    second.a.set(100);
    assert_eq!((first.a.get(), second.a.get()), (1, 100));
    assert_eq!((first.total.get(), second.total.get()), (3, 102));
}

// -- laziness and memoisation -------------------------------------------------

#[test]
fn a_computed_is_not_run_until_it_is_read() {
    let sums = sums();
    sums.a.set(5);
    assert!(sums.runs.borrow().is_empty());
}

#[test]
fn reading_a_computed_twice_runs_it_once() {
    let sums = sums();
    sums.total.get();
    sums.total.get();
    assert_eq!(*sums.runs.borrow(), ["total"]);
}

#[test]
fn a_computed_is_run_again_after_its_source_changes() {
    let sums = sums();
    assert_eq!(sums.total.get(), 3);
    sums.a.set(5);
    assert_eq!(sums.total.get(), 7);
}

#[test]
fn a_computed_may_read_another_computed() {
    let sums = sums();
    assert_eq!(sums.doubled.get(), 6);
    sums.b.set(4);
    assert_eq!(sums.doubled.get(), 10);
}

// -- glitch freedom -----------------------------------------------------------

/// One source feeding two branches that meet again at the bottom.
fn diamond() -> (Reactive<i32>, Computed<i32>, Rc<Cell<u32>>) {
    let n = Reactive::new(1);
    let left = Computed::new(move || n.get() + 1);
    let right = Computed::new(move || n.get() * 2);
    let runs = counter();
    let count = runs.clone();
    let bottom = Computed::new(move || {
        count.set(count.get() + 1);
        left.get() + right.get()
    });
    (n, bottom, runs)
}

#[test]
fn a_diamond_dependency_recomputes_the_bottom_once() {
    let (n, bottom, runs) = diamond();
    bottom.get();
    runs.set(0);
    n.set(4);
    bottom.get();
    assert_eq!(runs.get(), 1);
}

#[test]
fn a_diamond_dependency_never_yields_a_half_updated_value() {
    let (n, bottom, _) = diamond();
    n.set(4);
    assert_eq!(bottom.get(), 13); // (4 + 1) + (4 * 2), both from the same n
}

// -- the equality guard -------------------------------------------------------

#[test]
fn assigning_an_equal_value_notifies_nobody() {
    let sums = sums();
    assert_eq!(sums.total.get(), 3);
    sums.runs.borrow_mut().clear();
    sums.a.set(1);
    assert_eq!(sums.total.get(), 3);
    assert!(sums.runs.borrow().is_empty());
}

#[test]
fn a_computed_that_returns_an_equal_value_stops_the_propagation() {
    let n = Reactive::new(1);
    let capped = Computed::new(move || n.get().min(3));
    let runs = counter();
    let count = runs.clone();
    let below = Computed::new(move || {
        count.set(count.get() + 1);
        capped.get() * 10
    });
    n.set(5);
    assert_eq!(below.get(), 30);
    runs.set(0);
    n.set(7); // capped is still 3, so nothing below it can have moved
    assert_eq!(below.get(), 30);
    assert_eq!(runs.get(), 0);
}

#[test]
fn a_custom_equality_predicate_is_honoured() {
    let n = Reactive::with_equal(0.0_f64, |old, new| old.round() == new.round());
    let runs = counter();
    let count = runs.clone();
    let doubled = Computed::new(move || {
        count.set(count.get() + 1);
        n.get() * 2.0
    });
    doubled.get();
    n.set(0.1); // rounds to the same integer, so it is not a change
    doubled.get();
    assert_eq!(runs.get(), 1);
}

// -- the tracking stack -------------------------------------------------------

#[test]
fn an_outer_computed_still_tracks_reads_made_after_an_inner_one() {
    let (a, b) = (Reactive::new(1), Reactive::new(10));
    let inner = Computed::new(move || a.get());
    let outer = Computed::new(move || inner.get() + b.get()); // b is read after inner returns
    assert_eq!(outer.get(), 11);
    b.set(20);
    assert_eq!(outer.get(), 21);
}

#[test]
fn untracked_reads_create_no_dependency() {
    let a = Reactive::new(1);
    let runs = counter();
    let count = runs.clone();
    let shy = Computed::new(move || {
        count.set(count.get() + 1);
        untracked(|| a.get())
    });
    assert_eq!(shy.get(), 1);
    a.set(5);
    assert_eq!(shy.get(), 1); // still the memoised value
    assert_eq!(runs.get(), 1);
}

#[test]
fn untracked_nests_inside_a_tracked_computation() {
    let (a, b) = (Reactive::new(1), Reactive::new(10));
    let some = Computed::new(move || {
        let hidden = untracked(|| a.get());
        hidden + b.get() // tracking resumes for b
    });
    assert_eq!(some.get(), 11);
    a.set(100);
    assert_eq!(some.get(), 11);
    b.set(20);
    assert_eq!(some.get(), 120);
}

#[test]
fn get_untracked_reads_without_subscribing() {
    let a = Reactive::new(1);
    let shy = Computed::new(move || a.get_untracked());
    assert_eq!(shy.get(), 1);
    a.set(5);
    assert_eq!(shy.get(), 1);
}

// -- dynamic dependencies -----------------------------------------------------

#[test]
fn a_dependency_that_is_no_longer_read_stops_triggering_recomputation() {
    let flag = Reactive::new(true);
    let (a, b) = (Reactive::new(1), Reactive::new(2));
    let runs = counter();
    let count = runs.clone();
    let chosen = Computed::new(move || {
        count.set(count.get() + 1);
        if flag.get() { a.get() } else { b.get() }
    });
    assert_eq!(chosen.get(), 1);
    flag.set(false);
    assert_eq!(chosen.get(), 2);
    runs.set(0);
    a.set(99); // the true branch is no longer taken
    assert_eq!(chosen.get(), 2);
    assert_eq!(runs.get(), 0);
}

// -- cycles -------------------------------------------------------------------

#[test]
fn a_computed_that_reads_itself_panics_instead_of_recursing() {
    let slot: Rc<Cell<Option<Computed<i32>>>> = Rc::new(Cell::new(None));
    let me = slot.clone();
    let tail = Computed::new(move || me.get().map_or(0, |tail| tail.get() + 1)).named("Snake.tail");
    slot.set(Some(tail));
    let message = panic_message(|| {
        tail.get();
    });
    assert!(message.contains("CycleError"), "{message}");
    assert!(message.contains("Snake.tail"), "{message}");
}

#[test]
fn effects_that_keep_rescheduling_each_other_are_reported_as_a_cycle() {
    let scheduler = Scheduler::with_max_passes(10);
    let (p, q) = (Reactive::new(0), Reactive::new(0));
    Effect::on(&scheduler, true, move || q.set(p.get() + 1));
    Effect::on(&scheduler, true, move || p.set(q.get() + 1));
    let message = panic_message(|| scheduler.flush());
    assert!(message.contains("CycleError"), "{message}");
}

// -- errors and purity --------------------------------------------------------

#[test]
fn a_panic_inside_a_computed_reaches_the_reader() {
    let n = Reactive::new(0);
    let ratio = Computed::new(move || 100 / n.get());
    let message = panic_message(|| {
        ratio.get();
    });
    assert!(message.contains("divide by zero"), "{message}");
}

#[test]
fn a_failed_computed_recovers_when_its_dependency_changes() {
    let n = Reactive::new(0);
    let ratio = Computed::new(move || 100 / n.get());
    panic_message(|| {
        ratio.get();
    });
    n.set(4);
    assert_eq!(ratio.get(), 25);
}

#[test]
fn a_computed_may_not_assign_a_reactive_value() {
    let n = Reactive::new(0).named("Impure.n");
    let sneaky = Computed::new(move || n.set(1)).named("Impure.sneaky");
    let message = panic_message(|| sneaky.get());
    assert!(message.contains("may not assign"), "{message}");
    assert!(
        message.contains("Impure.sneaky") && message.contains("Impure.n"),
        "{message}"
    );
}

#[test]
fn try_set_reports_a_refused_assignment() {
    let n = Reactive::new(0).named("Impure.n");
    let refused = Computed::new(move || n.try_set(1));
    assert!(matches!(
        refused.get(),
        Err(ReactiveError::ComputedWrite { .. })
    ));
}

// -- bindings -----------------------------------------------------------------

/// The smallest thing that can be sized in terms of its parent.
#[derive(Clone, Copy, PartialEq)]
struct Node {
    parent: Reactive<Option<Node>>,
    width: Reactive<i32>,
}

fn node() -> Node {
    Node {
        parent: Reactive::new(None),
        width: Reactive::new(0).named("Node.width"),
    }
}

/// `width: parent.width // 2`, as markup will write it.
fn half_of_parent(child: Node) {
    child.width.bind(move || {
        child
            .parent
            .get()
            .expect("an orphan has no parent")
            .width
            .get()
            / 2
    });
}

#[test]
fn a_binding_attached_at_runtime_drives_the_value() {
    let (root, child) = (node(), node());
    root.width.set(80);
    child.parent.set(Some(root));
    half_of_parent(child);
    assert_eq!(child.width.get(), 40);
    root.width.set(100);
    assert_eq!(child.width.get(), 50);
}

#[test]
fn only_one_value_is_affected_by_a_binding() {
    let (root, bound, plain) = (node(), node(), node());
    root.width.set(80);
    bound.parent.set(Some(root));
    plain.parent.set(Some(root));
    half_of_parent(bound);
    assert_eq!((bound.width.get(), plain.width.get()), (40, 0));
}

#[test]
fn a_binding_can_be_attached_before_the_expression_can_run() {
    // The expression is not called until somebody reads the value.
    let child = node();
    let divisor = Reactive::new(0);
    child.width.bind(move || 1 / divisor.get());
    let message = panic_message(|| {
        child.width.get();
    });
    assert!(message.contains("divide by zero"), "{message}");
}

#[test]
fn assigning_over_a_binding_is_refused() {
    let child = node();
    child.width.bind(|| 7);
    let error = child.width.try_set(5).expect_err("refused");
    assert!(error.to_string().contains("unbind"), "{error}");
    let message = panic_message(|| child.width.set(5));
    assert!(message.contains("unbind"), "{message}");
}

#[test]
fn unbind_freezes_the_last_value() {
    let (root, child) = (node(), node());
    root.width.set(80);
    child.parent.set(Some(root));
    half_of_parent(child);
    assert_eq!(child.width.get(), 40);
    child.width.unbind();
    root.width.set(1000);
    assert_eq!(child.width.get(), 40);
    child.width.set(5); // and the value is writable again
    assert_eq!(child.width.get(), 5);
}

#[test]
fn a_rebind_replaces_the_previous_expression() {
    let child = node();
    child.width.bind(|| 7);
    child.width.bind(|| 9);
    assert_eq!(child.width.get(), 9);
}

#[test]
fn is_bound_reports_whether_an_expression_is_driving_the_value() {
    let child = node();
    assert!(!child.width.is_bound());
    child.width.bind(|| 7);
    assert!(child.width.is_bound());
    child.width.unbind();
    assert!(!child.width.is_bound());
}

#[test]
fn a_binding_is_re_evaluated_when_the_parent_changes() {
    let (first, second, child) = (node(), node(), node());
    first.width.set(80);
    second.width.set(40);
    child.parent.set(Some(first));
    half_of_parent(child);
    assert_eq!(child.width.get(), 40);
    child.parent.set(Some(second));
    assert_eq!(child.width.get(), 20);
}

#[test]
fn a_binding_on_an_orphan_resolves_once_it_is_parented() {
    let (root, child) = (node(), node());
    root.width.set(80);
    half_of_parent(child);
    let message = panic_message(|| {
        child.width.get();
    });
    assert!(message.contains("orphan"), "{message}");
    child.parent.set(Some(root));
    assert_eq!(child.width.get(), 40);
}

#[test]
fn a_computed_may_not_install_a_binding() {
    let a = Reactive::new(1);
    let target = Reactive::new(0).named("Sneak.target");
    let impure = Computed::new(move || {
        target.bind(|| 5);
        a.get()
    })
    .named("Sneak.impure");
    let message = panic_message(|| {
        impure.get();
    });
    assert!(message.contains("may not assign"), "{message}");
    assert!(!target.is_bound());
}

#[test]
fn try_bind_reports_a_refused_binding() {
    let target = Reactive::new(0);
    let refused = Computed::new(move || target.try_bind(|| 5));
    assert!(matches!(
        refused.get(),
        Err(ReactiveError::ComputedWrite { .. })
    ));
}

// -- effects ------------------------------------------------------------------

/// A source and an effect on `scheduler` that records every value it saw.
fn watched(
    scheduler: &Scheduler,
    immediate: bool,
) -> (Reactive<i32>, Rc<RefCell<Vec<i32>>>, Effect) {
    let n = Reactive::new(0);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let handle = Effect::on(scheduler, immediate, move || log.borrow_mut().push(n.get()));
    (n, seen, handle)
}

#[test]
fn an_effect_runs_once_when_it_is_created() {
    let n = Reactive::new(0);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    effect(move || log.borrow_mut().push(n.get()));
    assert_eq!(*seen.borrow(), [0]);
}

#[test]
fn an_effect_does_not_run_again_until_the_scheduler_is_flushed() {
    let scheduler = Scheduler::new();
    let (n, seen, _) = watched(&scheduler, true);
    n.set(1);
    assert_eq!(*seen.borrow(), [0]);
    scheduler.flush();
    assert_eq!(*seen.borrow(), [0, 1]);
}

#[test]
fn a_burst_of_writes_runs_an_effect_once() {
    let scheduler = Scheduler::new();
    let (n, seen, _) = watched(&scheduler, true);
    n.set(1);
    n.set(2);
    n.set(3);
    scheduler.flush();
    assert_eq!(*seen.borrow(), [0, 3]);
}

#[test]
fn effects_run_in_the_order_they_were_created() {
    let scheduler = Scheduler::new();
    let n = Reactive::new(0);
    let order = Rc::new(RefCell::new(Vec::new()));
    let log = order.clone();
    Effect::on(&scheduler, true, move || {
        n.get();
        log.borrow_mut().push("first");
    });
    let log = order.clone();
    Effect::on(&scheduler, true, move || {
        n.get();
        log.borrow_mut().push("second");
    });
    order.borrow_mut().clear();
    n.set(1);
    scheduler.flush();
    assert_eq!(*order.borrow(), ["first", "second"]);
}

#[test]
fn an_effect_scheduled_by_another_effect_runs_in_the_same_flush() {
    let scheduler = Scheduler::new();
    let (a, b) = (Reactive::new(0), Reactive::new(0));
    let seen = Rc::new(RefCell::new(Vec::new()));
    Effect::on(&scheduler, true, move || b.set(a.get() * 2));
    let log = seen.clone();
    Effect::on(&scheduler, true, move || log.borrow_mut().push(b.get()));
    seen.borrow_mut().clear();
    a.set(5);
    scheduler.flush();
    assert_eq!(*seen.borrow(), [10]);
}

#[test]
fn an_effect_may_assign_something_it_reads_without_re_running_itself() {
    let scheduler = Scheduler::new();
    let cursor = Reactive::new(0);
    let runs = counter();
    let count = runs.clone();
    Effect::on(&scheduler, true, move || {
        count.set(count.get() + 1);
        cursor.set(cursor.get().min(3));
    });
    cursor.set(10);
    scheduler.flush();
    assert_eq!((cursor.get(), runs.get()), (3, 2));
}

#[test]
fn a_disposed_effect_stops_running() {
    let scheduler = Scheduler::new();
    let (n, seen, handle) = watched(&scheduler, true);
    handle.dispose();
    n.set(1);
    scheduler.flush();
    assert_eq!(*seen.borrow(), [0]);
}

#[test]
fn an_effect_can_be_created_without_running_it() {
    let scheduler = Scheduler::new();
    let (_, seen, _) = watched(&scheduler, false);
    assert!(seen.borrow().is_empty());
    scheduler.flush();
    assert_eq!(*seen.borrow(), [0]);
}

#[test]
fn a_failing_effect_reaches_the_caller_of_flush() {
    let scheduler = Scheduler::new();
    watched(&scheduler, true);
    Effect::on(&scheduler, false, || panic!("no"));
    let message = panic_message(|| scheduler.flush());
    assert_eq!(message, "no");
}

#[test]
fn effects_use_the_current_scheduler_by_default() {
    let n = Reactive::new(0);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    effect(move || log.borrow_mut().push(n.get()));
    n.set(1);
    assert!(Scheduler::current().pending());
    flush_effects();
    assert_eq!(*seen.borrow(), [0, 1]);
}

#[test]
fn clear_drops_queued_work() {
    let scheduler = Scheduler::new();
    let (n, seen, _) = watched(&scheduler, true);
    n.set(1);
    scheduler.clear();
    scheduler.flush();
    assert_eq!(*seen.borrow(), [0]);
    assert!(!scheduler.pending());
}

// -- lifetimes ----------------------------------------------------------------

#[test]
fn a_disposed_dependent_does_not_break_a_later_write() {
    let (root, child) = (node(), node());
    root.width.set(80);
    child.parent.set(Some(root));
    half_of_parent(child);
    child.width.get();
    child.width.dispose();
    root.width.set(100); // must not panic
    assert_eq!(root.width.get(), 100);
}

#[test]
fn an_effect_disposed_while_queued_is_skipped_by_the_flush() {
    let scheduler = Scheduler::new();
    let (n, seen, handle) = watched(&scheduler, true);
    n.set(1);
    handle.dispose();
    scheduler.flush(); // must not panic
    assert!(!scheduler.pending());
    assert_eq!(*seen.borrow(), [0]);
}

#[test]
fn reading_a_disposed_value_panics() {
    let n = Reactive::new(0);
    n.dispose();
    let message = panic_message(|| {
        n.get();
    });
    assert!(message.contains("disposed"), "{message}");
}
