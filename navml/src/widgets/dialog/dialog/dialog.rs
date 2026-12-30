//! The handlers behind `dialog.nml`.
//!
//! Two things worth reading this file for.
//!
//! **Which child spoke is never asked.**  The generated half wires each id'd
//! child to an `on_<id>_<event>` method of [`DialogEvents`], so the question
//! is answered by the time this file runs.  `ok` overrides its stub; a button
//! a later revision adds without one falls through to this widget's own
//! `on_custom_event`, which is still reached and still free to catch it.
//!
//! **A handler starts a dialog; it does not wait for one.**
//! [`Dialog::execute`] returns when the dialog closes, and it must be run in
//! a task started with [`Tree::spawn`] rather than awaited inside a handler.
//! The loop awaits each event's handling and only then paints, so a handler
//! that waits is holding the event queue's only consumer: the dialog is never
//! drawn, the key that would dismiss it is never dispatched, and the terminal
//! is frozen with the old frame on it.  Measured, not reasoned -- and
//! `execute` refuses outright rather than hanging
//! ([`navkit::application::is_dispatching`]).
//!
//! **Its commands are instance handlers.**  The keys are the markup's
//! `keys:` block; Enter's `Default` presses the default button, and the
//! button's click comes back here through the generated wiring.  A widget is
//! out of the tree while its own `on_custom_event` runs, so the click would
//! find no dialog to come back to; the handlers [`Tree::set_handler`] gives
//! the dialog run with it in place -- the same reason [`Modal`] gives for its
//! shortcut walk.  Alt+letter is not in the table and is still `Modal`'s:
//! which letters mean anything depends on the captions of whatever controls
//! the dialog holds, and a table is fixed when the type is.

use crate::widgets::dialog::history::History;
use std::any::Any;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use navkit::application::{Waker, is_dispatching};
use navkit::commands::{Binding, Command, binding};
use navkit::events::{ClickOutsideEvent, CustomEvent, MouseClickEvent};
use navkit::reactive::Reactive;
use navkit::screen::Surface;
use navkit::widget::{Geometry, find_mut};
use navkit::{Frame, Handled, Tree, Widget, WidgetId, handled};
use tokio::sync::oneshot;

use crate::component::Component;
use crate::widgets::dialog::button::{Button, ClickEvent};
use crate::widgets::dialog::commands::{Cancel, Default, SelectNext, SelectPrevious};
use crate::widgets::dialog::modal::Modal;
use crate::widgets::window::window::{AskToClose, MustAsk};

mod dialog_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/dialog/dialog_nml.rs"
    ));
}

pub use dialog_nml::{DialogEvents, DialogMarkup};

/// What a dialog answered: nothing is a cancel, anything else what OK meant.
///
/// Python's is any object.  Here it is shared, so that the dialog's `result`
/// can keep it while `execute` hands it on, and `Send`, because the dialog is
/// shown by a closure the task sends to the loop -- which is also how the
/// answer's channel gets there.  Two answers are equal when they are the same
/// one, which is all the reactive layer asks.
#[derive(Clone, Default)]
pub struct Answer(Option<Arc<dyn Any + Send + Sync>>);

impl Answer {
    /// A cancel: Python's `None`.
    pub const CANCEL: Answer = Answer(None);

    pub fn of(value: impl Any + Send + Sync) -> Answer {
        Answer(Some(Arc::new(value)))
    }

    pub fn is_cancel(&self) -> bool {
        self.0.is_none()
    }

    /// The `T` the answer holds, if it holds one: `answer.get::<String>()`.
    pub fn get<T: 'static>(&self) -> Option<&T> {
        self.0.as_deref()?.downcast_ref::<T>()
    }
}

impl PartialEq for Answer {
    fn eq(&self, other: &Answer) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(one), Some(other)) => Arc::ptr_eq(one, other),
            _ => false,
        }
    }
}

impl fmt::Debug for Answer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.0, self.get::<bool>(), self.get::<String>()) {
            (None, _, _) => formatter.write_str("Answer::CANCEL"),
            (_, Some(flag), _) => write!(formatter, "Answer({flag})"),
            (_, _, Some(text)) => write!(formatter, "Answer({text:?})"),
            _ => formatter.write_str("Answer(..)"),
        }
    }
}

/// Why [`Dialog::execute`] showed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogError {
    /// Awaited from inside a handler, which would freeze the terminal.
    AwaitedFromHandler,
    /// No application is running, so nothing would ever paint it.
    NoApplication,
    /// The dialog is already waiting for an answer; the type is named.
    AlreadyShowing(String),
}

impl fmt::Display for DialogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DialogError::AwaitedFromHandler => formatter.write_str(
                "Dialog::execute() cannot be awaited from an event handler: the handler holds \
                 the event loop that would paint the dialog and deliver its keys, so nothing \
                 would happen.  Start it with tree.spawn(..) and let the handler return.",
            ),
            DialogError::NoApplication => {
                formatter.write_str("a dialog needs an application to be shown in")
            }
            DialogError::AlreadyShowing(name) => write!(formatter, "{name} is already showing"),
        }
    }
}

impl std::error::Error for DialogError {}

/// The dialog that closed, and what it answered.
type Closed = Result<(WidgetId, Answer), DialogError>;

/// Whether OK may close a dialog, asked with the tree: see
/// [`Dialog::set_valid`].
pub type Validator = Box<dyn Fn(&mut Tree) -> bool>;

/// A modal window with an OK and a Cancel, and an answer.
pub struct Dialog {
    pub markup: DialogMarkup,
    /// What OK meant, readable while the dialog is still up.  A *state*, so
    /// reactive; [`Dialog::execute`]'s answer is this at the moment it
    /// closed, and `None` means cancelled.
    pub result: Reactive<Answer>,
    /// Where the answer goes while [`Dialog::execute`] waits for it.
    pending: Option<oneshot::Sender<Closed>>,
    /// What OK means here, if a derived dialog said; see
    /// [`Dialog::set_accept`].
    accept: Option<Box<dyn Fn() -> Answer>>,
    /// Whether OK may close the dialog, if a derived dialog said; see
    /// [`Dialog::set_valid`].
    valid: Option<Validator>,
    /// Whether dismissing must ask first, and the asking; see
    /// [`Dialog::set_close_question`].
    close_question: Option<(MustAsk, AskToClose)>,
}

impl std::ops::Deref for Dialog {
    type Target = DialogMarkup;

    fn deref(&self) -> &DialogMarkup {
        &self.markup
    }
}

impl Dialog {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, Dialog::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> Dialog {
        let base = Modal::build(tree, id, geometry);
        let mut markup = DialogMarkup::build(tree, id, base);
        // The tree puts this dialog's buttons first, for `focus_order`'s
        // reason; an Alt+letter asks them last.
        markup.base.shortcuts_last = vec![markup.ok, markup.no, markup.cancel, markup.info];
        tree.set_handler::<Cancel, _>(id, move |tree, _| {
            Dialog::with(tree, id, |dialog, tree| dialog.request_close(id, tree));
            handled(true)
        });
        tree.set_handler::<Default, _>(id, move |tree, _| {
            Box::pin(Dialog::press_default(tree, id))
        });
        tree.set_handler::<SelectNext, _>(id, |tree, _| {
            tree.focus_next(false);
            handled(true)
        });
        tree.set_handler::<SelectPrevious, _>(id, |tree, _| {
            tree.focus_next(true);
            handled(true)
        });
        // A click past the dialog is its Esc, where the dialog says so: asked
        // as the Cancel command from where the keyboard is, exactly as the
        // key asks it, so a dialog that answers Cancel its own way -- or
        // refuses it -- does the same for the click.
        let close_on_outside_click = markup.close_on_outside_click;
        tree.set_handler::<ClickOutsideEvent, _>(id, move |tree, _| {
            if !close_on_outside_click.get_untracked() {
                return handled(false);
            }
            Box::pin(async move {
                tree.run_command(&binding(Cancel)).await;
                true
            })
        });
        Dialog {
            markup,
            result: Reactive::new(Answer::CANCEL).named("Dialog.result"),
            pending: None,
            accept: None,
            valid: None,
            close_question: None,
        }
    }

    /// The modal this dialog is built on: its title, whether it closes.
    pub fn modal(&self) -> &Modal {
        &self.markup.base
    }

    // -- running it ---------------------------------------------------------

    /// Show the dialog `make` builds, and answer when it closes.
    ///
    /// Run it in a task started with [`Tree::spawn`], never with a bare
    /// `.await` inside a handler -- the module documentation says why, and
    /// the first line here refuses the mistake instead of hanging.  `make`
    /// runs on the loop, with the tree: a task cannot hold the tree, so the
    /// dialog is built where it is shown, and taken out of the arena again
    /// once it has answered.
    pub async fn execute(
        waker: &Waker,
        make: impl FnOnce(&mut Tree) -> WidgetId + Send + 'static,
    ) -> Result<Answer, DialogError> {
        if is_dispatching() {
            return Err(DialogError::AwaitedFromHandler);
        }
        let (sender, receiver) = oneshot::channel::<Closed>();
        waker.call(move |context| {
            let tree = &mut context.tree;
            let id = make(tree);
            if tree.root().is_none() {
                let _ = sender.send(Err(DialogError::NoApplication));
                return;
            }
            let dialog = tree.find_mut::<Dialog>(id).expect("execute shows a Dialog");
            if dialog.pending.is_some() {
                let name = tree.geometry(id).type_names()[0].to_string();
                let _ = sender.send(Err(DialogError::AlreadyShowing(name)));
                return;
            }
            dialog.pending = Some(sender);
            tree.overlay(id);
        });
        // A dropped sender means the loop never ran the call.
        let (id, answer) = receiver.await.map_err(|_| DialogError::NoApplication)??;
        // Taken down once the answer is out, as Python's `finally` does.
        waker.call(move |context| context.tree.discard(id));
        Ok(answer)
    }

    /// Answer with `result` and come down.
    pub fn close(&mut self, id: WidgetId, tree: &mut Tree, result: Answer) {
        self.result.set(result.clone());
        match self.pending.take() {
            Some(pending) => {
                let _ = pending.send(Ok((id, result)));
            }
            // Shown without `execute` -- by `overlay` directly, say.
            None => Modal::close(id, tree),
        }
    }

    // -- dismissing ----------------------------------------------------------

    /// Say what dismissing needs first: Python's overridden `must_ask` and
    /// `ask_to_close`, `Valid(cmCancel)`, as [`Dialog::set_accept`] stands
    /// for `accept`.  `must_ask` is asked synchronously, with the tree, so a
    /// dialog with nothing to lose still comes down in one call; `ask` runs
    /// in a task, so it may show a dialog of its own, and answers whether
    /// the dialog may go.  Unset, a dialog never asks.
    pub fn set_close_question(
        &mut self,
        must_ask: impl Fn(&Tree) -> bool + 'static,
        ask: impl Fn(Waker) -> Pin<Box<dyn Future<Output = bool>>> + Send + Sync + 'static,
    ) {
        self.close_question = Some((Rc::new(must_ask), Arc::new(ask)));
    }

    /// Whether dismissing needs the dialog's say first.
    pub fn must_ask(&self, tree: &Tree) -> bool {
        self.close_question
            .as_ref()
            .is_some_and(|(must_ask, _)| must_ask(tree))
    }

    /// Dismiss as the user asked to -- Esc, the close icon, a click outside:
    /// at once, or after the close question.  [`Dialog::close`] stays the
    /// unconditional one.  Neither OK nor the Cancel button comes here: a
    /// press on Cancel is the answer itself, and asking whether it was meant
    /// would be asking twice.
    pub fn request_close(&mut self, id: WidgetId, tree: &mut Tree) {
        let ask = match &self.close_question {
            Some((must_ask, ask)) if must_ask(tree) => ask.clone(),
            _ => {
                self.close(id, tree, Answer::CANCEL);
                return;
            }
        };
        // Started, not awaited: a handler that waited on a dialog would hold
        // the loop the question's keys arrive on.
        let Some(waker) = tree.waker() else {
            return;
        };
        let _ = tree.spawn(async move {
            if !ask(waker.clone()).await {
                return;
            }
            waker.call(move |context| {
                let tree = &mut context.tree;
                if tree.contains(id) && tree.parent(id).is_some() {
                    Dialog::with(tree, id, |dialog, tree| {
                        dialog.close(id, tree, Answer::CANCEL)
                    });
                }
            });
        });
    }

    /// Remember every line in dialog `id` that has a history button.
    ///
    /// What accepting a dialog did in Turbo Vision, by its `cmRecordHistory`
    /// broadcast.  Cancelling records nothing, so a mistyped name abandoned
    /// with Esc does not come back to be picked.
    pub fn record_history(id: WidgetId, tree: &Tree) {
        let mut stack = tree.children(id).to_vec();
        while let Some(widget) = stack.pop() {
            if let Some(handle) = History::handle_of(tree, widget) {
                handle.record(tree);
            }
            stack.extend(tree.children(widget).iter().copied());
        }
    }

    /// What OK means.  `true` unless a derived dialog says otherwise.
    pub fn accept(&self) -> Answer {
        match &self.accept {
            Some(accept) => accept(),
            None => Answer::of(true),
        }
    }

    /// Say what OK means: Python's overridden `accept()`.  A dialog built on
    /// this one calls it from its own `build`, closing over the cells it
    /// reads -- a base cannot call a method its embedder defines.
    pub fn set_accept(&mut self, accept: impl Fn() -> Answer + 'static) {
        self.accept = Some(Box::new(accept));
    }

    /// Whether OK may close the dialog: Turbo Vision's `Valid(cmOK)`.
    ///
    /// True unless a derived dialog finds something it cannot accept -- a
    /// date that is not one, say -- in which case it says so itself and the
    /// dialog stays up with what the user typed still in it.
    pub fn valid(&self, tree: &mut Tree) -> bool {
        match &self.valid {
            Some(valid) => valid(tree),
            None => true,
        }
    }

    /// Say whether OK may close the dialog: Python's overridden `valid()`,
    /// as [`Dialog::set_accept`] is `accept()`.  The dialog is out of the
    /// tree while it is asked, so the closure reads its own cells.
    pub fn set_valid(&mut self, valid: impl Fn(&mut Tree) -> bool + 'static) {
        self.valid = Some(Box::new(valid));
    }

    // -- focus --------------------------------------------------------------

    /// This dialog's own buttons, left to right.  Named rather than listed
    /// inline so that a derived dialog adding a fourth button can say so in
    /// one place.
    pub fn buttons_row(&self) -> [WidgetId; 4] {
        [self.ok, self.no, self.cancel, self.info]
    }

    /// The button Enter presses, wherever the focus is.
    pub fn default_button(tree: &Tree, id: WidgetId) -> Option<WidgetId> {
        Modal::controls(tree, id).into_iter().find(|&control| {
            tree.find::<Button>(control)
                .is_some_and(|button| button.default.get())
        })
    }

    // -- keys ---------------------------------------------------------------

    /// Run `call` on the dialog `id` is, or is built on, with the tree.
    fn with<R>(
        tree: &mut Tree,
        id: WidgetId,
        call: impl FnOnce(&mut Dialog, &mut Tree) -> R,
    ) -> Option<R> {
        let mut taken = tree.lift_widget(id)?;
        let result = find_mut::<Dialog>(&mut *taken).map(|dialog| call(dialog, tree));
        tree.restore_widget(id, taken);
        result
    }

    /// Enter: press the default button, wherever the focus is.
    pub async fn press_default(tree: &mut Tree, id: WidgetId) -> bool {
        let Some(button) = Dialog::default_button(tree, id) else {
            return false;
        };
        let Some(mut taken) = tree.lift_widget(button) else {
            return false;
        };
        let claimed = match find_mut::<Button>(&mut *taken) {
            Some(found) => found.press(button, tree).await,
            None => false,
        };
        tree.restore_widget(button, taken);
        claimed
    }

    // -- what the buttons mean ----------------------------------------------

    /// Reached from `dialog.nml`'s one `on_click:` line.
    ///
    /// Deliberately not an `on_*`: that prefix means navkit found the method
    /// for an event, and this one was found by a line of markup.  A markup
    /// handler is one line and always consumes, so everything the line
    /// cannot say lives here -- and it returns nothing, because the generated
    /// handler supplies the `true`.
    pub async fn show_info(&mut self, _event: &ClickEvent) {
        self.prompt
            .set("Enter accepts, Escape dismisses.".to_string());
    }
}

impl DialogEvents for Dialog {
    /// `ok` was clicked, and the generated half said so by name.
    async fn on_ok_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        if !self.valid(tree) {
            return true;
        }
        Dialog::record_history(id, tree);
        let answer = self.accept();
        self.close(id, tree, answer);
        true
    }

    /// *No* of `yes-no-cancel` and `yes-no`: an answer, and a different one
    /// from Cancel's.
    async fn on_no_click(&mut self, id: WidgetId, tree: &mut Tree, _event: &ClickEvent) -> bool {
        self.close(id, tree, Answer::of(false));
        true
    }
}

impl Widget for Dialog {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    fn base(&self) -> Option<&dyn Widget> {
        Some(&self.markup.base)
    }

    fn base_mut(&mut self) -> Option<&mut dyn Widget> {
        Some(&mut self.markup.base)
    }

    fn keys(&self) -> Vec<(&'static str, Binding)> {
        DialogMarkup::keys()
    }

    /// Enter needs a default button to press.
    fn enables(&self, id: WidgetId, tree: &Tree, command: &dyn Command) -> bool {
        if (command as &dyn Any).is::<Default>() {
            return Dialog::default_button(tree, id).is_some();
        }
        true
    }

    /// The tab order, with this dialog's own buttons last.
    ///
    /// A derived dialog's `build` calls this one's first, so its controls
    /// are built after these buttons and land after them in the tree --
    /// which would open every derived dialog with the focus on OK and run
    /// Tab backwards.  One override fixes both, because the focus claim
    /// reads the first of this list and Tab reads the same list.
    fn focus_order(&self, order: Vec<WidgetId>) -> Vec<WidgetId> {
        let mine: Vec<WidgetId> = self
            .buttons_row()
            .into_iter()
            .filter(|button| order.contains(button))
            .collect();
        let mut order: Vec<WidgetId> = order.into_iter().filter(|id| !mine.contains(id)).collect();
        order.extend(mine);
        order
    }

    /// Answer anyway, if something else took the dialog out of the tree.
    ///
    /// A replaced root or an ancestor going with it leaves whoever is
    /// awaiting [`Dialog::execute`] owed an answer, and `None` is the same
    /// answer a cancel gives.
    fn unmounting(&mut self, id: WidgetId, _tree: &mut Tree) {
        if let Some(pending) = self.pending.take() {
            let _ = pending.send(Ok((id, Answer::CANCEL)));
        }
    }

    /// Any click a more specific handler did not claim.
    ///
    /// Which is `cancel`, whose generated stub declines, and would be any
    /// button a later revision of the markup adds without a handler.  The
    /// specific hook does not take the general one away; it sits in front
    /// of it, the same order an emitted event already walks in -- and
    /// dismissing is the right thing for a button this widget has not been
    /// told about.  It closes without [`Dialog::must_ask`]: pressing Cancel
    /// already says the changes are to go, where Esc and the close icon may
    /// be a slip.
    fn on_custom_event<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a dyn CustomEvent,
    ) -> Handled<'a> {
        if event.downcast_ref::<ClickEvent>().is_none() {
            return handled(false);
        }
        self.close(id, tree, Answer::CANCEL);
        handled(true)
    }

    /// The close icon, which answers as a cancel does.
    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        let frame = tree.frame(id);
        if self.modal().hits_close(&frame, event) {
            self.request_close(id, tree);
            return handled(true);
        }
        handled(false)
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        self.modal().paint(frame, surface);
    }

    fn type_names(&self) -> Vec<&'static str> {
        DialogMarkup::TYPE_NAMES.to_vec()
    }
}
