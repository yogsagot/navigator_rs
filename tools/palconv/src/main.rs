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
//! | `u8`       | length of the file-highlight index block, `0` or `2 + ColorIndexes^.ColorSize` -- always 24 here |
//! | `24 x u8`  | that block: which highlight group each of the five user-defined file masks paints in.  Not decoded; the masks it indexes live in the configuration, not here |
//! | `4 x u8`   | the literal `VGAP` |
//! | `48 x u8`  | the VGA DAC: `R[16]`, then `G[16]`, then `B[16]`, planar rather than interleaved, six bits per channel |
//! | `4 x u8`   | the literal `BLNK` |
//! | `u8`       | `CurrentBlink` -- `0` in every shipped palette |
//!
//! Every shipped palette is exactly 311 bytes and ends flush with the blink
//! byte.  The two trailing blocks are optional on read: `LoadPalFromFile`
//! stops if the `VGAP` tag is not where it expects it, so a palette may legally
//! end after the highlight indexes.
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
//! # Which byte is which
//!
//! The 228 bytes are one flat array, and nothing in the file says what any of
//! them is for.  Turbo Vision resolves a colour by walking the view tree: each
//! view publishes a palette string that maps its own local colour numbers into
//! its owner's, and the application's palette -- `CColor` in `DNAPP.PAS` -- is
//! where the walk ends.  So a slot's meaning is the composition of the strings
//! along one path, and [`SLOTS`] below is that composition worked out by hand
//! for the paths this application currently paints.  Each entry cites the
//! chain it came from; `COLORSEL.PAS` builds the same table at runtime from
//! the `dlgColors` resource in `DN.DLG`, which is where the names DOS
//! Navigator itself shows the user live.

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
/// matching this one is emitted as colour names, so the terminal's own theme
/// still applies; one that does not has reprogrammed the adapter and is
/// emitted as the exact `#rrggbb` it asked for.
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
/// `index` is one-based, as Turbo Vision indexes it.  `chain` records how the
/// number was arrived at, and is written into the generated sheet so the next
/// person to doubt it can follow the same path through the Pascal.
struct Slot {
    name: &'static str,
    index: usize,
    chain: &'static str,
    is_live: bool,
}

const fn slot(name: &'static str, index: usize, chain: &'static str) -> Slot {
    Slot {
        name,
        index,
        chain,
        is_live: true,
    }
}

const fn waiting(name: &'static str, index: usize, chain: &'static str) -> Slot {
    Slot {
        name,
        index,
        chain,
        is_live: false,
    }
}

/// The chains, once, so the citations below stay short:
///
/// `CColor` (DNAPP.PAS:74) is the application palette, and a view inserted
/// straight into the desktop indexes it directly -- `TGroup` publishes no
/// palette of its own.
///
/// * `TBackground`  -> `CBackground = #1`                    (DNAPP.PAS)
/// * `TMenuView`, `TStatusLine` -> `#2#3#4#5#6#7`            (MENUS.PAS:63)
/// * `TDoubleWindow` -> `CDoubleWindow`                      (DBLWND.PAS)
///   which is the two-panel window, and everything inside a panel reaches
///   `CColor` through it:
///   `TFrame` -> `CFrame = #1#1#2#2#3`                       (VIEWS.PAS)
///   `TScrollBar` -> `CScrollBar = #4#5#5`                   (VIEWS.PAS)
///   `TFilePanel` -> `CPanel`                                (FLPANEL.PAS)
///   `TTopView` -> `CTopView = #11#12`                       (FLPANEL.PAS)
const SLOTS: [Slot; 22] = [
    // -- what the sheet's rules use today ------------------------------------
    slot("desktop", 1, "CBackground[1]"),
    slot("bar", 2, "CMenuView/CStatusLine[1] normal text"),
    slot("bar-key", 4, "CMenuView/CStatusLine[3] shortcut"),
    slot("panel", 85, "CDoubleWindow[6] -> CPanel[1] normal text"),
    slot("cursor", 88, "CDoubleWindow[9] -> CPanel[4] cursor"),
    slot(
        "active-title",
        90,
        "CDoubleWindow[11] -> CTopView[1] focused",
    ),
    slot("title", 91, "CDoubleWindow[12] -> CTopView[2] unfocused"),
    slot(
        "directory",
        172,
        "CDoubleWindow[33] -> CPanel[7] ttDirectory",
    ),
    // -- decoded, and waiting for the widget that paints it ------------------
    waiting("bar-disabled", 3, "CMenuView/CStatusLine[2]"),
    waiting("bar-selected", 5, "CMenuView/CStatusLine[4]"),
    waiting("bar-selected-disabled", 6, "CMenuView/CStatusLine[5]"),
    waiting("bar-selected-key", 7, "CMenuView/CStatusLine[6]"),
    waiting("frame", 80, "CDoubleWindow[1] -> CFrame[1,2] passive"),
    waiting("active-frame", 81, "CDoubleWindow[2] -> CFrame[3,4] active"),
    waiting("frame-icon", 82, "CDoubleWindow[3] -> CFrame[5]"),
    waiting("scrollbar-page", 83, "CDoubleWindow[4] -> CScrollBar[1]"),
    waiting("scrollbar-arrow", 84, "CDoubleWindow[5] -> CScrollBar[2,3]"),
    waiting(
        "divider",
        86,
        "CDoubleWindow[7] -> CPanel[2] column divider",
    ),
    waiting("marked", 87, "CDoubleWindow[8] -> CPanel[3] tagged file"),
    waiting("marked-cursor", 89, "CDoubleWindow[10] -> CPanel[5]"),
    waiting("executable", 173, "CDoubleWindow[34] -> CPanel[8] ttExec"),
    waiting("archive", 174, "CDoubleWindow[35] -> CPanel[9] ttArc"),
];

/// One decoded `.PAL`.
#[derive(Debug, PartialEq)]
struct Palette {
    /// The application palette, one-based: `attribute_list[0]` is a filler
    /// so that `attribute_list[85]` is what Turbo Vision calls entry 85.
    attribute_list: Vec<u8>,
    /// The file-highlight index block, kept verbatim and otherwise unread.
    indexes: Vec<u8>,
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
    let longest = SLOTS.iter().map(|slot| slot.index).max().unwrap_or(0);
    if size < longest {
        return Err(format!("palette has only {size} entries; too short to map"));
    }
    let mut offset = 1 + size;

    if offset >= data.len() {
        return Err("file ends before the highlight index block".to_string());
    }
    let index_size = usize::from(data[offset]);
    offset += 1;
    let indexes = &data[offset..data.len().min(offset + index_size)];
    if indexes.len() != index_size {
        return Err("file ends inside the highlight index block".to_string());
    }
    offset += index_size;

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
        indexes: indexes.to_vec(),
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

/// Render `palette` as a theme sheet: variable definitions and nothing else.
///
/// A theme redefines the names `navigator.nss` already reads and is loaded
/// after it, so it needs no rules of its own -- which is also why a slot no
/// rule reads yet can be carried along at no cost.
fn to_nss(palette: &Palette, name: &str, source: &str, description: &str) -> String {
    let custom = palette.has_custom_dac();
    let color = |index: usize| {
        let (fg, bg) = palette.split(index);
        if custom {
            (
                format!("$dn-{}", DOS_COLORS[fg]),
                format!("$dn-{}", DOS_COLORS[bg]),
            )
        } else {
            (DOS_COLORS[fg].to_string(), DOS_COLORS[bg].to_string())
        }
    };

    let mut out: Vec<String> = [
        "/*".to_string(),
        format!(" * {description} -- DOS Navigator's {source}."),
        " *".to_string(),
        " * Generated by tools/palconv.py; edit that, or the .PAL, not this.".to_string(),
        " * Load it after navigator.nss, which declares every name below:".to_string(),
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
                " * colours below are named rather than pinned and the terminal's own",
                " * theme still decides what, say, `cyan' looks like.",
                " */",
                "",
            ]
            .map(String::from),
        );
    }

    for is_live in [true, false] {
        if is_live {
            out.push("/* What the rules in navigator.nss read. */".to_string());
        } else {
            out.extend(
                [
                    "",
                    "/* Decoded from the same palette, and read by nothing yet.  Each is one",
                    "   rule away from being live, so they are carried rather than dropped. */",
                ]
                .map(String::from),
            );
        }
        for slot in SLOTS.iter().filter(|slot| slot.is_live == is_live) {
            let (fg, bg) = color(slot.index);
            out.push(format!("/* [{:>3}] {} */", slot.index, slot.chain));
            out.push(format!("${}-fg: {fg};", slot.name));
            out.push(format!("${}-bg: {bg};", slot.name));
        }
    }
    out.push(String::new());
    out.join("\n")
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

/// Code page 437 above ASCII, as DOS wrote `DESCRIPT.ION`.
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
        "{name}: {} entries, {} index bytes, blink={blink}, DAC={dac}",
        palette.attribute_list.len() - 1,
        palette.indexes.len()
    );
    for slot in &SLOTS {
        let (fg, bg) = palette.split(slot.index);
        let mark = if slot.is_live { " " } else { "-" };
        println!(
            " {mark} [{:>3}] {:<22} {:02X}  {:<14} on {:<14} {}",
            slot.index,
            slot.name,
            palette.attribute_list[slot.index],
            DOS_COLORS[fg],
            DOS_COLORS[bg],
            slot.chain
        );
    }
    Ok(())
}

const USAGE: &str = "usage: palconv [-h] [--out OUT] [--dump DUMP] [source]";

const HELP: &str = "\
Convert DOS Navigator ``.PAL`` colour palettes into navkit ``.nss`` sheets.

positional arguments:
  source       the COLORS directory of a DOS Navigator distribution

options:
  -h, --help   show this help message and exit
  --out OUT    where to write the generated .nss sheets
  --dump DUMP  print one .PAL's decoded slots and stop";

/// What the command line asked for.
#[derive(Debug, Default, PartialEq)]
struct Arguments {
    source: Option<PathBuf>,
    out: Option<PathBuf>,
    dump: Option<PathBuf>,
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
