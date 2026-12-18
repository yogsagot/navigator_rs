// navml: generated
//
// Generated from `dialog.nml`.  Do not edit: edit the markup and rebuild.
//
// (Written by hand until the parser and the code generator exist, as a
// stand-in for what build.rs will emit.)  The document's `use` lines are
// copied verbatim; see `button_nml.rs`.
//
// The event a child emits is spelled as a full path beside the component that
// declares it (`crate::widgets::button::ClickEvent`), like everything else
// the generator writes for itself.  How the generator learns at build time
// what an imported component emits -- Python's imports the class and asks
// `emitted` -- is still open.

use crate::widgets::button::Button; // dialog.nml:1
use crate::widgets::label::Label; // dialog.nml:2

/// What `dialog.nml` declares: a prompt with three buttons, and the worked
/// example of a component whose *children* raise the events its hand-written
/// half handles.
///
/// Two of the buttons are handled by the `on_<id>_<event>` convention -- see
/// [`DialogEvents`] -- and the third by an explicit markup line, which is the
/// escape hatch for a handler named after what the component does rather
/// than after what happened.
pub struct DialogMarkup {
    /// The component's own geometry.
    pub geometry: ::navkit::widget::Geometry,
    pub prompt: ::navkit::reactive::Reactive<String>, // dialog.nml:5
    /// Ids, so the hand-written half reaches the children.
    pub message: ::navkit::WidgetId, // dialog.nml:7
    pub ok: ::navkit::WidgetId, // dialog.nml:16
    pub cancel: ::navkit::WidgetId, // dialog.nml:24
    pub info: ::navkit::WidgetId, // dialog.nml:32
}

/// One stub per (id, emitted event), each wired in [`DialogMarkup::build`].
///
/// Python's generated class is the base and declares them as methods, which
/// the hand-written class overrides; Rust's stand-in for that is a trait with
/// default methods, which the hand-written half implements, overriding only
/// what it names.  The stubs decline, so a component that overrides neither
/// is exactly a component that never mentioned them: the click carries on up
/// to whatever the component's own `on_custom_event` does with it.
///
/// `info` has none: its explicit `on_click:` line suppresses the convention,
/// since both would have been assigned onto the same child and one would
/// have won silently.
#[allow(async_fn_in_trait, unused_variables)]
pub trait DialogEvents {
    /// `ok` raised an event whose handler is `on_click`.
    async fn on_ok_click(
        &mut self,
        id: ::navkit::WidgetId,
        tree: &mut ::navkit::Tree,
        event: &crate::widgets::button::ClickEvent,
    ) -> bool {
        false // dialog.nml:17
    }

    /// `cancel` raised an event whose handler is `on_click`.
    async fn on_cancel_click(
        &mut self,
        id: ::navkit::WidgetId,
        tree: &mut ::navkit::Tree,
        event: &crate::widgets::button::ClickEvent,
    ) -> bool {
        false // dialog.nml:25
    }
}

impl DialogMarkup {
    /// What a type selector matches the component by, most specific first.
    pub const TYPE_NAMES: &[&str] = &["Dialog"];

    /// Declare the properties and build the tree, under `id`.
    ///
    /// The handlers assigned onto the children reach the component through
    /// [`::navkit::Tree::take_widget`]: the hand-written half, `super::Dialog`,
    /// which a component with both halves always has.
    pub fn build(
        tree: &mut ::navkit::Tree,
        id: ::navkit::WidgetId,
        geometry: ::navkit::widget::Geometry,
    ) -> DialogMarkup {
        let prompt = ::navkit::reactive::Reactive::new(String::new()).named("Dialog.prompt"); // dialog.nml:5

        let message = Label::insert(tree, ::navkit::Frame::default()); // dialog.nml:7
        tree.add(id, message);
        let message_geometry = tree.geometry(message);
        let message_widget = tree.get::<Label>(message).expect("a Label");
        message_geometry.x.set(1); // dialog.nml:9
        message_geometry.y.set(1); // dialog.nml:10
        message_geometry.width.bind(move || (geometry.width.get() - 2).max(0)); // dialog.nml:11
        message_geometry.height.set(1); // dialog.nml:12
        message_widget.text.bind(move || prompt.get()); // dialog.nml:13
        message_widget.align.set("left".to_string()); // dialog.nml:14

        let ok = Button::insert(tree, ::navkit::Frame::default()); // dialog.nml:16
        tree.add(id, ok);
        let ok_geometry = tree.geometry(ok);
        let ok_widget = tree.get::<Button>(ok).expect("a Button");
        ok_geometry.x.set(1); // dialog.nml:18
        ok_geometry.y.set(3); // dialog.nml:19
        ok_geometry.width.set(10); // dialog.nml:20
        ok_geometry.height.set(1); // dialog.nml:21
        ok_widget.text.set("OK".to_string()); // dialog.nml:22
        tree.set_handler::<crate::widgets::button::ClickEvent, _>(ok, move |tree, event| {
            // dialog.nml:17
            ::std::boxed::Box::pin(async move {
                let ::std::option::Option::Some(mut root) = tree.take_widget::<super::Dialog>(id)
                else {
                    return false;
                };
                let claimed =
                    <super::Dialog as DialogEvents>::on_ok_click(&mut root, id, tree, event).await;
                tree.restore_widget(id, root);
                claimed
            })
        });

        let cancel = Button::insert(tree, ::navkit::Frame::default()); // dialog.nml:24
        tree.add(id, cancel);
        let cancel_geometry = tree.geometry(cancel);
        let cancel_widget = tree.get::<Button>(cancel).expect("a Button");
        cancel_geometry.x.set(12); // dialog.nml:26
        cancel_geometry.y.set(3); // dialog.nml:27
        cancel_geometry.width.set(10); // dialog.nml:28
        cancel_geometry.height.set(1); // dialog.nml:29
        cancel_widget.text.set("Cancel".to_string()); // dialog.nml:30
        tree.set_handler::<crate::widgets::button::ClickEvent, _>(cancel, move |tree, event| {
            // dialog.nml:25
            ::std::boxed::Box::pin(async move {
                let ::std::option::Option::Some(mut root) = tree.take_widget::<super::Dialog>(id)
                else {
                    return false;
                };
                let claimed =
                    <super::Dialog as DialogEvents>::on_cancel_click(&mut root, id, tree, event)
                        .await;
                tree.restore_widget(id, root);
                claimed
            })
        });

        let info = Button::insert(tree, ::navkit::Frame::default()); // dialog.nml:32
        tree.add(id, info);
        let info_geometry = tree.geometry(info);
        let info_widget = tree.get::<Button>(info).expect("a Button");
        info_geometry.x.set(23); // dialog.nml:34
        info_geometry.y.set(3); // dialog.nml:35
        info_geometry.width.set(10); // dialog.nml:36
        info_geometry.height.set(1); // dialog.nml:37
        info_widget.text.set("Help".to_string()); // dialog.nml:38

        // An explicit handler line suppresses the convention: no
        // stub exists for `info` and none is wired, because this
        // assignment would have overwritten it.  A markup handler always
        // consumes, so the closure supplies the `true` its line cannot say.
        tree.set_handler::<crate::widgets::button::ClickEvent, _>(info, move |tree, event| {
            // dialog.nml:39
            ::std::boxed::Box::pin(async move {
                if let ::std::option::Option::Some(mut root) =
                    tree.take_widget::<super::Dialog>(id)
                {
                    root.show_info(event).await;
                    tree.restore_widget(id, root);
                }
                true
            })
        });

        DialogMarkup {
            geometry,
            prompt,
            message,
            ok,
            cancel,
            info,
        }
    }

    /// Size only this widget: its children are placed by the markup.
    pub fn layout(&self, width: i32, height: i32) {
        if !self.geometry.width.is_bound() {
            self.geometry.width.set(width);
        }
        if !self.geometry.height.is_bound() {
            self.geometry.height.set(height);
        }
    }
}
