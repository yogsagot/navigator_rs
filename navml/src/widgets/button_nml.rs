// navml: generated
//
// Generated from `button.nml`.  Do not edit: edit the markup and rebuild.
//
// (Written by hand until the parser and the code generator exist, as a
// stand-in for what build.rs will emit.)  `parent` in a child block is the
// component, so it resolves to the component's own geometry and properties.

/// What `button.nml` declares.
pub struct ButtonMarkup {
    /// The component's own geometry.
    pub geometry: ::navkit::widget::Geometry,
    pub text: ::navkit::reactive::Reactive<String>, // button.nml:2
    /// Ids, so the hand-written half reaches the children.
    pub caption: ::navkit::WidgetId, // button.nml:4
}

impl ButtonMarkup {
    /// What a type selector matches the component by, most specific first.
    pub const TYPE_NAMES: &[&str] = &["Button"];

    /// Declare the properties and build the tree, under `id`.
    pub fn build(
        tree: &mut ::navkit::Tree,
        id: ::navkit::WidgetId,
        geometry: ::navkit::widget::Geometry,
    ) -> ButtonMarkup {
        let text = ::navkit::reactive::Reactive::new(String::new()).named("Button.text"); // button.nml:2

        let caption = crate::widgets::Label::insert(tree, ::navkit::Frame::default()); // button.nml:4
        tree.add(id, caption);
        let caption_geometry = tree.geometry(caption);
        let caption_widget = tree.get::<crate::widgets::Label>(caption).expect("a Label");
        caption_geometry.x.set(1); // button.nml:6
        caption_geometry.y.set(0); // button.nml:7
        caption_geometry.width.bind(move || (geometry.width.get() - 2).max(0)); // button.nml:8
        caption_geometry.height.set(1); // button.nml:9
        caption_widget.text.bind(move || text.get()); // button.nml:10
        caption_widget.align.set("center".to_string()); // button.nml:11

        ButtonMarkup {
            geometry,
            text,
            caption,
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
