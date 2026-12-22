//! The painting behind `static_text.nml`.
//!
//! Nothing but the painting, which is the division a two-half component is
//! for.  The one thing worth knowing is that the `~A~` run is drawn here and
//! not by whoever owns the text: a shortcut is a *rendering* of a caption, so
//! it belongs with whatever renders it, and that keeps one parser and two
//! painters in the whole library.

use navkit::screen::{Surface, char_width};
use navkit::style::link_to;
use navkit::widget::Geometry;
use navkit::{Frame, Style, Tree, Widget, WidgetId};

use crate::component::Component;
use crate::widgets::dialog::control::parse_shortcut;

/// The markup half, generated from `static_text.nml`, in its own module; see
/// `button.rs`.
mod static_text_nml {
    include!(concat!(
        env!("OUT_DIR"),
        "/widgets/dialog/static_text/static_text_nml.rs"
    ));
}

pub use static_text_nml::StaticTextMarkup;

/// Paint `text` with its `~A~` letter in `shortcut_style`.
///
/// Returns the cells used, as [`Surface::draw_text`] does, so a caller laying
/// out a row of these can keep counting.  Three calls rather than one because
/// a style is per cell and the marked run is a different one; the widths come
/// back from `draw_text` so a wide character inside the caption cannot put
/// the third call in the wrong column.
pub fn draw_caption(
    surface: &mut dyn Surface,
    x: i32,
    y: i32,
    text: &str,
    style: Style,
    shortcut_style: Style,
    max_width: Option<i32>,
) -> i32 {
    let (caption, start, letter) = parse_shortcut(text);
    let Some(start) = start.filter(|_| !letter.is_empty()) else {
        return surface.draw_text(x, y, &caption, style, max_width);
    };
    let limit = max_width.unwrap_or(surface.width() - x);
    let chars: Vec<char> = caption.chars().collect();
    let marked_end = (start + letter.chars().count()).min(chars.len());
    let before: String = chars[..start].iter().collect();
    let marked: String = chars[start..marked_end].iter().collect();
    let after: String = chars[marked_end..].iter().collect();
    let mut used = surface.draw_text(x, y, &before, style, Some(limit));
    used += surface.draw_text(x + used, y, &marked, shortcut_style, Some(limit - used));
    used += surface.draw_text(x + used, y, &after, style, Some(limit - used));
    used
}

/// The addresses [`StaticText`]'s `links` treats as such, with the character
/// offset each starts at: a scheme (`http://` or `https://`) and everything up
/// to the next whitespace -- Python's `https?://\S+`, matched left to right.
pub fn urls(line: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = line.chars().collect();
    let starts_with = |at: usize, prefix: &str| {
        prefix
            .chars()
            .enumerate()
            .all(|(offset, c)| chars.get(at + offset) == Some(&c))
    };
    let mut found = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let scheme = if starts_with(at, "https://") {
            8
        } else if starts_with(at, "http://") {
            7
        } else {
            at += 1;
            continue;
        };
        let mut end = at + scheme;
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        if end == at + scheme {
            // `\S+` needs one character after the scheme.
            at += 1;
            continue;
        }
        found.push((at, chars[at..end].iter().collect()));
        at = end;
    }
    found
}

/// Mark every address in `line`, painted at `x`, `y`, as a link to itself.
///
/// Done over the cells already drawn, so the `~A~` run and the colours stay as
/// [`draw_caption`] left them.  An address a wrap has broken is linked a line
/// at a time, each half to what it holds -- which is what the reader of a
/// broken address sees too.
pub fn link_urls(surface: &mut dyn Surface, x: i32, y: i32, line: &str) {
    for (start, url) in urls(line) {
        let column = x + line
            .chars()
            .take(start)
            .map(|c| char_width(c).max(1))
            .sum::<i32>();
        let link = link_to(&url);
        for offset in 0..url.chars().count() as i32 {
            if !(0..surface.width()).contains(&(column + offset)) {
                continue;
            }
            let mut cell = surface.get(column + offset, y);
            cell.style.link = Some(link);
            surface.put(column + offset, y, cell);
        }
    }
}

/// `text` broken to `width`, honouring the newlines it already has.
///
/// Greedy on whitespace and never splits a word that fits, which is what a
/// prompt wants; a word longer than the line is broken rather than allowed
/// to clip, because a path or a filename is exactly the case that happens
/// and losing its tail is worse than a hard break.  Counts characters, as
/// Python's `len` does.
pub fn wrapped(text: &str, width: i32) -> Vec<String> {
    if width < 1 {
        return Vec::new();
    }
    let width = width as usize;
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut current = String::new();
        for word in paragraph.split(' ') {
            let mut word: Vec<char> = word.chars().collect();
            while word.len() > width {
                if !current.is_empty() {
                    lines.push(std::mem::take(&mut current));
                }
                lines.push(word[..width].iter().collect());
                word.drain(..width);
            }
            let word: String = word.into_iter().collect();
            let candidate = if current.is_empty() {
                word.clone()
            } else {
                format!("{current} {word}")
            };
            if candidate.chars().count() <= width {
                current = candidate;
            } else {
                lines.push(std::mem::replace(&mut current, word));
            }
        }
        lines.push(current);
    }
    lines
}

/// A block of text that wraps, and never takes the keyboard.
pub struct StaticText {
    pub markup: StaticTextMarkup,
}

impl std::ops::Deref for StaticText {
    type Target = StaticTextMarkup;

    fn deref(&self) -> &StaticTextMarkup {
        &self.markup
    }
}

impl StaticText {
    pub fn insert(tree: &mut Tree, frame: Frame) -> WidgetId {
        tree.insert_building(frame, StaticText::build)
    }

    pub fn build(tree: &mut Tree, id: WidgetId, geometry: Geometry) -> StaticText {
        StaticText {
            markup: StaticTextMarkup::build(tree, id, geometry),
        }
    }
}

impl Widget for StaticText {
    fn layout(&mut self, _id: WidgetId, _tree: &mut Tree, width: i32, height: i32) {
        Component::layout(&self.markup, width, height);
    }

    /// The marked letter of a `~A~` run.  A part rather than a colour on the
    /// widget because it is a run *inside* one line of text, which is the
    /// case parts exist for.
    fn parts(&self) -> &'static [&'static str] {
        &["shortcut"]
    }

    fn render(&self, frame: &Frame, surface: &mut dyn Surface) {
        let (style, shortcut) = (frame.style, self.geometry.part_style("shortcut", &[], &[]));
        let text = self.text.get();
        let lines = if self.wrap.get() {
            wrapped(&text, frame.width)
        } else {
            text.split('\n').map(str::to_string).collect()
        };
        let links = self.links.get();
        for (row, line) in lines.iter().take(frame.height.max(0) as usize).enumerate() {
            let plain = parse_shortcut(line).0;
            let length = plain.chars().count() as i32;
            let x = match self.align.get().as_str() {
                "right" => (frame.width - length).max(0),
                "center" => ((frame.width - length) / 2).max(0),
                _ => 0,
            };
            draw_caption(
                surface,
                x,
                row as i32,
                line,
                style,
                shortcut,
                Some(frame.width - x),
            );
            if links {
                link_urls(surface, x, row as i32, &plain);
            }
        }
    }

    fn type_names(&self) -> Vec<&'static str> {
        StaticTextMarkup::TYPE_NAMES.to_vec()
    }
}
