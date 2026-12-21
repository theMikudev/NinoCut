//! M35 codec coverage: CUR (ICO type 2), XBM, and XPM still-image decode/encode,
//! probe metadata, deterministic roundtrips, malformed/truncated/unsupported
//! errors, and resource limits.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_ICO_DIMENSION, MAX_XBM_DIMENSION,
    MAX_XBM_INPUT_BYTES, MAX_XBM_OUTPUT_BYTES, MAX_XBM_PIXELS, MAX_XPM_COLORS,
    MAX_XPM_DIMENSION, MAX_XPM_INPUT_BYTES, MAX_XPM_OUTPUT_BYTES, MAX_XPM_PIXELS, decode_cur,
    decode_ico, decode_png, decode_tga, decode_xbm, decode_xpm, encode_cur, encode_ico,
    encode_png, encode_tga, encode_xbm, encode_xpm, probe_media, probe_media_path, probe_path,
};

fn rgba_frame(width: u32, height: u32) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            rgba.extend_from_slice(&[
                (index * 7 % 256) as u8,
                (index * 13 % 256) as u8,
                (index * 29 % 256) as u8,
                match index % 4 {
                    0 => 0,
                    1 => 64,
                    2 => 200,
                    _ => 255,
                },
            ]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn assert_pixel(frame: &Frame, x: u32, y: u32, expected: [u8; 4]) {
    let offset = ((y * frame.width() + x) * 4) as usize;
    assert_eq!(
        &frame.rgba()[offset..offset + 4],
        &expected,
        "pixel ({x},{y})"
    );
}

fn temp_path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "ninocut-m35-cur-xbm-xpm-{}-{name}",
        std::process::id()
    ))
}

#[test]
fn cur_encode_decode_probe_roundtrip_hotspots_and_limits() {
    let frame = rgba_frame(7, 5);
    let first = encode_cur(&frame, 4, 3).expect("encode CUR");
    let second = encode_cur(&frame, 4, 3).expect("encode CUR again");
    assert_eq!(first, second, "CUR encoding must be deterministic");
    assert_eq!(&first[0..6], &[0, 0, 2, 0, 1, 0], "ICONDIR type 2, count 1");
    assert_eq!(first[6], 7);
    assert_eq!(first[7], 5);
    assert_eq!(first[8], 0, "color count");
    assert_eq!(first[9], 0, "reserved");
    assert_eq!(u16::from_le_bytes([first[10], first[11]]), 4, "hotspot x");
    assert_eq!(u16::from_le_bytes([first[12], first[13]]), 3, "hotspot y");
    let offset = u32::from_le_bytes(first[18..22].try_into().unwrap()) as usize;
    assert_eq!(offset, 22);
    assert!(first[offset..].starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]));
    assert_eq!(decode_cur(&first).expect("decode CUR"), frame);
    assert_eq!(decode_ico(&first).expect("decode CUR via ICO entry"), frame);
    assert!(matches!(
        decode_cur(&encode_ico(&frame).unwrap()).unwrap_err(),
        CodecError::Decode(_)
    ));

    let info = probe_media(&first).expect("probe CUR");
    assert_eq!(info.container, ContainerFormat::Cur);
    assert_eq!((info.width, info.height), (Some(7), Some(5)));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("cur"));

    let path = temp_path("hotspot.cur");
    std::fs::write(&path, &first).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Cur);
    let path_info = probe_media_path(&path).unwrap();
    assert_eq!(path_info.container, ContainerFormat::Cur);
    let _ = std::fs::remove_file(&path);

    // 256x256 uses zero width/height bytes and roundtrips.
    let max = Frame::black(MAX_ICO_DIMENSION, MAX_ICO_DIMENSION).unwrap();
    let encoded = encode_cur(&max, 255, 255).unwrap();
    assert_eq!(encoded[6], 0);
    assert_eq!(encoded[7], 0);
    assert_eq!(decode_cur(&encoded).unwrap(), max);
    let probed = probe_media(&encoded).unwrap();
    assert_eq!((probed.width, probed.height), (Some(256), Some(256)));

    // Hotspot must lie inside the frame on encode.
    assert!(matches!(
        encode_cur(&frame, 7, 0).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        encode_cur(&frame, 0, 5).unwrap_err(),
        CodecError::InvalidFrame(_)
    ));
    assert!(matches!(
        encode_cur(&Frame::black(257, 1).unwrap(), 0, 0).unwrap_err(),
        CodecError::Unsupported(_)
    ));

    // Directory hotspot is validated on decode.
    let mut bad_hotspot = first.clone();
    bad_hotspot[10..12].copy_from_slice(&7u16.to_le_bytes());
    assert!(matches!(
        decode_cur(&bad_hotspot).unwrap_err(),
        CodecError::Decode(_)
    ));
    // Truncated and unknown container type errors.
    assert!(matches!(
        decode_cur(&first[..first.len() - 1]).unwrap_err(),
        CodecError::Decode(_)
    ));
    let mut bad_type = first.clone();
    bad_type[2..4].copy_from_slice(&3u16.to_le_bytes());
    assert!(matches!(
        decode_cur(&bad_type).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    // A valid type-2 uncompressed TGA still probes and decodes as TGA.
    let tga_frame = Frame::new(2, 2, vec![10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255]).unwrap();
    let tga = encode_tga(&tga_frame).unwrap();
    assert_eq!(&tga[0..3], &[0, 0, 2]);
    assert_eq!(probe_media(&tga).unwrap().container, ContainerFormat::Tga);
    assert_eq!(decode_tga(&tga).unwrap(), tga_frame);
    let tga_path = temp_path("type2.tga");
    std::fs::write(&tga_path, &tga).unwrap();
    assert_eq!(probe_path(&tga_path).unwrap(), ContainerFormat::Tga);
    let _ = std::fs::remove_file(&tga_path);
}

#[test]
fn cur_selects_entries_deterministically_and_ignores_hotspots_for_rendering() {
    let small = Frame::new(2, 2, vec![1, 2, 3, 255].repeat(4)).unwrap();
    let large = Frame::new(4, 2, vec![30, 40, 50, 255].repeat(8)).unwrap();
    let small_cur = encode_cur(&small, 1, 1).unwrap();
    let large_cur = encode_cur(&large, 3, 1).unwrap();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    let first_payload = &small_cur[22..];
    let second_payload = &large_cur[22..];
    let first_offset = 6 + 2 * 16;
    let second_offset = first_offset + first_payload.len();
    for (width, height, hotspot, payload, offset) in [
        (2u8, 2u8, (1u16, 1u16), first_payload, first_offset),
        (4u8, 2u8, (3u16, 1u16), second_payload, second_offset),
    ] {
        bytes.push(width);
        bytes.push(height);
        bytes.push(0);
        bytes.push(0);
        bytes.extend_from_slice(&hotspot.0.to_le_bytes());
        bytes.extend_from_slice(&hotspot.1.to_le_bytes());
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(offset as u32).to_le_bytes());
    }
    bytes.extend_from_slice(first_payload);
    bytes.extend_from_slice(second_payload);
    assert_eq!(decode_cur(&bytes).unwrap(), large);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.container, ContainerFormat::Cur);
    assert_eq!((info.width, info.height), (Some(4), Some(2)));
}

#[test]
fn xbm_encode_decode_mapping_comments_literals_probe_and_errors() {
    assert_eq!(MAX_XBM_DIMENSION, 16_384);
    assert_eq!(MAX_XBM_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_XBM_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_XBM_OUTPUT_BYTES, 256 * 1024 * 1024);

    // 5x2 frame with mixed alpha: alpha >= 128 sets a bit, RGB is discarded.
    let frame = Frame::new(
        5,
        2,
        vec![
            255, 0, 0, 255, // x0 opaque -> bit 0x80
            0, 255, 0, 128, // x1 opaque threshold -> 0x40
            0, 0, 255, 127, // x2 < 128 -> 0
            10, 20, 30, 200, // x3 opaque -> 0x10
            0, 0, 0, 0, // x4 transparent
            50, 60, 70, 255, // row 1 x0 -> 0x80
            0, 0, 0, 0, // x1
            0, 0, 0, 0, // x2
            0, 0, 0, 0, // x3
            0, 0, 0, 255, // x4 -> 0x08
        ],
    )
    .unwrap();
    let first = encode_xbm(&frame).expect("encode XBM");
    let second = encode_xbm(&frame).expect("encode XBM again");
    assert_eq!(first, second, "XBM encoding must be deterministic");
    let text = String::from_utf8(first.clone()).unwrap();
    assert!(text.contains("#define ninocut_width 5"));
    assert!(text.contains("#define ninocut_height 2"));
    assert!(text.contains("0xd0, 0x88"), "MSB-first rows: {text}");
    let decoded = decode_xbm(&first).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (5, 2));
    assert_pixel(&decoded, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 2, 0, [0, 0, 0, 0]);
    assert_pixel(&decoded, 3, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 4, 0, [0, 0, 0, 0]);
    assert_pixel(&decoded, 0, 1, [0, 0, 0, 255]);
    assert_pixel(&decoded, 4, 1, [0, 0, 0, 255]);
    let info = probe_media(&first).unwrap();
    assert_eq!(info.container, ContainerFormat::Xbm);
    assert_eq!((info.width, info.height), (Some(5), Some(2)));
    assert_eq!(info.frame_count, Some(1));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("xbm"));
    assert_eq!(info.image_bits_per_channel, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("blackandwhite_alpha"));
    assert_eq!(info.image_channels, Some(1));
    let path = temp_path("sample.xbm");
    std::fs::write(&path, &first).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Xbm);
    assert_eq!(probe_media_path(&path).unwrap().container, ContainerFormat::Xbm);
    let _ = std::fs::remove_file(&path);

    // Hand-written XBM: comments, hotspots, unsigned char, hex/octal/decimal
    // literals, and nonzero padding bits in rows (ignored).
    let handwritten = b"/* leading */\n#define icon_x_hot 1\n#define icon_width 3 // width\n#define icon_height 2\n#define icon_y_hot 1\nstatic unsigned char icon_bits[] = {\n  0xff, /* row 0: padding bits ignored */ 0x42 /* row 1: middle pixel plus padding bit */ };\n";
    let decoded = decode_xbm(handwritten).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (3, 2));
    assert_pixel(&decoded, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 2, 0, [0, 0, 0, 255]);
    assert_pixel(&decoded, 0, 1, [0, 0, 0, 0]);
    assert_pixel(&decoded, 1, 1, [0, 0, 0, 255]);
    assert_pixel(&decoded, 2, 1, [0, 0, 0, 0]);

    // Octal and decimal literal forms.
    let octal = b"#define a_width 1\n#define a_height 1\nstatic char a_bits[] = { 0377 };\n";
    assert_pixel(&decode_xbm(octal).unwrap(), 0, 0, [0, 0, 0, 255]);
    let decimal = b"#define a_width 1\n#define a_height 1\nstatic char a_bits[] = { 128, };\n";
    assert_pixel(&decode_xbm(decimal).unwrap(), 0, 0, [0, 0, 0, 255]);

    // Malformed/truncated/trailing/hotspot/non-ASCII are typed decode errors.
    for bad in [
        &b""[..],
        &b"#define a_width 1\n#define a_height 1\n"[..],
        &b"#define a_width 1\n#define a_height 1\nstatic char a_bits[] = { 0x100 };\n"[..],
        &b"#define a_width 1\n#define a_height 1\nstatic char a_bits[] = { 08 };\n"[..],
        &b"#define a_width 1\n#define a_height 1\nstatic char a_bits[] = { 0xff, 0x01 };\n"[..],
        &b"#define a_width 1\n#define a_height 1\nstatic char a_bits[] = { };\n"[..],
        &b"#define a_width 1\n#define a_height 1\nstatic char a_bits[] = { 0x01 }; trailing\n"[..],
        &b"#define a_width 1\n#define a_height 1\n#define a_x_hot 1\nstatic char a_bits[] = { 0x01 };\n"[..],
        &b"#define a_width 1\n#define a_height 1\n#define b_width 1\nstatic char a_bits[] = { 0x01 };\n"[..],
        &b"#define a_width 1\n#define a_height 1\nstatic char b_bits[] = { 0x01 };\n"[..],
        &b"#define a_width 1\n#define a_height 1\nstatic unsigned short a_bits[] = { 0x01 };\n"[..],
        &b"#define a_width 1\n#define a_height 1\nstatic char a_bits[] = { 0x01 };\n\xff"[..],
        &b"#define a_width 0\n#define a_height 1\nstatic char a_bits[] = { };\n"[..],
    ] {
        assert!(
            matches!(decode_xbm(bad).unwrap_err(), CodecError::Decode(_)),
            "expected decode error for {:?}",
            String::from_utf8_lossy(bad)
        );
    }
    // Oversized side limit is typed unsupported.
    let huge = b"#define a_width 16385\n#define a_height 1\nstatic char a_bits[] = { 0x00 };\n";
    assert!(matches!(
        decode_xbm(huge).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let wide = Frame::black(MAX_XBM_DIMENSION + 1, 1).unwrap();
    assert!(matches!(
        encode_xbm(&wide).unwrap_err(),
        CodecError::Unsupported(_)
    ));
}

#[test]
fn xpm_encode_decode_roundtrip_palette_colors_and_probe() {
    assert_eq!(MAX_XPM_DIMENSION, 16_384);
    assert_eq!(MAX_XPM_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_XPM_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_XPM_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_XPM_COLORS, 65_536);

    for (width, height) in [(1, 1), (3, 2), (17, 9)] {
        let frame = rgba_frame(width, height);
        let first = encode_xpm(&frame).expect("encode XPM");
        let second = encode_xpm(&frame).expect("encode XPM again");
        assert_eq!(first, second, "XPM encoding must be deterministic");
        let text = std::str::from_utf8(&first).unwrap();
        assert!(text.starts_with("/* XPM */\nstatic char *ninocut[] = {\n"));
        assert!(text.contains(&format!("\"{width} {height} ")));
        let decoded = decode_xpm(&first).expect("decode XPM");
        assert_eq!(decoded, frame, "XPM encode/decode must be lossless for RGBA8");
        let info = probe_media(&first).unwrap();
        assert_eq!(info.container, ContainerFormat::Xpm);
        assert_eq!((info.width, info.height), (Some(width), Some(height)));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("xpm"));
        assert_eq!(info.image_bits_per_channel, Some(8));
        assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
        assert_eq!(info.image_channels, Some(4));
    }
    let path = temp_path("sample.xpm");
    let frame = rgba_frame(4, 3);
    let bytes = encode_xpm(&frame).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Xpm);
    assert_eq!(probe_media_path(&path).unwrap().container, ContainerFormat::Xpm);
    let _ = std::fs::remove_file(&path);

    // Multi-char symbols, #RGB expansion, keys c/m/s/g/g4 priority, None and
    // background transparency, escapes (\x23, octal \043), and ignored s key.
    let handwritten = br#"/* XPM */
static const char *icon[] = {
"3 2 5 2",
"aa c #f00 m #000000 s ignored",
"ab c #00ff00",
"ba m #0000ff",
"bb c background g #ffffffff",
"cc c None",
"aaabba",
"abbbcc"
};
"#;
    let decoded = decode_xpm(handwritten).expect("decode handwritten XPM");
    assert_eq!((decoded.width(), decoded.height()), (3, 2));
    assert_pixel(&decoded, 0, 0, [255, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [0, 255, 0, 255]);
    assert_pixel(&decoded, 2, 0, [0, 0, 255, 255]);
    assert_pixel(&decoded, 0, 1, [0, 255, 0, 255]);
    assert_pixel(&decoded, 1, 1, [0, 0, 0, 0]);
    assert_pixel(&decoded, 2, 1, [0, 0, 0, 0]);

    // Escaped hex marker and 8-digit straight alpha; escaped backslash symbol.
    let escaped = b"/* XPM */\nstatic char *e[] = {\n\"2 1 2 1\",\n\"\\\\ c \\x23ff0000\",\n\"a c \\04311223380\",\n\"\\\\a\"\n};\n";
    let decoded = decode_xpm(escaped).expect("decode escaped XPM");
    assert_pixel(&decoded, 0, 0, [255, 0, 0, 255]);
    assert_pixel(&decoded, 1, 0, [0x11, 0x22, 0x33, 0x80]);

    // Palette width growth above 92 colors uses 2-character symbols and roundtrips.
    let mut rgba = Vec::new();
    for index in 0..100u32 {
        rgba.extend_from_slice(&[index as u8, (index * 3) as u8, 7, 255]);
    }
    let many = Frame::new(100, 1, rgba).unwrap();
    let encoded = encode_xpm(&many).unwrap();
    let text = std::str::from_utf8(&encoded).unwrap();
    assert!(text.contains("\"100 1 100 2\""));
    assert_eq!(decode_xpm(&encoded).unwrap(), many);
}

#[test]
fn xpm_malformed_truncated_unsupported_and_limit_errors_are_typed() {
    let decode_cases = [
        &b""[..],
        &b"not xpm"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a c #fff\",\n\"a\"\n};\n trailing"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a c #fff\",\n\"ab\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a c #fff\",\n\"b\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 2 1\",\n\"a c #fff\",\n\"a c #000\",\n\"a\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a c #ggg\",\n\"a\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a z #fff\",\n\"a\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a c #fff c #000\",\n\"a\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a s name\",\n\"a\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 2\",\n\"a c #fff\",\n\"a\"\n};\n"[..],
    ];
    for bad in &decode_cases {
        assert!(
            matches!(decode_xpm(bad).unwrap_err(), CodecError::Decode(_)),
            "expected decode error for {:?}",
            String::from_utf8_lossy(bad)
        );
    }
    // Truncated unterminated string literal.
    let truncated = b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a c #fff\",\n\"a";
    assert!(matches!(
        decode_xpm(truncated).unwrap_err(),
        CodecError::Decode(_)
    ));

    let unsupported_cases = [
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1 XPMEXT\",\n\"a c #fff\",\n\"a\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a c red\",\n\"a\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a c #ffff\",\n\"a\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 5\",\n\"aaaaa c #fff\",\n\"aaaaa\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"1 1 65537 1\",\n\"a c #fff\",\n\"a\"\n};\n"[..],
        &b"/* XPM */\nstatic char *a[] = {\n\"16385 1 1 1\",\n\"a c #fff\",\n\"a\"\n};\n"[..],
    ];
    for bad in unsupported_cases {
        assert!(
            matches!(decode_xpm(bad).unwrap_err(), CodecError::Unsupported(_)),
            "expected unsupported error for {:?}",
            String::from_utf8_lossy(bad)
        );
    }
    // Encoder palette cap: 257x257 distinct colors exceeds 65,536.
    let mut rgba = Vec::new();
    for index in 0..257u32 * 257 {
        rgba.extend_from_slice(&[
            index as u8,
            (index >> 8) as u8,
            (index >> 16) as u8,
            255,
        ]);
    }
    let too_many = Frame::new(257, 257, rgba).unwrap();
    assert!(matches!(
        encode_xpm(&too_many).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    let wide = Frame::black(MAX_XPM_DIMENSION + 1, 1).unwrap();
    assert!(matches!(
        encode_xpm(&wide).unwrap_err(),
        CodecError::Unsupported(_)
    ));
    // PNG/ICO probe checks remain unaffected by the text heuristics.
    let png = encode_png(&rgba_frame(2, 2)).unwrap();
    assert_eq!(probe_media(&png).unwrap().container, ContainerFormat::Png);
    assert_eq!(decode_png(&png).unwrap(), rgba_frame(2, 2));
}

#[test]
fn cur_and_ico_probe_prefixes_coexist_with_tga_and_other_formats() {
    // A CUR file (type 2) and an ICO file (type 1) with identical payloads
    // classify distinctly, and random text is unknown.
    let frame = rgba_frame(2, 2);
    assert_eq!(
        probe_media(&encode_ico(&frame).unwrap()).unwrap().container,
        ContainerFormat::Ico
    );
    assert_eq!(
        probe_media(&encode_cur(&frame, 0, 0).unwrap()).unwrap().container,
        ContainerFormat::Cur
    );
    assert!(probe_media(b"#define w_width 1\n#define w_height 1\nstatic char w_bits[] = { 1 };\n")
        .unwrap()
        .container
        == ContainerFormat::Xbm);
    assert_eq!(probe_media(b"not a container").unwrap_err().code(), "unsupported");
}
