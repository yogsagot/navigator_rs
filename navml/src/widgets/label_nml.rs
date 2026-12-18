// navml: generated
//
// Generated from `label.nml`.  Do not edit: edit the markup and rebuild.
//
// (Until the parser and the code generator exist this file is written by hand,
// as a stand-in for what build.rs will emit.  Its *shape* is the contract.)
// Everything the generator needs for itself is spelled as a full `::navkit::`
// path, so it binds no name a document's own `use` lines could collide with:
// there is no reserved word.

/// What `label.nml` declares.
pub struct LabelMarkup {
    /// The component's own geometry.
    pub geometry: ::navkit::widget::Geometry,
    pub text: ::navkit::reactive::Reactive<String>, // label.nml:2
    pub align: ::navkit::reactive::Reactive<String>, // label.nml:3
}

impl LabelMarkup {
    /// What a type selector matches the component by, most specific first.
    pub const TYPE_NAMES: &[&str] = &["Label", ::navml::component::TYPE_NAME];

    /// Declare the properties and build the tree, under `id`.
    pub fn build(
        _tree: &mut ::navkit::Tree,
        _id: ::navkit::WidgetId,
        geometry: ::navkit::widget::Geometry,
    ) -> LabelMarkup {
        LabelMarkup {
            geometry,
            text: ::navkit::reactive::Reactive::new(String::new()).named("Label.text"),
            align: ::navkit::reactive::Reactive::new("left".to_string()).named("Label.align"),
        }
    }
}

impl ::navml::component::Component for LabelMarkup {
    const SOURCE: &'static str = "label.nml";

    fn geometry(&self) -> ::navkit::widget::Geometry {
        self.geometry
    }
}

/// A line of text.
///
/// No hand-written half, so the component itself is generated too.
pub struct Label {
    pub markup: LabelMarkup,
}

impl ::std::ops::Deref for Label {
    type Target = LabelMarkup;

    fn deref(&self) -> &LabelMarkup {
        &self.markup
    }
}

impl Label {
    pub fn insert(tree: &mut ::navkit::Tree, frame: ::navkit::Frame) -> ::navkit::WidgetId {
        tree.insert_building(frame, Label::build)
    }

    pub fn build(
        tree: &mut ::navkit::Tree,
        id: ::navkit::WidgetId,
        geometry: ::navkit::widget::Geometry,
    ) -> Label {
        Label {
            markup: LabelMarkup::build(tree, id, geometry),
        }
    }
}

impl ::navkit::Widget for Label {
    fn layout(&mut self, _id: ::navkit::WidgetId, _tree: &mut ::navkit::Tree, width: i32, height: i32) {
        ::navml::component::Component::layout(&self.markup, width, height);
    }

    fn render(&self, frame: &::navkit::Frame, surface: &mut dyn ::navkit::Surface) {
        let text: String = self.text.get().chars().take(frame.width.max(0) as usize).collect();
        let length = text.chars().count() as i32;
        let x = match self.align.get().as_str() {
            "right" => (frame.width - length).max(0),
            "center" => ((frame.width - length) / 2).max(0),
            _ => 0,
        };
        surface.draw_text(x, 0, &text, frame.style, None);
    }

    fn type_names(&self) -> Vec<&'static str> {
        LabelMarkup::TYPE_NAMES.to_vec()
    }
}
