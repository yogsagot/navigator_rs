//! navkit -- the Navigator application core.
//!
//! The bottom layer of the project: an async application loop, an ANSI
//! terminal, a screen buffer and the widget base.  It knows nothing about the
//! markup language in navml or about the file manager built on top of both.

pub mod application;
pub mod base64;
pub mod capabilities;
pub mod clipboard;
pub mod commands;
pub mod console;
pub mod database;
pub mod events;
pub mod glyphs;
pub mod process;
pub mod reactive;
pub mod screen;
mod sha256;
pub mod style;
pub mod stylesheet;
pub mod tasks;
pub mod terminal;
#[cfg(feature = "testing")]
pub mod testing;
pub mod timers;
pub mod widget;

pub use application::{AppContext, Application, Hooks, Waker};
pub use capabilities::TerminalInfo;
pub use events::{
    ClickOutsideEvent, CustomEvent, DoubleClickEvent, Event, EventType, KeyEvent, Modifiers,
    ModifiersEvent, MouseAction, MouseButton, MouseClickEvent, PasteEvent, Posted, ResizeEvent,
    emitted,
};
pub use screen::{Cell, Region, ScreenBuffer, Surface, View};
pub use style::{Color, DEFAULT_STYLE, Style};
pub use stylesheet::{Declarations, Stylesheet, StylesheetError};
pub use terminal::{Terminal, TerminalDevice, encode_key};
pub use widget::{Container, Frame, Handled, Tree, Widget, WidgetId, handled};
