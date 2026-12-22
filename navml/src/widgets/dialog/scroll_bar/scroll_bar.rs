//! The arithmetic and the painting behind `scroll_bar.nml`.
//!
//! **It emits rather than being read.**  Everywhere else in this library a
//! value that changes is a reactive attribute and a reader binds to it; here
//! the owner has to be able to tell "the user dragged the bar" from "I moved
//! the bar because the list scrolled", and a single reactive cannot say
//! which.  So a gesture raises a [`ScrollEvent`] carrying where the user
//! asked to go, and the owner decides -- which is the same division the rest
//! of the library rests on, read from the other side: a reactive carries what
//! a thing *is*, an event carries what just *happened*.
//!
//! It is not focusable.  Turbo Vision's is not either: a scrollbar is a mouse
//! affordance beside a view that already has the keys.

use navkit::events::{CustomEvent, EventType, MouseAction, MouseButton, MouseClickEvent};
use navkit::glyphs::{DEFAULT_SCROLLBAR, SCROLLBAR_NAMES, scrollbar};
use navkit::screen::Surface;
use navkit::style::Style;
use navkit::stylesheet::{StyleProperty, Value};
use navkit::widget::Geometry;
use navkit::{Frame, Handled, Tree, Widget, WidgetId};

use crate::component::Component;

mod scroll_bar_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/scroll_bar/scroll_bar_nml.rs"
    ));
}

pub use scroll_bar_nml::ScrollBarMarkup;

/// Which characters the arrows, track and thumb are drawn from.  An
/// `InputLine` declares the same property for its scroll arrows.
pub const CHARS: StyleProperty =
    StyleProperty::keyword("chars", DEFAULT_SCROLLBAR, &SCROLLBAR_NAMES);

/// The user asked to scroll somewhere.
///
/// Carries the value because it has to: an event with no fields cannot say
/// *where*, and unlike a click there is no second question whose answer is
/// obvious.  Declared in this half because markup's `event` line declares a
/// fieldless one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollEvent {
    pub value: i32,
}

impl CustomEvent for ScrollEvent {}

/// A bar showing where a view sits in something longer than itself.
pub struct ScrollBar {
    pub markup: ScrollBarMarkup,
}

impl std::ops::Deref for ScrollBar {
    type Target = ScrollBarMarkup;

    fn deref(&self) -> &ScrollBarMarkup {
        &self.markup
    }
}

impl ScrollBar {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, ScrollBar::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> ScrollBar {
        ScrollBar {
            markup: ScrollBarMarkup::build(tree, id, geometry),
        }
    }

    pub fn is_vertical(&self) -> bool {
        self.orientation.get() != "horizontal"
    }

    /// The bar's long side.
    pub fn length(&self) -> i32 {
        if self.is_vertical() {
            self.geometry.height.get()
        } else {
            self.geometry.width.get()
        }
    }

    /// The cells between the two arrows.
    pub fn track(&self) -> i32 {
        (self.length() - 2).max(0)
    }

    /// Where the thumb sits along the track, in cells from its start.
    pub fn thumb(&self) -> i32 {
        let (maximum, track) = (self.maximum.get(), self.track());
        if maximum <= 0 || track < 1 {
            return 0;
        }
        (track - 1).min((self.value.get() * (track - 1)).div_euclid(maximum))
    }

    fn ask(&self, value: i32) -> i32 {
        value.clamp(0, self.maximum.get().max(0))
    }

    /// Ask the owner to go to `value`.  It decides; this does not move.
    pub async fn scroll_to(&mut self, id: WidgetId, tree: &mut Tree, value: i32) -> bool {
        let value = self.ask(value);
        self.emit(id, tree, ScrollEvent { value }).await
    }
}

impl Widget for ScrollBar {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    /// `[36]` covers both of these in the original, which carries two slots
    /// for a scrollbar and not three.  They are separate here because a sheet
    /// that wants to tell them apart should be able to, and one that does not
    /// writes one rule naming both.
    fn parts(&self) -> &'static [&'static str] {
        &["arrow", "thumb"]
    }

    fn emits(&self) -> Vec<EventType> {
        vec![EventType::of::<ScrollEvent>()]
    }

    fn on_mouse_click<'a>(
        &'a mut self,
        id: WidgetId,
        tree: &'a mut Tree,
        event: &'a MouseClickEvent,
    ) -> Handled<'a> {
        Box::pin(async move {
            if event.is_wheel() {
                let step = if event.button == MouseButton::WheelUp {
                    -self.step.get()
                } else {
                    self.step.get()
                };
                return self.scroll_to(id, tree, self.value.get() + step * 3).await;
            }
            if event.action != MouseAction::Press || event.button != MouseButton::Left {
                return false;
            }
            let along = if self.is_vertical() { event.y } else { event.x };
            let value = self.value.get();
            if along <= 0 {
                return self.scroll_to(id, tree, value - self.step.get()).await;
            }
            if along >= self.length() - 1 {
                return self.scroll_to(id, tree, value + self.step.get()).await;
            }
            let (cell, thumb) = (along - 1, self.thumb());
            if cell < thumb {
                return self.scroll_to(id, tree, value - self.page.get()).await;
            }
            if cell > thumb {
                return self.scroll_to(id, tree, value + self.page.get()).await;
            }
            true
        })
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let length = self.length();
        if length < 2 || frame.width < 1 || frame.height < 1 {
            return;
        }
        let geometry = self.geometry;
        let name = match geometry.property(&CHARS) {
            Value::Keyword(name) => name,
            _ => DEFAULT_SCROLLBAR.to_string(),
        };
        let [up, down, left, right, track, thumb] = scrollbar(&name, geometry.glyphs());
        let arrow_style = geometry.part_style("arrow", &[], &[]);
        let thumb_style = geometry.part_style("thumb", &[], &[]);
        let vertical = self.is_vertical();
        let (first, last) = if vertical { (up, down) } else { (left, right) };
        let mut put = |along: i32, char: char, style: Style| {
            if vertical {
                surface.set_cell(0, along, char, style);
            } else {
                surface.set_cell(along, 0, char, style);
            }
        };
        put(0, first, arrow_style);
        put(length - 1, last, arrow_style);
        for cell in 0..self.track() {
            put(cell + 1, track, frame.style);
        }
        if self.maximum.get() > 0 {
            put(self.thumb() + 1, thumb, thumb_style);
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        ScrollBarMarkup::TYPE_NAMES.to_vec()
    }
}
