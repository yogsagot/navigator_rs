//! Convert DOS Navigator `.PAL` colour palettes into navkit `.nss` sheets.
//!
//! Run it against the `COLORS` directory of a DOS Navigator 1.51 distribution:
//!
//! ```text
//! cargo run -p palconv -- ~/Downloads/DN/COLORS --out navigator/styles/themes
//! ```
//!
//! `--dump FILE.PAL` prints one palette instead, as a table of decoded slots,
//! which is how the mapping below was checked against the Pascal source.
//!
//! This is an asset pipeline, not part of the application: neither `navkit`
//! nor `navigator` depends on it, and the sheets it writes are checked in, so
//! a build does not need a copy of DOS Navigator lying around.
//!
//! # The file format
//!
//! `.PAL` is not a documented format; it is whatever `TDOSStream` happened to
//! write.  `DNUTIL.PAS:StoreColors` is the whole of it, and `LoadPalFromFile`
//! in the same unit reads it back:
//!
//! ```text
//! Pal := PString(GetPalette);
//! S.WriteStr(Pal);                        { length byte, then that many bytes }
//! StoreIndexes(S);                        { DNUTIL.PAS:288 }
//! vID := $50414756; S.Write(vID, 4);      { 'VGAP' }
//! S.Write(VGA_Palette, SizeOf(VGA_Palette));
//! vID := $4B4E4C42; S.Write(vID, 4);      { 'BLNK' }
//! S.Write(CurrentBlink, SizeOf(CurrentBlink));
//! ```
//!
//! which lays out as, little-endian and unaligned throughout:
//!
//! | bytes      | what                                                       |
//! |------------|------------------------------------------------------------|
//! | `u8`       | length of the application palette -- always 228, being `Length(CColor)` |
//! | `228 x u8` | the application palette, one DOS attribute byte each, indexed from **one** because it came out of a Pascal string |
//! | `u8`       | size of the dialog-cursor block, `0` or `2 + ColorIndexes^.ColorSize` -- always 24 here |
//! | `24 x u8`  | that block: a `TColorIndex` record, below |
//! | `4 x u8`   | the literal `VGAP` |
//! | `48 x u8`  | the VGA DAC: `R[16]`, then `G[16]`, then `B[16]`, planar rather than interleaved, six bits per channel |
//! | `4 x u8`   | the literal `BLNK` |
//! | `u8`       | `CurrentBlink` -- `0` in every shipped palette |
//!
//! Every shipped palette is exactly 311 bytes and ends flush with the blink
//! byte.  The two trailing blocks are optional on read: `LoadPalFromFile`
//! stops if the `VGAP` tag is not where it expects it, so a palette may legally
//! end after the dialog-cursor block.
//!
//! `CurrentBlink` matters for reading an attribute.  It is `False` by default
//! (`DRIVERS.PAS`) and `False` in all eleven shipped palettes, meaning DOS
//! Navigator asks the adapter for sixteen background colours rather than eight
//! plus blink.  So bit 7 is the background's intensity bit, not a blink flag,
//! and an attribute decodes as `bg = attr >> 4`, `fg = attr & 0x0F` -- both in
//! DOS colour order, which is not ANSI's: blue and red are swapped, as are
//! their bright forms.  Naming the colours rather than numbering them is what
//! keeps that straight on the way out.
//!
//! # The dialog-cursor block
//!
//! The block in the middle is not colour at all.  `ADVANCE.PAS` declares it:
//!
//! ```text
//! TColorIndex = record
//!   GroupIndex: byte;
//!   ColorSize:  byte;
//!   ColorIndex: array[0..255] of byte;
//! end;
//! ```
//!
//! and `COLORSEL.PAS:TColorDialog.GetIndexes` is what fills it: `ColorSize` is
//! `Groups^.GetNumGroups`, a plain count of the group chain; `GroupIndex` is
//! which group the Colors dialog's cursor was on; and `ColorIndex[g]` is
//! `Group[g]^.Index`, which item was highlighted inside group *g*.  Only
//! `2 + ColorSize` bytes of it are ever written, so the 24 bytes here are one
//! group number, one count of 22, and 22 item numbers.  It is where the dialog
//! had got to when somebody pressed Save -- window state, not appearance, and
//! nothing an `.nss` can act on.  [`decode`] reads it anyway, because a format
//! is not decoded until all of it is.
//!
//! Note the 22.  These palettes are dated 1997 and the source here is 1.51,
//! whose `RESOURCE/ENGLISH/DN.DNR` defines **20** groups; the data agrees that
//! they disagree, since most palettes select item 3 or 5 of group 0 and 1.51's
//! group 0 holds a single item.  So the block decodes structurally but its
//! group numbers cannot be named: they index a group list that this source no
//! longer has.
//!
//! They could not be named even with the right version, because the numbering
//! is per *resource*, not per program.  `RESOURCE/RUSSIAN/DN.DNR` carries the
//! same 144 palette indices as the English one but orders the items inside a
//! group differently -- the first divergence is the 42nd item, entry 107
//! against 108 -- so the same `ColorIndex[g]` denotes a different entry
//! depending on which language resource was loaded when Save was pressed.
//! Ordinals into a translatable list are not a thing a palette file can carry
//! portably, which is the strongest argument that this block is window state
//! and nothing more.
//!
//! # Which byte is which
//!
//! The 228 bytes are one flat array, and nothing in the file says what any of
//! them is for.  Turbo Vision resolves a colour by walking the view tree: each
//! view publishes a palette string that maps its own local colour numbers into
//! its owner's, and the application's palette -- `CColor` in `DNAPP.PAS` -- is
//! where the walk ends.  So a slot's meaning is the composition of the strings
//! along one path.
//!
//! Working that out by hand scales badly, and it does not have to be done at
//! all.  `RESOURCE/ENGLISH/DN.DNR` is the script the resource compiler
//! (`RCP.PAS`) turns into the `dlgColors` resource, and it names **all 144
//! entries** the Colors dialog exposes -- 144 distinct indices, no duplicates
//! -- as a tree of `COLORGROUP` and `COLORITEM <name>, <index>` lines.  That is
//! DOS Navigator's own answer, the one it shows the user, and [`ENTRIES`] is
//! it, transcribed.  Regenerate with `--names path/to/DN.DNR`.
//!
//! Twenty-three of those were also derived independently, by composing the
//! palette strings; [`CHAINS`] records the compositions and they agree with
//! `DN.DNR` on every one.  Two routes to the same table is the reason to trust
//! the other 121, for which only `DN.DNR` speaks.
//!
//! Nesting matters when reading that file, because group names repeat:
//! box-drawing prefixes make a tree, and `Tree`, `Highlight` and `Menu` each
//! name two different groups at different depths.  The parser reconstructs the
//! tree from the prefix, and [`GROUP_SLUGS`] gives each path a short unique
//! stem so that `Editor/Spreadsheet/Menu` yields `$editor-menu-normal` while
//! `Menus` yields `$bar` -- a variable name, once published, is API.
//!
//! `DN.DNR` exposes 144 of the 228 entries.  The other 84 are ones DOS
//! Navigator never let the user set: the Turbo Vision window palettes it does
//! not use, and the tail of `CColor`.  They are decoded by index or not at all.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// DOS attribute nibble to colour name, in DOS order.  navkit names all
/// sixteen and its own integer constants are in ANSI order, where 1 is red and
/// 4 is blue -- the reverse of this.  Emitting the *name* is what makes that a
/// non-issue: `blue` means blue at both ends.
const DOS_COLORS: [&str; 16] = [
    "black",
    "blue",
    "green",
    "cyan",
    "red",
    "magenta",
    "brown",
    "light_gray",
    "dark_gray",
    "light_blue",
    "light_green",
    "light_cyan",
    "light_red",
    "light_magenta",
    "yellow",
    "white",
];

/// Six bits per channel, as a `.PAL` stores the VGA DAC.
type Rgb = (u8, u8, u8);

/// The IBM default DAC, as the six-bit values a `.PAL` stores.  A palette
/// matching this one is emitted as colour names, and a name still carries
/// these values: `navkit::capabilities::VGA_PALETTE` is this table widened to
/// eight bits per channel, and is what Navigator resolves a name through by
/// default.  A palette that does *not* match has reprogrammed the adapter,
/// and is emitted as the exact `#rrggbb` it asked for.
const STANDARD_DAC: [Rgb; 16] = [
    (0, 0, 0),
    (0, 0, 42),
    (0, 42, 0),
    (0, 42, 42),
    (42, 0, 0),
    (42, 0, 42),
    (42, 21, 0),
    (42, 42, 42),
    (21, 21, 21),
    (21, 21, 63),
    (21, 63, 21),
    (21, 63, 63),
    (63, 21, 21),
    (63, 21, 63),
    (63, 63, 21),
    (63, 63, 63),
];

/// One named entry of the application palette.
///
/// `index` is one-based, as Turbo Vision indexes it.  `group` and `item` are
/// what DOS Navigator's own Colors dialog calls it, out of `DN.DNR`.  `chain`
/// is the palette-string composition that arrives at the same number, where
/// one has been worked out -- empty for the majority, which `DN.DNR` names and
/// nothing here re-derives.
struct Slot {
    name: &'static str,
    index: usize,
    group: &'static str,
    item: &'static str,
    chain: &'static str,
    is_live: bool,
}

impl Slot {
    fn comment(&self) -> String {
        let mark = if self.is_live { ">" } else { " " };
        let tail = if self.chain.is_empty() {
            String::new()
        } else {
            format!(" -- {}", self.chain)
        };
        format!("{mark} [{:>3}] {}{tail}", self.index, self.item)
    }
}

// The full path of each Colors-dialog group to the stem its variables use is
// `GROUP_SLUGS`.  Group names repeat across the tree -- there are two `Tree`s,
// two `Highlight`s and two `Menu`s -- so the path is the key, not the name.
//
// `HAND_NAMED` holds the entries whose variable is named by hand rather than
// from the group and item.  These are the ones `navigator.nss` reads or is
// closest to reading, and a published variable name is API: `$panel-fg` may
// not silently become `$panel-normal-text-fg` because a transcription
// convention changed.
//
// `LIVE` is the indices `navigator/styles/navigator.nss` actually reads today.
// Only a marker in the generated comments; everything else is carried inert.
//
// `CHAINS` is the palette-string compositions, for the entries where one was
// worked out.  `CColor` (DNAPP.PAS:74) is the application palette, and a view
// inserted straight into the desktop indexes it directly -- `TGroup`
// publishes no palette of its own.
//
// * `TBackground`  -> `CBackground = #1`                    (DNAPP.PAS)
// * `TMenuView`, `TStatusLine` -> `#2#3#4#5#6#7`            (MENUS.PAS:63)
// * `TDoubleWindow` -> `CDoubleWindow`                      (DBLWND.PAS)
//   which is the two-panel window, and everything inside a panel reaches
//   `CColor` through it:
//   `TFrame` -> `CFrame = #1#1#2#2#3`                       (VIEWS.PAS)
//   `TScrollBar` -> `CScrollBar = #4#5#5`                   (VIEWS.PAS)
//   `TFilePanel` -> `CPanel`                                (FLPANEL.PAS)
//   `TTopView` -> `CTopView = #11#12`                       (FLPANEL.PAS)
//
// 165 is the one entry `TFilePanel.Draw` never reads: the column-titles row is
// drawn separately, and only when fmsColumnTitles is on.
//
// `ENTRIES` is every entry DOS Navigator's Colors dialog exposes, in the
// dialog's own order, as `(variable stem, palette index, group, item)`.
// Transcribed from `RESOURCE/ENGLISH/DN.DNR`; regenerate with `--names`.

#[rustfmt::skip]
const ENTRIES: [(&str, usize, &str, &str); 144] = [
    // -- Timer -------------------------------------------------------------
    ("desktop", 1, "Timer", "Color"),
    // -- Menus -------------------------------------------------------------
    ("bar", 2, "Menus", "Normal"),
    ("bar-disabled", 3, "Menus", "Disabled"),
    ("bar-key", 4, "Menus", "Shortcut"),
    ("bar-selected", 5, "Menus", "Selected"),
    ("bar-selected-disabled", 6, "Menus", "Selected disabled"),
    ("bar-selected-key", 7, "Menus", "Shortcut selected"),
    // -- Dialogs -----------------------------------------------------------
    ("dialog-frame-background", 33, "Dialogs", "Frame/background"),
    ("dialog-frame-icons", 34, "Dialogs", "Frame icons"),
    ("dialog-scroll-bar-page", 35, "Dialogs", "Scroll bar page"),
    ("dialog-scroll-bar-icons", 36, "Dialogs", "Scroll bar icons"),
    ("dialog-static-text", 37, "Dialogs", "Static text"),
    ("dialog-label-normal", 38, "Dialogs", "Label normal"),
    ("dialog-label-selected", 39, "Dialogs", "Label selected"),
    ("dialog-label-shortcut", 40, "Dialogs", "Label shortcut"),
    ("dialog-button-normal", 41, "Dialogs", "Button normal"),
    ("dialog-button-default", 42, "Dialogs", "Button default"),
    ("dialog-button-selected", 43, "Dialogs", "Button selected"),
    ("dialog-button-disabled", 44, "Dialogs", "Button disabled"),
    ("dialog-button-shortcut", 45, "Dialogs", "Button shortcut"),
    ("dialog-shortcut-selected", 178, "Dialogs", "Shortcut selected"),
    ("dialog-shortcut-default", 179, "Dialogs", "Shortcut default"),
    ("dialog-button-shadow", 46, "Dialogs", "Button shadow"),
    ("dialog-cluster-normal", 47, "Dialogs", "Cluster normal"),
    ("dialog-cluster-selected", 48, "Dialogs", "Cluster selected"),
    ("dialog-cluster-shortcut", 49, "Dialogs", "Cluster shortcut"),
    ("dialog-input-normal", 50, "Dialogs", "Input normal"),
    ("dialog-input-selected", 51, "Dialogs", "Input selected"),
    ("dialog-input-arrow", 52, "Dialogs", "Input arrow"),
    ("dialog-history-button", 53, "Dialogs", "History button"),
    ("dialog-history-sides", 54, "Dialogs", "History sides"),
    ("dialog-history-bar-page", 55, "Dialogs", "History bar page"),
    ("dialog-history-bar-icons", 56, "Dialogs", "History bar icons"),
    ("dialog-list-normal", 57, "Dialogs", "List normal"),
    ("dialog-list-focused", 58, "Dialogs", "List focused"),
    ("dialog-list-selected", 59, "Dialogs", "List selected"),
    ("dialog-list-divider", 60, "Dialogs", "List divider"),
    ("dialog-information-pane", 61, "Dialogs", "Information pane"),
    // -- Tree --------------------------------------------------------------
    ("dialog-tree-normal-tree", 104, "Tree", "Normal tree"),
    ("dialog-tree-normal-nodes", 105, "Tree", "Normal nodes"),
    ("dialog-tree-selected-node", 106, "Tree", "Selected node"),
    ("dialog-tree-default-node", 107, "Tree", "Default node"),
    ("dialog-tree-selected-default", 108, "Tree", "Selected default"),
    ("dialog-tree-selected-passive", 109, "Tree", "Selected passive"),
    ("dialog-tree-selected-def-passive", 110, "Tree", "Selected def. passive"),
    // -- File Manager ------------------------------------------------------
    ("frame", 80, "File Manager", "Frame passive"),
    ("active-frame", 81, "File Manager", "Frame active"),
    ("frame-icon", 82, "File Manager", "Frame icons"),
    ("scrollbar-page", 83, "File Manager", "Scroll bar page"),
    ("scrollbar-arrow", 84, "File Manager", "Scroll bar icons"),
    // -- File Panel --------------------------------------------------------
    ("panel", 85, "File Panel", "Normal text"),
    ("marked", 87, "File Panel", "Selected text"),
    ("cursor", 88, "File Panel", "Normal cursor"),
    ("marked-cursor", 89, "File Panel", "Selected cursor"),
    ("divider", 86, "File Panel", "List divider"),
    ("active-title", 90, "File Panel", "Directory active"),
    ("title", 91, "File Panel", "Directory passive"),
    ("column-title", 165, "File Panel", "Column title"),
    // -- Highlight ---------------------------------------------------------
    ("directory", 172, "Highlight", "Directories"),
    ("executable", 173, "Highlight", "Executables"),
    ("archive", 174, "Highlight", "Archives"),
    ("highlight-custom-1", 175, "Highlight", "Custom 1"),
    ("highlight-custom-2", 176, "Highlight", "Custom 2"),
    ("highlight-custom-3", 177, "Highlight", "Custom 3"),
    ("highlight-custom-4", 180, "Highlight", "Custom 4"),
    ("highlight-custom-5", 181, "Highlight", "Custom 5"),
    // -- Drive Line --------------------------------------------------------
    ("drive-line-drive-letters", 186, "Drive Line", "Drive letters"),
    ("drive-line-drive-selected", 188, "Drive Line", "Drive selected"),
    ("drive-line-frame", 187, "Drive Line", "Frame"),
    // -- Info --------------------------------------------------------------
    ("info-current-file", 119, "Info", "Current file"),
    ("info-selected-text", 120, "Info", "Selected text"),
    ("info-selected-numbers", 121, "Info", "Selected numbers"),
    ("info-totals-text", 122, "Info", "Totals text"),
    ("info-totals-numbers", 123, "Info", "Totals numbers"),
    ("info-free-space-text", 124, "Info", "Free space text"),
    ("info-free-space-numbers", 125, "Info", "Free space numbers"),
    // -- Tree --------------------------------------------------------------
    ("tree-normal-tree", 94, "Tree", "Normal tree"),
    ("tree-normal-nodes", 95, "Tree", "Normal nodes"),
    ("tree-selected-node", 96, "Tree", "Selected node"),
    ("tree-default-node", 97, "Tree", "Default node"),
    ("tree-selected-default", 98, "Tree", "Selected default"),
    ("tree-selected-passive", 99, "Tree", "Selected passive"),
    ("tree-selected-def-passive", 100, "Tree", "Selected def. passive"),
    ("tree-info-box", 101, "Tree", "Info box"),
    // -- Quick View --------------------------------------------------------
    ("quick-view-normal-text", 92, "Quick View", "Normal text"),
    ("quick-view-selected-text", 93, "Quick View", "Selected text"),
    // -- Disk Info ---------------------------------------------------------
    ("disk-info-normal-text", 103, "Disk Info", "Normal text"),
    ("disk-info-highlighted-text", 102, "Disk Info", "Highlighted text"),
    // -- File Viewer -------------------------------------------------------
    ("viewer-frame-passive", 112, "File Viewer", "Frame passive"),
    ("viewer-frame-active", 113, "File Viewer", "Frame active"),
    ("viewer-frame-icons", 114, "File Viewer", "Frame icons"),
    ("viewer-scroll-bar-page", 115, "File Viewer", "Scroll bar page"),
    ("viewer-scroll-bar-icons", 116, "File Viewer", "Scroll bar icons"),
    ("viewer-normal-text", 117, "File Viewer", "Normal text"),
    ("viewer-selected-text", 118, "File Viewer", "Selected text"),
    // -- Editor/Spreadsheet ------------------------------------------------
    ("editor-frame-passive", 70, "Editor/Spreadsheet", "Frame passive"),
    ("editor-frame-active", 71, "Editor/Spreadsheet", "Frame active"),
    ("editor-frame-icons", 73, "Editor/Spreadsheet", "Frame icons"),
    ("editor-frame-title", 72, "Editor/Spreadsheet", "Frame title"),
    ("editor-scroll-bar-page", 74, "Editor/Spreadsheet", "Scroll bar page"),
    ("editor-scroll-bar-icons", 75, "Editor/Spreadsheet", "Scroll bar icons"),
    ("editor-normal-text", 76, "Editor/Spreadsheet", "Normal text"),
    ("editor-selected-text", 77, "Editor/Spreadsheet", "Selected text"),
    // -- Highlight ---------------------------------------------------------
    ("editor-highlight-comments", 164, "Highlight", "Comments"),
    ("editor-highlight-symbols", 189, "Highlight", "Symbols"),
    ("editor-highlight-strings", 190, "Highlight", "Strings"),
    ("editor-highlight-numbers", 191, "Highlight", "Numbers"),
    ("editor-highlight-current-line", 182, "Highlight", "Current line"),
    ("editor-highlight-cur-line-comments", 184, "Highlight", "Cur. line comments"),
    ("editor-highlight-current-line-selected", 183, "Highlight", "Current line selected"),
    ("editor-highlight-current-column", 185, "Highlight", "Current column"),
    // -- Menu --------------------------------------------------------------
    ("editor-menu-normal", 64, "Menu", "Normal"),
    ("editor-menu-disabled", 65, "Menu", "Disabled"),
    ("editor-menu-shortcut", 66, "Menu", "Shortcut"),
    ("editor-menu-selected", 67, "Menu", "Selected"),
    ("editor-menu-selected-disabled", 68, "Menu", "Selected disabled"),
    ("editor-menu-shortcut-selected", 69, "Menu", "Shortcut selected"),
    // -- Disk Fixer --------------------------------------------------------
    ("fixer-frame-passive", 153, "Disk Fixer", "Frame passive"),
    ("fixer-frame-active", 154, "Disk Fixer", "Frame active"),
    ("fixer-frame-icons", 156, "Disk Fixer", "Frame icons"),
    ("fixer-frame-title", 155, "Disk Fixer", "Frame title"),
    ("fixer-scroll-bar-page", 157, "Disk Fixer", "Scroll bar page"),
    ("fixer-scroll-bar-icons", 158, "Disk Fixer", "Scroll bar icons"),
    ("fixer-normal-text", 159, "Disk Fixer", "Normal text"),
    ("fixer-selected-text", 160, "Disk Fixer", "Selected text"),
    ("fixer-sector-title", 161, "Disk Fixer", "Sector title"),
    ("fixer-edit-line", 162, "Disk Fixer", "Edit line"),
    // -- Menu --------------------------------------------------------------
    ("fixer-menu-normal", 147, "Menu", "Normal"),
    ("fixer-menu-disabled", 148, "Menu", "Disabled"),
    ("fixer-menu-shortcut", 149, "Menu", "Shortcut"),
    ("fixer-menu-selected", 150, "Menu", "Selected"),
    ("fixer-menu-selected-disabled", 151, "Menu", "Selected disabled"),
    ("fixer-menu-shortcut-selected", 152, "Menu", "Shortcut selected"),
    // -- Terminal ----------------------------------------------------------
    ("terminal-frame-passive", 8, "Terminal", "Frame passive"),
    ("terminal-frame-active", 9, "Terminal", "Frame active"),
    ("terminal-frame-icons", 10, "Terminal", "Frame icons"),
    ("terminal-scroll-bar-page", 11, "Terminal", "Scroll bar page"),
    ("terminal-scroll-bar-icons", 12, "Terminal", "Scroll bar icons"),
    // -- dBase viewer ------------------------------------------------------
    ("dbase-frame-passive", 166, "dBase viewer", "Frame passive"),
    ("dbase-frame-active", 167, "dBase viewer", "Frame active"),
    ("dbase-frame-icons", 168, "dBase viewer", "Frame icons"),
    ("dbase-fields-titles", 169, "dBase viewer", "Fields titles"),
    ("dbase-normal-text", 170, "dBase viewer", "Normal text"),
    ("dbase-cursor", 171, "dBase viewer", "Cursor"),
];

const GROUP_SLUGS: [(&str, &str); 20] = [
    ("Timer", "timer"),
    ("Menus", "menu"),
    ("Dialogs", "dialog"),
    ("Dialogs/Tree", "dialog-tree"),
    ("File Manager", "manager"),
    ("File Manager/File Panel", "panel"),
    ("File Manager/File Panel/Highlight", "highlight"),
    ("File Manager/File Panel/Drive Line", "drive-line"),
    ("File Manager/File Panel/Info", "info"),
    ("File Manager/Tree", "tree"),
    ("File Manager/Quick View", "quick-view"),
    ("File Manager/Disk Info", "disk-info"),
    ("File Viewer", "viewer"),
    ("Editor/Spreadsheet", "editor"),
    ("Editor/Spreadsheet/Highlight", "editor-highlight"),
    ("Editor/Spreadsheet/Menu", "editor-menu"),
    ("Disk Fixer", "fixer"),
    ("Disk Fixer/Menu", "fixer-menu"),
    ("Terminal", "terminal"),
    ("dBase viewer", "dbase"),
];

const HAND_NAMED: [(usize, &str); 23] = [
    (1, "desktop"),
    (2, "bar"),
    (3, "bar-disabled"),
    (4, "bar-key"),
    (5, "bar-selected"),
    (6, "bar-selected-disabled"),
    (7, "bar-selected-key"),
    (80, "frame"),
    (81, "active-frame"),
    (82, "frame-icon"),
    (83, "scrollbar-page"),
    (84, "scrollbar-arrow"),
    (85, "panel"),
    (86, "divider"),
    (87, "marked"),
    (88, "cursor"),
    (89, "marked-cursor"),
    (90, "active-title"),
    (91, "title"),
    (165, "column-title"),
    (172, "directory"),
    (173, "executable"),
    (174, "archive"),
];

const LIVE: [usize; 16] = [
    1, 2, 4, 85, 88, 90, 91, 165, 172, 173, 174, 175, 176, 177, 180, 181,
];

/// One colour of a departure: a DOS colour index, or a `#rrggbb` a VGA
/// never had.
#[derive(Debug, Clone, Copy)]
enum Shade {
    Index(usize),
    Hex(&'static str),
}

/// A slot Navigator deliberately draws otherwise than the palette says:
/// theme name, slot index, foreground and background (`None` keeps the
/// palette's), and why.
type Departure = (
    &'static str,
    usize,
    Option<Shade>,
    Option<Shade>,
    &'static str,
);

/// Where Navigator deliberately draws a slot other than as the palette says.
/// Applied when the theme is written, and marked in its comment, so a
/// regeneration keeps the departure and a reader of the theme sees it was
/// one.
///
/// * `default` \[117\], the viewer's *Normal text*: `$87` in DEFAULT.PAL,
///   light grey on dark grey -- #AAAAAA on #555555, a contrast of 2.6:1 that
///   is barely legible on a modern screen.  #D8D8D8 is between light grey
///   and white, keeps the ground DN chose, and is the dimmest grey that a
///   sixteen-colour terminal rounds to white rather than back to light grey.
/// * `default` \[85\], the file panel's *Normal text*: the same light grey on
///   dark grey in DEFAULT.PAL, lifted to the viewer's #D8D8D8 so a file
///   listing reads as the viewer does.
/// * `default` \[76\], the editor's *Normal text*: likewise, so an edit
///   window reads as the viewer does.
const DEPARTURES: [Departure; 3] = [
    (
        "default",
        76,
        Some(Shade::Hex("#d8d8d8")),
        None,
        "lighter text, as the viewer's [117]",
    ),
    (
        "default",
        85,
        Some(Shade::Hex("#d8d8d8")),
        None,
        "lighter text, as the viewer's [117]",
    ),
    (
        "default",
        117,
        Some(Shade::Hex("#d8d8d8")),
        None,
        "lighter text, for contrast",
    ),
];

/// Variables Navigator needs and DOS Navigator had no slot for: name, slot
/// and why.  Each is written into every theme as an *alias* of the slot's own
/// variables -- `$image-fg: $highlight-custom-1-fg;` -- so every palette gives
/// it a colour it already draws, and changing the slot changes it.  A theme
/// that wants something else says so in [`DERIVED_DEPARTURES`].
///
/// They are the file-type classes of nav's `filetypes`.  DN coloured rows by
/// category and left Custom 1-5 \[175-181\] to masks the user typed
/// (*Highlight groups*), so the categories Navigator fills in take those five;
/// Midnight Commander's type classes, which DOS had no files for, share them.
///
/// Where no slot fits, the entry carries a DOS colour pair instead of a slot
/// ([`Derived::Colors`]), written as colours rather than as an alias.
/// `root-title` is one: the titles of a session running as root, white on
/// dark red, which no DN palette draws anywhere because DOS had no root to
/// warn about.
const DERIVED: [(&str, Derived, &str); 10] = [
    ("image", Derived::Slot(175), "images -- DN's Custom 1"),
    (
        "media",
        Derived::Slot(176),
        "audio and video -- DN's Custom 2",
    ),
    ("document", Derived::Slot(177), "documents -- DN's Custom 3"),
    (
        "stale-link",
        Derived::Slot(180),
        "a symlink pointing nowhere -- DN's Custom 4",
    ),
    ("source", Derived::Slot(181), "source code -- DN's Custom 5"),
    (
        "symlink",
        Derived::Slot(175),
        "a symlink -- Midnight Commander's class, on Custom 1",
    ),
    (
        "device",
        Derived::Slot(177),
        "a character or block device -- MC's class, on Custom 3",
    ),
    (
        "special",
        Derived::Slot(177),
        "a socket or a FIFO -- MC's class, on Custom 3",
    ),
    (
        "temp",
        Derived::Slot(85),
        "backups and temporaries -- MC's class, on Normal text",
    ),
    (
        "root-title",
        Derived::Colors(15, 4),
        "a title while running as root -- no slot",
    ),
];

/// What a [`DERIVED`] variable is drawn from.
#[derive(Debug, Clone, Copy)]
enum Derived {
    /// An alias of this slot's variables.
    Slot(usize),
    /// This DOS colour pair, foreground and background, where no slot fits.
    Colors(usize, usize),
}

/// A [`DERIVED`] variable a theme draws other than as its alias: theme name,
/// variable, foreground and background (`None` keeps the alias), and why.
type DerivedDeparture = (
    &'static str,
    &'static str,
    Option<Shade>,
    Option<Shade>,
    &'static str,
);

/// Where a theme draws a [`DERIVED`] variable other than as its alias.
///
/// * `default` `symlink`: light grey, Midnight Commander's own colour for a
///   link, a step down from the #D8D8D8 of an ordinary row -- the alias
///   would make every link look like an image.
/// * `default` `temp`: black on the dark grey ground, faint, as MC's
///   temporaries are: a file to overlook.
/// * `default` `source`: #87AFFF rather than Custom 5's light blue, which is
///   #5555FF on #555555 -- barely there at all.
/// * `default` `image`: #40C8C8, a step up from Custom 1's cyan (#00AAAA)
///   and still short of the executables' light cyan (#55FFFF).
/// * `default` `document`, `device`, `special`: amber #E5B567 rather than
///   Custom 3's light magenta, at the user's request.  Devices and sockets
///   share it as they share the slot; they are rare outside `/dev`.
const DERIVED_DEPARTURES: [DerivedDeparture; 7] = [
    (
        "default",
        "symlink",
        Some(Shade::Index(7)),
        None,
        "MC's link colour; the alias would match images",
    ),
    (
        "default",
        "temp",
        Some(Shade::Index(0)),
        None,
        "faint, as MC draws temporaries",
    ),
    (
        "default",
        "source",
        Some(Shade::Hex("#87afff")),
        None,
        "lighter than light blue, which is barely visible",
    ),
    (
        "default",
        "image",
        Some(Shade::Hex("#40c8c8")),
        None,
        "brighter than cyan, short of light cyan",
    ),
    (
        "default",
        "document",
        Some(Shade::Hex("#e5b567")),
        None,
        "amber rather than magenta",
    ),
    (
        "default",
        "device",
        Some(Shade::Hex("#e5b567")),
        None,
        "amber rather than magenta, as documents",
    ),
    (
        "default",
        "special",
        Some(Shade::Hex("#e5b567")),
        None,
        "amber rather than magenta, as documents",
    ),
];

const CHAINS: [(usize, &str); 23] = [
    (1, "CBackground[1]"),
    (2, "CMenuView, CStatusLine[1]"),
    (3, "CMenuView, CStatusLine[2]"),
    (4, "CMenuView, CStatusLine[3]"),
    (5, "CMenuView, CStatusLine[4]"),
    (6, "CMenuView, CStatusLine[5]"),
    (7, "CMenuView, CStatusLine[6]"),
    (80, "CDoubleWindow[1] -> CFrame[1,2]"),
    (81, "CDoubleWindow[2] -> CFrame[3,4]"),
    (82, "CDoubleWindow[3] -> CFrame[5]"),
    (83, "CDoubleWindow[4] -> CScrollBar[1]"),
    (84, "CDoubleWindow[5] -> CScrollBar[2,3]"),
    (85, "CDoubleWindow[6] -> CPanel[1]"),
    (86, "CDoubleWindow[7] -> CPanel[2]"),
    (87, "CDoubleWindow[8] -> CPanel[3]"),
    (88, "CDoubleWindow[9] -> CPanel[4]"),
    (89, "CDoubleWindow[10] -> CPanel[5]"),
    (90, "CDoubleWindow[11] -> CTopView[1]"),
    (91, "CDoubleWindow[12] -> CTopView[2]"),
    (165, "CDoubleWindow[32] -> CPanel[6]"),
    (172, "CDoubleWindow[33] -> CPanel[7], ttDirectory"),
    (173, "CDoubleWindow[34] -> CPanel[8], ttExec"),
    (174, "CDoubleWindow[35] -> CPanel[9], ttArc"),
];

/// The slots, in the dialog's order: [`ENTRIES`] with chains and live marks.
fn slots() -> Vec<Slot> {
    ENTRIES
        .iter()
        .map(|&(name, index, group, item)| Slot {
            name,
            index,
            group,
            item,
            chain: CHAINS
                .iter()
                .find(|(chained, _)| *chained == index)
                .map_or("", |(_, chain)| chain),
            is_live: LIVE.contains(&index),
        })
        .collect()
}

/// Where the cursor sat in DOS Navigator's Colors dialog when this was saved.
///
/// The `TColorIndex` record, decoded.  Window state rather than appearance,
/// and the group numbers cannot be named -- see the module documentation --
/// but it is the rest of the file, so it is read rather than skipped.
#[derive(Debug, PartialEq)]
struct DialogCursor {
    /// Which group the dialog's cursor was on.
    group: u8,
    /// Which item was highlighted inside each group, one entry per group.
    item_list: Vec<u8>,
}

impl DialogCursor {
    /// How many colour groups the writing version's dialog had.
    fn group_count(&self) -> usize {
        self.item_list.len()
    }
}

impl std::fmt::Display for DialogCursor {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let items: Vec<String> = self.item_list.iter().map(u8::to_string).collect();
        write!(
            formatter,
            "group {} of {}, items {}",
            self.group,
            self.group_count(),
            items.join(" ")
        )
    }
}

/// The `TColorIndex` record, or `None` if the palette carried none.
fn decode_cursor(block: &[u8]) -> Result<Option<DialogCursor>, String> {
    if block.is_empty() {
        return Ok(None);
    }
    if block.len() < 2 {
        return Err("dialog-cursor block is too short for its header".to_string());
    }
    let (group, count, items) = (block[0], usize::from(block[1]), &block[2..]);
    // `ColorSize` is written from memory, where it holds the group count, and
    // LoadIndexes recomputes it as the block size less the two header bytes.
    // The two agreeing is what says the block was framed as it claims.
    if count != items.len() {
        return Err(format!(
            "dialog-cursor block says {count} groups but carries {}",
            items.len()
        ));
    }
    Ok(Some(DialogCursor {
        group,
        item_list: items.to_vec(),
    }))
}

/// One decoded `.PAL`.
#[derive(Debug, PartialEq)]
struct Palette {
    /// The application palette, one-based: `attribute_list[0]` is a filler
    /// so that `attribute_list[85]` is what Turbo Vision calls entry 85.
    attribute_list: Vec<u8>,
    /// The Colors dialog's cursor, or `None` if the palette carried none.
    cursor: Option<DialogCursor>,
    /// Sixteen `(r, g, b)` triples, six bits per channel, or `None` if the
    /// palette carried no `VGAP` block.
    dac: Option<[Rgb; 16]>,
    /// `true` if bit 7 of an attribute means blink rather than a bright
    /// background.  `None` if the palette carried no `BLNK` block, which
    /// `LoadPalFromFile` leaves at whatever was already in effect -- `false`.
    blink: Option<bool>,
}

impl Palette {
    fn is_blinking(&self) -> bool {
        self.blink == Some(true)
    }

    /// True if this palette reprograms the adapter's sixteen colours.
    fn has_custom_dac(&self) -> bool {
        self.dac.is_some_and(|dac| dac != STANDARD_DAC)
    }

    /// Entry `index` as `(foreground, background)` DOS colour numbers.
    ///
    /// With blinking on, only eight backgrounds exist and bit 7 is the blink
    /// flag, which navkit's `Style` has no field for and this drops.  No
    /// shipped palette takes that branch.
    fn split(&self, index: usize) -> (usize, usize) {
        let attribute = self.attribute_list[index];
        let high = attribute >> 4;
        let background = if self.is_blinking() {
            high & 0x07
        } else {
            high
        };
        (usize::from(attribute & 0x0F), usize::from(background))
    }
}

/// Decode the bytes of a `.PAL` file; the error says why it did not.
fn decode(data: &[u8]) -> Result<Palette, String> {
    let Some(&size) = data.first() else {
        return Err("file is empty".to_string());
    };
    let size = usize::from(size);
    let attributes = &data[1..data.len().min(1 + size)];
    if attributes.len() != size {
        return Err(format!(
            "palette claims {size} bytes, {} present",
            attributes.len()
        ));
    }
    let longest = ENTRIES.iter().map(|entry| entry.1).max().unwrap_or(0);
    if size < longest {
        return Err(format!("palette has only {size} entries; too short to map"));
    }
    let mut offset = 1 + size;

    if offset >= data.len() {
        return Err("file ends before the dialog-cursor block".to_string());
    }
    let block_size = usize::from(data[offset]);
    offset += 1;
    let block = &data[offset..data.len().min(offset + block_size)];
    if block.len() != block_size {
        return Err("file ends inside the dialog-cursor block".to_string());
    }
    offset += block_size;

    // Both trailing blocks are optional: LoadPalFromFile reads a longint and
    // gives up quietly unless it spells VGAP, so a truncated palette is a
    // valid one rather than an error.
    let tag_at = |offset: usize, tag: &[u8]| data.get(offset..offset + 4) == Some(tag);
    let mut dac = None;
    let mut blink = None;
    if tag_at(offset, b"VGAP") {
        offset += 4;
        let Some(raw) = data.get(offset..offset + 48) else {
            return Err("file ends inside the VGAP block".to_string());
        };
        dac = Some(std::array::from_fn(|i| (raw[i], raw[16 + i], raw[32 + i])));
        offset += 48;
        if tag_at(offset, b"BLNK") {
            offset += 4;
            let Some(&value) = data.get(offset) else {
                return Err("file ends inside the BLNK block".to_string());
            };
            blink = Some(value != 0);
            offset += 1;
        }
    }

    if offset != data.len() {
        return Err(format!(
            "{} trailing bytes not accounted for",
            data.len() - offset
        ));
    }

    let mut attribute_list = vec![0];
    attribute_list.extend_from_slice(attributes);
    Ok(Palette {
        attribute_list,
        cursor: decode_cursor(block)?,
        dac,
        blink,
    })
}

// -- emitting -----------------------------------------------------------------

/// A six-bit DAC triple as `#rrggbb`.
///
/// `v * 255 / 63` never lands on a half for a six-bit `v`, so rounding half
/// up here agrees with Python's half-to-even.
fn hex((red, green, blue): Rgb) -> String {
    let widen = |value: u8| (u32::from(value) * 255 + 31) / 63;
    format!("#{:02x}{:02x}{:02x}", widen(red), widen(green), widen(blue))
}

/// `-- Group ------` padded to a common width, as both outputs head a group.
fn group_rule(group: &str, width: usize) -> String {
    let dashes = width.saturating_sub(group.chars().count()).max(3);
    format!("-- {group} {}", "-".repeat(dashes))
}

/// Render `palette` as a theme sheet: variable definitions and nothing else.
///
/// A theme redefines the names `navigator.nss` already reads and is loaded
/// after it, so it needs no rules of its own -- which is also why a slot no
/// rule reads yet can be carried along at no cost.
fn to_nss(palette: &Palette, name: &str, source: &str, description: &str) -> String {
    let custom = palette.has_custom_dac();
    let departure = |index: usize| {
        DEPARTURES
            .iter()
            .find(|departure| departure.0 == name && departure.1 == index)
    };
    let spell = |shade: Shade| match shade {
        Shade::Hex(text) => text.to_string(),
        Shade::Index(index) if custom => format!("$dn-{}", DOS_COLORS[index]),
        Shade::Index(index) => DOS_COLORS[index].to_string(),
    };
    let color = |index: usize| {
        let (fg, bg) = palette.split(index);
        let (mut fg, mut bg) = (Shade::Index(fg), Shade::Index(bg));
        if let Some(&(_, _, new_fg, new_bg, _)) = departure(index) {
            fg = new_fg.unwrap_or(fg);
            bg = new_bg.unwrap_or(bg);
        }
        (spell(fg), spell(bg))
    };

    let mut out: Vec<String> = [
        "/*".to_string(),
        format!(" * {description} -- DOS Navigator's {source}."),
        " *".to_string(),
        " * Generated by tools/palconv.py; edit that, or the .PAL, not this.".to_string(),
        " * Load it after navigator.nss, whose rules read the names below:".to_string(),
        " *".to_string(),
        format!(" *     python -m navigator --theme {name}"),
        " *".to_string(),
    ]
    .into();
    if let (true, Some(dac)) = (custom, palette.dac) {
        out.extend(
            [
                " * This palette reprograms the sixteen VGA colour registers, so the",
                " * sixteen names are pinned to the values it asks for rather than",
                " * left to the terminal's own theme.  That is the whole difference",
                " * between it and a palette that only rearranges attributes.",
                " */",
                "",
                "/* The adapter's colour registers, six bits per channel widened to eight. */",
            ]
            .map(String::from),
        );
        out.extend((0..16).map(|i| format!("$dn-{}: {};", DOS_COLORS[i], hex(dac[i]))));
        out.push(String::new());
    } else {
        out.extend(
            [
                " * The palette leaves the sixteen VGA colour registers alone, so the",
                " * colours below are named rather than pinned -- a name meaning the",
                " * value the standard IBM DAC held, which is what Navigator paints",
                " * unless `--palette terminal' hands the question to the terminal's",
                " * own theme.",
                " */",
                "",
            ]
            .map(String::from),
        );
    }

    out.extend(
        [
            "/* All 144 entries DOS Navigator's Colors dialog exposes, in its groups and",
            "   its order. `>' marks the ones navigator.nss reads today; the rest are one",
            "   rule away from being live, and are carried rather than dropped. */",
        ]
        .map(String::from),
    );
    let mut group = None;
    for slot in slots() {
        if group != Some(slot.group) {
            group = Some(slot.group);
            out.push(String::new());
            out.push(format!("/* {} */", group_rule(slot.group, 68)));
        }
        let (fg, bg) = color(slot.index);
        let definition = format!("${}-fg: {fg};", slot.name);
        let mut comment = slot.comment();
        if let Some(&(_, _, _, _, why)) = departure(slot.index) {
            let (was_fg, was_bg) = palette.split(slot.index);
            comment += &format!(
                " -- Navigator: {why}; the .PAL has {} on {}",
                DOS_COLORS[was_fg], DOS_COLORS[was_bg]
            );
        }
        out.push(format!("{definition:<38}/*{comment} */"));
        out.push(format!("${}-bg: {bg};", slot.name));
    }

    let all = slots();
    out.extend(
        [
            "",
            "/* -- Navigator's own: no DN slot ---------------------------------------- */",
            "/* Each is an alias of the slot it names, so this palette colours it too. */",
        ]
        .map(String::from),
    );
    for (variable, derived, why) in DERIVED {
        let (mut fg, mut bg, mut comment) = match derived {
            Derived::Slot(index) => {
                let stem = all
                    .iter()
                    .find(|slot| slot.index == index)
                    .expect("a derived variable names a slot")
                    .name;
                (
                    format!("${stem}-fg"),
                    format!("${stem}-bg"),
                    format!("  {why} [{index}]"),
                )
            }
            Derived::Colors(fg, bg) => (
                spell(Shade::Index(fg)),
                spell(Shade::Index(bg)),
                format!("  {why}"),
            ),
        };
        if let Some(&(_, _, new_fg, new_bg, reason)) = DERIVED_DEPARTURES
            .iter()
            .find(|departure| departure.0 == name && departure.1 == variable)
        {
            fg = new_fg.map_or(fg, spell);
            bg = new_bg.map_or(bg, spell);
            comment += &format!(" -- Navigator: {reason}");
        }
        let definition = format!("${variable}-fg: {fg};");
        out.push(format!("{definition:<38}/*{comment} */"));
        out.push(format!("${variable}-bg: {bg};"));
    }

    if let Some(cursor) = &palette.cursor {
        out.extend([
            String::new(),
            "/* The rest of the .PAL, for the record. Every palette also stores where".to_string(),
            "   the cursor was in DOS Navigator's own Colors dialog when it was saved:".to_string(),
            format!("   {cursor}."),
            "   Window state rather than colour, and the group numbers name a group".to_string(),
            "   list no surviving source has -- these palettes were written by a build".to_string(),
            format!(
                "   with {} colour groups, and 1.51's DN.DNR defines 20. Carried as a",
                cursor.group_count()
            ),
            "   comment so that decoding the file is not the same as discarding it. */".to_string(),
        ]);
    }
    out.push(String::new());
    out.join("\n")
}

// -- re-deriving the name table -----------------------------------------------

/// The box-drawing characters DN.DNR indents nested group names with, in both
/// the Unicode the file is usually read as and the code page 437 bytes it
/// holds, read as Latin-1.
const BOX: &[char] = &[
    '│', '├', '└', '─', ' ', '\u{b3}', '\u{c3}', '\u{c0}', '\u{c4}',
];

/// `'Cur. line comments'` -> `'cur-line-comments'`.
fn slug(text: &str) -> String {
    let mut out = String::new();
    for character in text.to_lowercase().chars() {
        if character.is_ascii_lowercase() || character.is_ascii_digit() {
            out.push(character);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// Python's `repr` of a string, for quoting a line in an error.
fn quoted(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ if character == quote => {
                out.push('\\');
                out.push(character);
            }
            _ => out.push(character),
        }
    }
    out.push(quote);
    out
}

/// `'name', 12` at the start of `text`: a quoted item, `''` standing for a
/// quote, then a comma and a palette index.
fn color_item(text: &str) -> Option<(String, usize)> {
    let mut rest = text.strip_prefix('\'')?;
    let mut item = String::new();
    loop {
        let quote = rest.find('\'')?;
        item.push_str(&rest[..quote]);
        rest = &rest[quote + 1..];
        match rest.strip_prefix('\'') {
            Some(after) => {
                item.push('\'');
                rest = after;
            }
            None => break,
        }
    }
    let rest = rest.trim_start().strip_prefix(',')?.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((item, digits.parse().ok()?))
}

/// The `COLORDIALOG` section of a `DN.DNR`, as [`ENTRIES`] rows.
///
/// The group tree is reconstructed from the box-drawing prefix, because the
/// names alone are ambiguous -- depth is one per leading `|` plus one if the
/// prefix has a corner in it at all.
fn parse_dnr(text: &str) -> Result<Vec<(String, usize, String, String)>, String> {
    // ASCII case-folding keeps every byte where it was, so positions found in
    // the folded text hold in the original.
    let upper = text.to_ascii_uppercase();
    let start = upper
        .find("COLORDIALOG")
        .ok_or_else(|| "no COLORDIALOG section".to_string())?;
    // Python's slice to `find(...)`, which is -1 -- all but the last
    // character -- when there is no END.
    let end = match upper[start..].find("\nEND") {
        Some(offset) => start + offset,
        None => text
            .char_indices()
            .last()
            .map_or(start, |(last, _)| last.max(start)),
    };
    let section = &text[start..end];

    let mut stack: Vec<String> = Vec::new();
    let mut rows = Vec::new();
    for line in section.lines() {
        let line = line.trim();
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("COLORGROUP") {
            let name = line["ColorGroup".len()..]
                .trim()
                .trim_matches(',')
                .trim()
                .trim_matches('\'');
            let bare = name.trim_start_matches(BOX);
            let prefix = &name[..name.len() - bare.len()];
            let mut depth = prefix.matches(['│', '\u{b3}']).count();
            if prefix.contains(['├', '└', '\u{c3}', '\u{c0}']) {
                depth += 1;
            }
            stack.truncate(depth);
            stack.push(bare.to_string());
        } else if upper.starts_with("COLORITEM") {
            let rest = line["ColorItem".len()..].trim();
            let (item, index) = color_item(rest)
                .ok_or_else(|| format!("cannot read COLORITEM: {}", quoted(line)))?;
            let Some(group) = stack.last() else {
                return Err("COLORITEM before any COLORGROUP".to_string());
            };
            let path = stack.join("/");
            let Some((_, stem)) = GROUP_SLUGS.iter().find(|(known, _)| *known == path) else {
                return Err(format!(
                    "no stem for group {}; add one to GROUP_SLUGS",
                    quoted(&path)
                ));
            };
            let name = match HAND_NAMED.iter().find(|(named, _)| *named == index) {
                Some((_, name)) => name.to_string(),
                None => format!("{stem}-{}", slug(&item)),
            };
            rows.push((name, index, group.clone(), item));
        }
    }
    Ok(rows)
}

/// An [`ENTRIES`] literal for pasting back into this file.
fn entries_source(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let rows = parse_dnr(&from_cp437(&bytes))?;
    let mut names: Vec<&str> = rows.iter().map(|row| row.0.as_str()).collect();
    let mut indices: Vec<usize> = rows.iter().map(|row| row.1).collect();
    names.sort_unstable();
    indices.sort_unstable();
    if names.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(format!("duplicate name in {}", path.display()));
    }
    if indices.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(format!("duplicate index in {}", path.display()));
    }

    let mut out = format!("// {} entries from {}\n", rows.len(), path.display());
    let _ = writeln!(
        out,
        "const ENTRIES: [(&str, usize, &str, &str); {}] = [",
        rows.len()
    );
    let mut group = None;
    for (name, index, group_label, item) in &rows {
        if group != Some(group_label) {
            group = Some(group_label);
            let _ = writeln!(out, "    // {}", group_rule(group_label, 66));
        }
        let _ = writeln!(
            out,
            "    (\"{name}\", {index}, \"{group_label}\", \"{item}\"),"
        );
    }
    out.push_str("];");
    Ok(out)
}

// -- the command line ---------------------------------------------------------

/// `_SPRING` -> `vga-spring`; `NORTON` -> `norton`.
///
/// The three palettes DESCRIPT.ION calls "VGA" are exactly the three whose
/// names start with an underscore, and they are the ones that reprogram the
/// colour registers.  Keeping that in the filename keeps the set readable.
fn theme_name(stem: &str) -> String {
    let stem = stem.to_lowercase();
    match stem.strip_prefix('_') {
        Some(rest) => format!("vga-{rest}"),
        None => stem,
    }
}

/// Python's `str.title()`: a letter after a letter is lowered, any other is
/// raised -- the fallback description, `_BLUE` -> `_Blue`.
fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut after_letter = false;
    for character in text.chars() {
        if after_letter {
            out.extend(character.to_lowercase());
        } else {
            out.extend(character.to_uppercase());
        }
        after_letter = character.is_alphabetic();
    }
    out
}

/// Code page 437 above ASCII, as DOS wrote `DESCRIPT.ION` and `DN.DNR`.
const CP437_HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";

fn from_cp437(bytes: &[u8]) -> String {
    let high: Vec<char> = CP437_HIGH.chars().collect();
    bytes
        .iter()
        .map(|&byte| match byte {
            0..=0x7F => char::from(byte),
            _ => high[usize::from(byte - 0x80)],
        })
        .collect()
}

/// DOS Navigator's own one-line description of each palette, if shipped.
fn descriptions(source: &Path) -> Vec<(String, String)> {
    let Ok(bytes) = std::fs::read(source.join("DESCRIPT.ION")) else {
        return Vec::new();
    };
    let text = from_cp437(&bytes);
    let mut found: Vec<(String, String)> = Vec::new();
    // Python's `splitlines`, for the separators code page 437 can produce.
    let lines = text.split_terminator(['\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e']);
    for line in lines {
        let (filename, description) = line.split_once(' ').unwrap_or((line, ""));
        let filename = filename.to_uppercase();
        if filename.ends_with(".PAL") && !description.trim().is_empty() {
            let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
            match found.iter_mut().find(|(name, _)| *name == filename) {
                Some(entry) => entry.1 = description,
                None => found.push((filename, description)),
            }
        }
    }
    found
}

fn dump(path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    let palette = decode(&bytes)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let blink = match palette.blink {
        None => "None",
        Some(true) => "True",
        Some(false) => "False",
    };
    let dac = if palette.has_custom_dac() {
        "custom"
    } else {
        "standard"
    };
    println!(
        "{name}: {} entries, blink={blink}, DAC={dac}",
        palette.attribute_list.len() - 1
    );
    let mut group = None;
    for slot in slots() {
        if group != Some(slot.group) {
            group = Some(slot.group);
            println!("  {}", group_rule(slot.group, 60));
        }
        let (fg, bg) = palette.split(slot.index);
        let mark = if slot.is_live { ">" } else { " " };
        println!(
            " {mark} [{:>3}] {:<28} {:02X}  {:<14} on {:<14} {}",
            slot.index,
            slot.name,
            palette.attribute_list[slot.index],
            DOS_COLORS[fg],
            DOS_COLORS[bg],
            slot.item
        );
    }
    let cursor = palette
        .cursor
        .as_ref()
        .map_or_else(|| "None".to_string(), ToString::to_string);
    println!("\n  Colors dialog cursor: {cursor}");
    Ok(())
}

const USAGE: &str = "usage: palconv [-h] [--out OUT] [--dump DUMP] [--names DN.DNR] [source]";

const HELP: &str = "\
Convert DOS Navigator ``.PAL`` colour palettes into navkit ``.nss`` sheets.

positional arguments:
  source          the COLORS directory of a DOS Navigator distribution

options:
  -h, --help      show this help message and exit
  --out OUT       where to write the generated .nss sheets
  --dump DUMP     print one .PAL's decoded slots and stop
  --names DN.DNR  re-derive the ENTRIES table from a resource script and stop";

/// What the command line asked for.
#[derive(Debug, Default, PartialEq)]
struct Arguments {
    source: Option<PathBuf>,
    out: Option<PathBuf>,
    dump: Option<PathBuf>,
    names: Option<PathBuf>,
    is_help: bool,
}

/// Read the command line, as Python's argparse did.
fn parse_arguments(arguments: &[String]) -> Result<Arguments, String> {
    let mut parsed = Arguments::default();
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        let mut option_value = |option: &str| match argument.strip_prefix(&format!("{option}=")) {
            Some(value) => Ok(Some(PathBuf::from(value))),
            None if argument == option => match rest.next() {
                Some(value) => Ok(Some(PathBuf::from(value))),
                None => Err(format!("argument {option}: expected one argument")),
            },
            None => Ok(None),
        };
        if let Some(out) = option_value("--out")? {
            parsed.out = Some(out);
        } else if let Some(dump) = option_value("--dump")? {
            parsed.dump = Some(dump);
        } else if let Some(names) = option_value("--names")? {
            parsed.names = Some(names);
        } else if argument == "-h" || argument == "--help" {
            parsed.is_help = true;
        } else if argument.starts_with('-') && argument.len() > 1 || parsed.source.is_some() {
            return Err(format!("unrecognized arguments: {argument}"));
        } else {
            parsed.source = Some(PathBuf::from(argument));
        }
    }
    Ok(parsed)
}

/// Report a command-line mistake the way argparse does, with status 2.
fn usage_error(message: &str) -> ExitCode {
    eprintln!("{USAGE}\npalconv: error: {message}");
    ExitCode::from(2)
}

/// Every `.PAL` under `source`: the upper-case ones sorted, then the lower.
fn palettes(source: &Path) -> Vec<PathBuf> {
    let by_extension = |extension: &str| {
        let mut found: Vec<PathBuf> = std::fs::read_dir(source)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(extension))
            })
            .collect();
        found.sort();
        found
    };
    let mut found = by_extension(".PAL");
    found.extend(by_extension(".pal"));
    found
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments = match parse_arguments(&arguments) {
        Ok(arguments) => arguments,
        Err(message) => return usage_error(&message),
    };
    if arguments.is_help {
        println!("{USAGE}\n\n{HELP}");
        return ExitCode::SUCCESS;
    }
    if let Some(path) = &arguments.names {
        return match entries_source(path) {
            Ok(source) => {
                println!("{source}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("{}: {error}", path.display());
                ExitCode::FAILURE
            }
        };
    }
    if let Some(path) = &arguments.dump {
        return match dump(path) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{}: {error}", path.display());
                ExitCode::FAILURE
            }
        };
    }
    let (Some(source), Some(out)) = (&arguments.source, &arguments.out) else {
        return usage_error("a source directory and --out are both required");
    };

    let palette_list = palettes(source);
    if palette_list.is_empty() {
        return usage_error(&format!("no .PAL files under {}", source.display()));
    }

    let description_list = descriptions(source);
    if let Err(error) = std::fs::create_dir_all(out) {
        eprintln!("{}: {error}", out.display());
        return ExitCode::FAILURE;
    }
    for path in palette_list {
        let file_name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let palette = match std::fs::read(&path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| decode(&bytes))
        {
            Ok(palette) => palette,
            Err(error) => {
                eprintln!("{file_name}: {error}");
                return ExitCode::FAILURE;
            }
        };
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let name = theme_name(&stem);
        let target = out.join(format!("{name}.nss"));
        let upper = file_name.to_uppercase();
        let description = description_list
            .iter()
            .find(|(filename, _)| *filename == upper)
            .map_or_else(|| title_case(&stem), |(_, text)| text.clone());
        let sheet = to_nss(&palette, &name, &file_name, &description);
        if let Err(error) = std::fs::write(&target, sheet) {
            eprintln!("{}: {error}", target.display());
            return ExitCode::FAILURE;
        }
        let mut line = format!("{file_name} -> {}", target.display());
        if palette.has_custom_dac() {
            let _ = write!(line, "  (custom VGA registers)");
        }
        println!("{line}");
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests;
