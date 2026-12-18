use super::*;

/// A palette as DOS Navigator stores one: every attribute `attribute`, the
/// 24-byte index block, then the optional VGAP and BLNK blocks.
fn stored(attribute: u8, dac: Option<[Rgb; 16]>, blink: Option<u8>) -> Vec<u8> {
    let mut data = vec![228];
    data.extend(std::iter::repeat_n(attribute, 228));
    data.push(24);
    data.extend(0..24);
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
        "file ends before the highlight index block"
    );
    assert_eq!(
        decode(&whole[..240]).unwrap_err(),
        "file ends inside the highlight index block"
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
        sheet.contains("$panel-fg: $dn-red;\n$panel-bg: $dn-blue;"),
        "{sheet}"
    );
}

#[test]
fn a_standard_adapter_names_the_colours() {
    let palette = decode(&stored(0x14, Some(STANDARD_DAC), Some(0))).unwrap();
    let sheet = to_nss(&palette, "test", "TEST.PAL", "Test");
    assert!(!sheet.contains("$dn-"), "{sheet}");
    assert!(sheet.contains(
        "/* [ 85] CDoubleWindow[6] -> CPanel[1] normal text */\n$panel-fg: red;\n$panel-bg: blue;"
    ));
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
}

#[test]
fn descript_ion_is_code_page_437() {
    assert_eq!(from_cp437(b"Caf\x82 \xb3"), "Café │");
}
