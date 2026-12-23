use super::*;

/// A palette as DOS Navigator stores one: every attribute `attribute`, the
/// 24-byte dialog-cursor block (group 5 of 22), then the optional VGAP and
/// BLNK blocks.
fn stored(attribute: u8, dac: Option<[Rgb; 16]>, blink: Option<u8>) -> Vec<u8> {
    let mut data = vec![228];
    data.extend(std::iter::repeat_n(attribute, 228));
    data.push(24);
    data.extend([5, 22]);
    data.extend(0..22);
    if let Some(dac) = dac {
        data.extend_from_slice(b"VGAP");
        data.extend(dac.iter().map(|rgb| rgb.0));
        data.extend(dac.iter().map(|rgb| rgb.1));
        data.extend(dac.iter().map(|rgb| rgb.2));
        if let Some(blink) = blink {
            data.extend_from_slice(b"BLNK");
            data.push(blink);
        }
    }
    data
}

#[test]
fn a_shipped_palette_is_311_bytes_and_decodes_whole() {
    let data = stored(0x1F, Some(STANDARD_DAC), Some(0));
    assert_eq!(data.len(), 311);
    let palette = decode(&data).unwrap();
    assert_eq!(palette.attribute_list.len(), 229); // one-based
    assert_eq!(palette.blink, Some(false));
    assert!(!palette.has_custom_dac());
    // DOS order: 1 is blue, 15 white.
    assert_eq!(palette.split(85), (15, 1));
    let cursor = palette.cursor.unwrap();
    assert_eq!((cursor.group, cursor.group_count()), (5, 22));
    assert!(
        cursor
            .to_string()
            .starts_with("group 5 of 22, items 0 1 2 ")
    );
}

#[test]
fn the_dialog_cursor_block_must_be_framed_as_it_claims() {
    assert_eq!(decode_cursor(&[]), Ok(None));
    assert_eq!(
        decode_cursor(&[1]).unwrap_err(),
        "dialog-cursor block is too short for its header"
    );
    assert_eq!(
        decode_cursor(&[0, 3, 1]).unwrap_err(),
        "dialog-cursor block says 3 groups but carries 1"
    );
}

#[test]
fn the_tables_agree_with_each_other() {
    // Python checked these as it imported the module.
    let mut names: Vec<&str> = ENTRIES.iter().map(|entry| entry.0).collect();
    let mut indices: Vec<usize> = ENTRIES.iter().map(|entry| entry.1).collect();
    names.sort_unstable();
    names.dedup();
    indices.sort_unstable();
    indices.dedup();
    assert_eq!(names.len(), ENTRIES.len(), "duplicate variable name");
    assert_eq!(indices.len(), ENTRIES.len(), "duplicate palette index");
    assert_eq!(ENTRIES.len(), 144);
    let referenced = HAND_NAMED
        .iter()
        .map(|entry| entry.0)
        .chain(CHAINS.iter().map(|entry| entry.0))
        .chain(LIVE);
    for index in referenced {
        assert!(indices.contains(&index), "{index} is not an entry");
    }
    // A hand-named entry carries its hand-given name.
    for (index, name) in HAND_NAMED {
        let entry = ENTRIES.iter().find(|entry| entry.1 == index).unwrap();
        assert_eq!(entry.0, name, "entry {index}");
    }
}

#[test]
fn the_trailing_blocks_are_optional() {
    let palette = decode(&stored(0x07, None, None)).unwrap();
    assert_eq!((palette.dac, palette.blink), (None, None));
    let palette = decode(&stored(0x07, Some(STANDARD_DAC), None)).unwrap();
    assert_eq!(palette.blink, None);
}

#[test]
fn bit_seven_is_a_bright_background_unless_blinking() {
    let palette = decode(&stored(0xF0, Some(STANDARD_DAC), Some(0))).unwrap();
    assert_eq!(palette.split(1), (0, 15));
    let palette = decode(&stored(0xF0, Some(STANDARD_DAC), Some(1))).unwrap();
    assert_eq!(palette.split(1), (0, 7));
}

#[test]
fn a_damaged_file_says_where() {
    assert_eq!(decode(&[]).unwrap_err(), "file is empty");
    assert_eq!(
        decode(&[5, 1, 2]).unwrap_err(),
        "palette claims 5 bytes, 2 present"
    );
    let mut short = vec![100];
    short.extend([0; 100]);
    assert_eq!(
        decode(&short).unwrap_err(),
        "palette has only 100 entries; too short to map"
    );
    let whole = stored(0, Some(STANDARD_DAC), Some(0));
    assert_eq!(
        decode(&whole[..229]).unwrap_err(),
        "file ends before the dialog-cursor block"
    );
    assert_eq!(
        decode(&whole[..240]).unwrap_err(),
        "file ends inside the dialog-cursor block"
    );
    assert_eq!(
        decode(&whole[..270]).unwrap_err(),
        "file ends inside the VGAP block"
    );
    assert_eq!(
        decode(&whole[..310]).unwrap_err(),
        "file ends inside the BLNK block"
    );
    let mut longer = whole.clone();
    longer.extend([0, 0]);
    assert_eq!(
        decode(&longer).unwrap_err(),
        "2 trailing bytes not accounted for"
    );
}

#[test]
fn a_reprogrammed_adapter_pins_the_colours() {
    let mut dac = STANDARD_DAC;
    dac[4] = (50, 0, 0);
    let palette = decode(&stored(0x14, Some(dac), Some(0))).unwrap();
    assert!(palette.has_custom_dac());
    let sheet = to_nss(&palette, "vga-test", "_TEST.PAL", "VGA");
    assert!(sheet.contains("$dn-red: #ca0000;"), "{sheet}");
    assert!(
        sheet.contains("$panel-fg: $dn-red;                   /*> [ 85] Normal text -- CDoubleWindow[6] -> CPanel[1] */
$panel-bg: $dn-blue;"),
        "{sheet}"
    );
}

/// Python's `DEPARTURES`: a slot drawn otherwise than the palette says keeps
/// its departure on regeneration, and says so beside it.
#[test]
fn a_departure_is_applied_and_marked() {
    // DEFAULT.PAL's `$87`: light grey on dark grey.
    let palette = decode(&stored(0x87, Some(STANDARD_DAC), Some(0))).unwrap();
    let sheet = to_nss(&palette, "default", "DEFAULT.PAL", "Default");
    assert!(
        sheet.contains("$viewer-normal-text-fg: #d8d8d8;      /*  [117] Normal text -- Navigator: lighter text, for contrast; the .PAL has light_gray on dark_gray */
$viewer-normal-text-bg: dark_gray;"),
        "{sheet}"
    );
    let other = to_nss(&palette, "other", "OTHER.PAL", "Other");
    assert!(
        other.contains("$viewer-normal-text-fg: light_gray;"),
        "{other}"
    );
}

/// Python's `DERIVED`: a variable DN had no slot for is an alias of the slot
/// it names, unless the theme departs from it, which it then says.
#[test]
fn a_derived_variable_aliases_its_slot_unless_the_theme_departs() {
    let palette = decode(&stored(0x87, Some(STANDARD_DAC), Some(0))).unwrap();
    let other = to_nss(&palette, "other", "OTHER.PAL", "Other");
    assert!(
        other.contains(
            "$image-fg: $highlight-custom-1-fg;    /*  images -- DN's Custom 1 [175] */
$image-bg: $highlight-custom-1-bg;"
        ),
        "{other}"
    );
    assert!(
        other.contains("$temp-fg: $panel-fg;") && other.contains("$temp-bg: $panel-bg;"),
        "{other}"
    );
    let default = to_nss(&palette, "default", "DEFAULT.PAL", "Default");
    assert!(
        default.contains(
            "$symlink-fg: light_gray;              /*  a symlink -- Midnight Commander's class, on Custom 1 [175] -- Navigator: MC's link colour; the alias would match images */
$symlink-bg: $highlight-custom-1-bg;"
        ),
        "{default}"
    );
    assert!(default.contains("$source-fg: #87afff;"), "{default}");
    // No slot fits a root session's titles: a colour pair, written as colours.
    assert!(
        other.contains(
            "$root-title-fg: white;                /*  a title while running as root -- no slot */
$root-title-bg: red;"
        ),
        "{other}"
    );
}

#[test]
fn a_standard_adapter_names_the_colours() {
    let palette = decode(&stored(0x14, Some(STANDARD_DAC), Some(0))).unwrap();
    let sheet = to_nss(&palette, "test", "TEST.PAL", "Test");
    assert!(!sheet.contains("$dn-"), "{sheet}");
    assert!(
        sheet.contains("$panel-fg: red;                       /*> [ 85] Normal text -- CDoubleWindow[6] -> CPanel[1] */
$panel-bg: blue;"),
        "{sheet}"
    );
    // An entry no rule reads, and with no chain worked out for it.
    assert!(sheet.contains(
        "$dbase-cursor-fg: red;                /*  [171] Cursor */
"
    ));
    // The dialog's cursor is kept as a comment.
    assert!(sheet.contains(
        "   group 5 of 22, items 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21.
"
    ));
    // Every entry, each a fore- and a background, and Navigator's own.
    assert_eq!(sheet.matches("-fg: ").count(), 144 + DERIVED.len());
    assert_eq!(sheet.matches("-bg: ").count(), 144 + DERIVED.len());
}

#[test]
fn six_bit_channels_widen_to_eight() {
    assert_eq!(hex((0, 21, 63)), "#0055ff");
    assert_eq!(hex((42, 50, 1)), "#aaca04");
}

#[test]
fn names_follow_the_original_files() {
    assert_eq!(theme_name("_SPRING"), "vga-spring");
    assert_eq!(theme_name("NORTON"), "norton");
    assert_eq!(title_case("_BLUE"), "_Blue");
    assert_eq!(title_case("VGA-BW"), "Vga-Bw");
    assert_eq!(slug("Cur. line comments"), "cur-line-comments");
    assert_eq!(slug("Frame/background"), "frame-background");
}

#[test]
fn a_resource_script_yields_the_entry_table() {
    // Nested groups are told apart by their box-drawing prefix: the inner
    // `Tree` is `Dialogs/Tree`, the outer `Highlight` sits two deep.
    let script = "\
Dialog dlgSomething
END
ColorDialog
  ColorGroup 'Menus',
    ColorItem 'Normal', 2
    ColorItem 'Shortcut', 4
  ColorGroup 'Dialogs',
    ColorItem 'Frame/background', 33
  ColorGroup '├─Tree',
    ColorItem 'Normal tree', 104
  ColorGroup 'File Manager',
    ColorItem 'Frame passive', 80
  ColorGroup '├─File Panel',
  ColorGroup '│ └─Highlight',
    ColorItem 'Custom 1', 175
    ColorItem 'It''s', 176
END
";
    let rows = parse_dnr(script).unwrap();
    let row = |name: &str, index: usize, group: &str, item: &str| {
        (name.to_string(), index, group.to_string(), item.to_string())
    };
    assert_eq!(
        rows,
        [
            row("bar", 2, "Menus", "Normal"),
            row("bar-key", 4, "Menus", "Shortcut"),
            row("dialog-frame-background", 33, "Dialogs", "Frame/background"),
            row("dialog-tree-normal-tree", 104, "Tree", "Normal tree"),
            row("frame", 80, "File Manager", "Frame passive"),
            row("highlight-custom-1", 175, "Highlight", "Custom 1"),
            row("highlight-it-s", 176, "Highlight", "It's"),
        ]
    );
    assert_eq!(parse_dnr("nothing").unwrap_err(), "no COLORDIALOG section");
    assert_eq!(
        parse_dnr("ColorDialog\n ColorGroup 'Nowhere'\n ColorItem 'A', 1\nEND").unwrap_err(),
        "no stem for group 'Nowhere'; add one to GROUP_SLUGS"
    );
    assert_eq!(
        parse_dnr("ColorDialog\n ColorGroup 'Menus'\n ColorItem A, 1\nEND").unwrap_err(),
        "cannot read COLORITEM: 'ColorItem A, 1'"
    );
}

#[test]
fn descript_ion_is_code_page_437() {
    assert_eq!(from_cp437(b"Caf\x82 \xb3"), "Café │");
}
