// navml: generated
//
// Generated from `framed_button.nml`.  Do not edit: edit the markup and
// rebuild.
//
// (Written by hand until the parser and the code generator exist, as a
// stand-in for what build.rs will emit.)  The document's `use` lines are
// copied verbatim; see `button_nml.rs`.

use crate::widgets::button::Button; // framed_button.nml:1
use crate::widgets::label::Label; // framed_button.nml:2

/// What `framed_button.nml` declares, on top of the [`Button`] it derives
/// from.
///
/// The base is itself a component with two halves, so it is embedded whole
/// and built first: the deref chain runs to `Button` and on to `ButtonMarkup`.
pub struct FramedButtonMarkup {
    pub base: Button,
    pub hint_text: ::navkit::reactive::Reactive<String>, // framed_button.nml:5
    pub hint: ::navkit::WidgetId, // framed_button.nml:7
}

impl ::std::ops::Deref for FramedButtonMarkup {
    type Target = Button;

    fn deref(&self) -> &Button {
        &self.base
    }
}

impl FramedButtonMarkup {
    /// What a type selector matches the component by, most specific first:
    /// a rule written for the base component still reaches this one.
    pub const TYPE_NAMES: &[&str] = &["FramedButton", "Button"];

    /// Declare the properties and build the tree, under `id`, on top of
    /// `base` -- whose tree is already there, built first.
    pub fn build(
        tree: &mut ::navkit::Tree,
        id: ::navkit::WidgetId,
        base: Button,
    ) -> FramedButtonMarkup {
        let geometry = base.geometry;
        let hint_text =
            ::navkit::reactive::Reactive::new("[enter]".to_string()).named("FramedButton.hint_text"); // framed_button.nml:5

        let hint = Label::insert(tree, ::navkit::Frame::default()); // framed_button.nml:7
        tree.add(id, hint);
        let hint_geometry = tree.geometry(hint);
        let hint_widget = tree.get::<Label>(hint).expect("a Label");
        hint_geometry.x.set(1); // framed_button.nml:9
        hint_geometry.y.set(1); // framed_button.nml:10
        hint_geometry.width.bind(move || (geometry.width.get() - 2).max(0)); // framed_button.nml:11
        hint_geometry.height.set(1); // framed_button.nml:12
        hint_widget.text.bind(move || hint_text.get()); // framed_button.nml:13
        hint_widget.align.set("right".to_string()); // framed_button.nml:14

        FramedButtonMarkup {
            base,
            hint_text,
            hint,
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
