//! M35 codec coverage: XWD (X Window Dump, .xwd) v7 still-image
//! decode/encode, probe metadata, endianness, masks, palettes, XY formats,
//! deterministic roundtrips, malformed/unsupported errors, and bounds.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_XWD_COLORS, MAX_XWD_DIMENSION,
    MAX_XWD_INPUT_BYTES, MAX_XWD_OUTPUT_BYTES, MAX_XWD_PIXELS, MAX_XWD_TRUECOLOR_COLORS,
    MAX_XWD_WORKING_BYTES, decode_xwd, encode_xwd, probe_media, probe_media_path, probe_path,
};

const HEADER_BYTES: usize = 100;
const WINDOW_NAME: &[u8] = b"NinoCut\0";

#[derive(Clone)]
struct Spec {
    /// Selects byte_order 0 (LSBFirst pixel words) or 1 (MSBFirst pixel
    /// words); the XWDFileHeader itself is always big-endian.
    little: bool,
    header_size: Option<u32>,
    version: u32,
    format: u32,
    depth: u32,
    width: u32,
    height: u32,
    xoffset: u32,
    bitmap_unit: u32,
    bit_order: u32,
    bitmap_pad: u32,
    bpp: u32,
    bytes_per_line: u32,
    visual: u32,
    red: u32,
    green: u32,
    blue: u32,
    bits_per_rgb: u32,
    colormap_entries: u32,
    ncolors: u32,
    window_width: u32,
    window_height: u32,
    window_x: u32,
    window_y: u32,
    window_bdrwidth: u32,
    window_name: Vec<u8>,
}

impl Spec {
    fn truecolor_le(width: u32, height: u32) -> Self {
        Self {
            little: true,
            header_size: None,
            version: 7,
            format: 2,
            depth: 24,
            width,
            height,
            xoffset: 0,
            bitmap_unit: 32,
            bit_order: 0,
            bitmap_pad: 32,
            bpp: 32,
            bytes_per_line: width * 4,
            visual: 4,
            red: 0x00FF_0000,
            green: 0x0000_FF00,
            blue: 0x0000_00FF,
            bits_per_rgb: 8,
            colormap_entries: 0,
            ncolors: 0,
            window_width: width,
            window_height: height,
            window_x: 0,
            window_y: 0,
            window_bdrwidth: 0,
            window_name: WINDOW_NAME.to_vec(),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let header_size = self
            .header_size
            .unwrap_or((HEADER_BYTES + self.window_name.len()) as u32);
        let byte_order = if self.little { 0 } else { 1 };
        let fields = [
            header_size,
            self.version,
            self.format,
            self.depth,
            self.width,
            self.height,
            self.xoffset,
            byte_order,
            self.bitmap_unit,
            self.bit_order,
            self.bitmap_pad,
            self.bpp,
            self.bytes_per_line,
            self.visual,
            self.red,
            self.green,
            self.blue,
            self.bits_per_rgb,
            self.colormap_entries,
            self.ncolors,
            self.window_width,
            self.window_height,
            self.window_x,
            self.window_y,
            self.window_bdrwidth,
        ];
        let mut bytes = Vec::with_capacity(HEADER_BYTES + self.window_name.len());
        for value in fields {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        bytes.extend_from_slice(&self.window_name);
        bytes
    }

    fn stream(&self, tail: &[u8]) -> Vec<u8> {
        let mut bytes = self.bytes();
        bytes.extend_from_slice(tail);
        bytes
    }
}

fn color_entry(pixel: u32, red: u16, green: u16, blue: u16) -> [u8; 12] {
    let mut entry = Vec::with_capacity(12);
    // XWDColor entries are always big-endian regardless of byte_order.
    entry.extend_from_slice(&pixel.to_be_bytes());
    entry.extend_from_slice(&red.to_be_bytes());
    entry.extend_from_slice(&green.to_be_bytes());
    entry.extend_from_slice(&blue.to_be_bytes());
    entry.push(0x07);
    entry.push(0);
    entry.try_into().expect("12-byte XWDColor")
}

fn assert_pixel(frame: &Frame, x: u32, y: u32, expected: [u8; 4]) {
    let offset = ((y * frame.width() + x) * 4) as usize;
    assert_eq!(
        &frame.rgba()[offset..offset + 4],
        &expected,
        "pixel ({x},{y})"
    );
}

fn rgba_pattern(width: u32, height: u32, vary_alpha: bool) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            rgba.extend_from_slice(&[
                (index * 53 % 256) as u8,
                (index * 29 % 256) as u8,
                (index * 97 % 256) as u8,
                if vary_alpha { (index * 7 % 256) as u8 } else { 255 },
            ]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

fn opaque_copy(frame: &Frame) -> Frame {
    let mut rgba = frame.rgba().to_vec();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Frame::new(frame.width(), frame.height(), rgba).unwrap()
}

fn xy_planes(width: u32, height: u32, depth: u32, bit_order_msb: bool, values: &[u32]) -> Vec<u8> {
    assert_eq!(values.len(), (width * height) as usize);
    let row_bytes = (width as usize + 7) / 8;
    let plane_bytes = row_bytes * height as usize;
    let mut data = vec![0u8; plane_bytes * depth as usize];
    for plane in 0..depth as usize {
        let value_bit = depth as usize - 1 - plane;
        for y in 0..height as usize {
            for x in 0..width as usize {
                let bit = (values[y * width as usize + x] >> value_bit) & 1;
                if bit != 0 {
                    let shift = if bit_order_msb { 7 - (x % 8) } else { x % 8 };
                    let offset = plane * plane_bytes + y * row_bytes + x / 8;
                    data[offset] |= 1 << shift;
                }
            }
        }
    }
    data
}

#[allow(clippy::too_many_arguments)]
fn xy_data(
    width: usize,
    height: usize,
    depth: usize,
    xoffset: usize,
    bitmap_unit: u32,
    byte_order_lsb: bool,
    bit_order_msb: bool,
    bitmap_pad: u32,
    values: &[u32],
) -> (Vec<u8>, usize) {
    assert_eq!(values.len(), width * height);
    let pad = u64::from(bitmap_pad);
    let row_bits = (width + xoffset) as u64;
    let row_bytes = (((row_bits + pad - 1) / pad) * (pad / 8)) as usize;
    let unit_bits = bitmap_unit as usize;
    let unit_bytes = unit_bits / 8;
    let plane_bytes = row_bytes * height;
    let mut data = vec![0u8; plane_bytes * depth];
    for plane in 0..depth {
        let value_bit = depth - 1 - plane;
        for y in 0..height {
            let row_start = plane * plane_bytes + y * row_bytes;
            for x in 0..width {
                if (values[y * width + x] >> value_bit) & 1 == 0 {
                    continue;
                }
                let pos = x + xoffset;
                data[row_start + pos / 8] |= 1 << (pos % 8);
            }
        }
    }
    let byte_order_msb = !byte_order_lsb;
    let swap_bytes = byte_order_msb != bit_order_msb;
    for plane in 0..depth {
        for y in 0..height {
            let row_start = plane * plane_bytes + y * row_bytes;
            for unit_start in (0..row_bytes).step_by(unit_bytes) {
                let unit = &mut data[row_start + unit_start..row_start + unit_start + unit_bytes];
                if bit_order_msb {
                    for byte in unit.iter_mut() {
                        *byte = byte.reverse_bits();
                    }
                }
                if swap_bytes {
                    unit.reverse();
                }
            }
        }
    }
    (data, row_bytes)
}

#[test]
fn xwd_encode_decode_roundtrip_determinism_probe_and_limits() {
    assert_eq!(MAX_XWD_DIMENSION, 16_384);
    assert_eq!(MAX_XWD_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_XWD_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_XWD_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_XWD_WORKING_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_XWD_COLORS, 256);
    assert_eq!(MAX_XWD_TRUECOLOR_COLORS, 65_536);

    for (width, height) in [(1, 1), (3, 2), (7, 5), (16, 2), (17, 3)] {
        let source = rgba_pattern(width, height, true);
        let expected = opaque_copy(&source);
        let first = encode_xwd(&source).expect("encode XWD");
        let second = encode_xwd(&source).expect("encode XWD again");
        assert_eq!(first, second, "XWD encoding must be deterministic");
        assert_eq!(&first[100..108], WINDOW_NAME);
        let field = |index: usize| -> u32 {
            u32::from_be_bytes(first[index * 4..index * 4 + 4].try_into().unwrap())
        };
        assert_eq!(&first[0..4], &108u32.to_be_bytes());
        assert_eq!(&first[4..8], &7u32.to_be_bytes());
        assert_eq!(&first[28..32], &[0, 0, 0, 0], "byte_order LSBFirst is big-endian field 0");
        assert_eq!(field(0), 108, "header_size includes NinoCut window name");
        assert_eq!(field(1), 7, "XWD_FILE_VERSION");
        assert_eq!(field(2), 2, "ZPixmap");
        assert_eq!(field(3), 24, "depth");
        assert_eq!(field(4), width);
        assert_eq!(field(5), height);
        assert_eq!(field(6), 0, "xoffset");
        assert_eq!(field(7), 0, "byte_order LSBFirst pixel words");
        assert_eq!(field(8), 32, "bitmap_unit");
        assert_eq!(field(9), 0, "LSBFirst bit order");
        assert_eq!(field(10), 32, "bitmap_pad");
        assert_eq!(field(11), 32, "bits_per_pixel");
        assert_eq!(field(12), width * 4, "bytes_per_line");
        assert_eq!(field(13), 4, "TrueColor");
        assert_eq!(field(14), 0x00FF_0000, "red mask");
        assert_eq!(field(15), 0x0000_FF00, "green mask");
        assert_eq!(field(16), 0x0000_00FF, "blue mask");
        assert_eq!(field(17), 8, "bits_per_rgb");
        assert_eq!(field(18), 0, "colormap_entries");
        assert_eq!(field(19), 0, "ncolors");
        assert_eq!(field(20), width, "window_width");
        assert_eq!(field(21), height, "window_height");
        assert_eq!(field(22), 0, "window_x");
        assert_eq!(field(23), 0, "window_y");
        assert_eq!(field(24), 0, "window_bdrwidth");
        assert_eq!(first.len(), 108 + (width * height * 4) as usize);
        // B, G, R, 0 pixel bytes with alpha ignored.
        let rgba = source.rgba();
        for (index, pixel) in rgba.chunks_exact(4).enumerate() {
            let offset = 108 + index * 4;
            assert_eq!(&first[offset..offset + 4], &[pixel[2], pixel[1], pixel[0], 0]);
        }
        assert_eq!(decode_xwd(&first).expect("decode XWD"), expected);

        let info = probe_media(&first).expect("probe XWD");
        assert_eq!(info.container, ContainerFormat::Xwd);
        assert_eq!(info.width, Some(width));
        assert_eq!(info.height, Some(height));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert!(!info.has_audio);
        assert_eq!(info.video_codec.as_deref(), Some("xwd"));
        assert_eq!(info.image_bits_per_channel, Some(8));
        assert_eq!(info.image_channels, Some(3));
        assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
        assert_eq!(info.image_compression.as_deref(), Some("raw"));
        assert_eq!(info.video_bits_per_pixel, Some(32));
    }

    // Maximum side width encodes/decodes successfully.
    let max_width_frame = rgba_pattern(MAX_XWD_DIMENSION, 1, false);
    let encoded = encode_xwd(&max_width_frame).unwrap();
    assert_eq!(decode_xwd(&encoded).unwrap(), max_width_frame);

    // Oversized side is typed unsupported.
    let too_wide = rgba_pattern(MAX_XWD_DIMENSION + 1, 1, false);
    assert!(matches!(
        encode_xwd(&too_wide),
        Err(CodecError::Unsupported(_))
    ));
}

#[test]
fn xwd_zpixmap_decodes_truecolor_endianness_masks_padding_and_gray() {
    // 24-bit LSBFirst (B,G,R bytes) 3x2; exact 9-byte rows.
    let mut spec = Spec::truecolor_le(3, 2);
    spec.bpp = 24;
    spec.bytes_per_line = 9;
    spec.bitmap_unit = 8;
    spec.bitmap_pad = 8;
    let pixels = [
        [1u8, 2, 3],
        [4, 5, 6],
        [7, 8, 9],
        [250, 240, 230],
        [128, 64, 32],
        [0, 255, 16],
    ];
    let mut data = Vec::new();
    for [r, g, b] in pixels {
        data.extend_from_slice(&[b, g, r]);
    }
    let frame = decode_xwd(&spec.stream(&data)).expect("decode 24-bit little-endian");
    for (index, [r, g, b]) in pixels.iter().enumerate() {
        assert_pixel(&frame, (index % 3) as u32, (index / 3) as u32, [*r, *g, *b, 255]);
    }
    let info = probe_media(&spec.stream(&data)).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(3));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
    assert_eq!(info.video_bits_per_pixel, Some(24));

    // 24-bit MSBFirst big-endian header and R,G,B byte order.
    let mut spec_be = spec.clone();
    spec_be.little = false;
    let mut data_be = Vec::new();
    for [r, g, b] in pixels {
        data_be.extend_from_slice(&[r, g, b]);
    }
    let bytes_be = spec_be.stream(&data_be);
    assert_eq!(&bytes_be[28..32], &[0, 0, 0, 1]);
    let frame = decode_xwd(&bytes_be).expect("decode 24-bit big-endian");
    for (index, [r, g, b]) in pixels.iter().enumerate() {
        assert_pixel(&frame, (index % 3) as u32, (index / 3) as u32, [*r, *g, *b, 255]);
    }

    // Row padding bytes between bytes_per_line and required row bytes are
    // ignored (even when nonzero); 32-bit high byte is ignored (XWD has no
    // alpha) and big-endian 32-bit pixels are supported.
    let mut spec_pad = Spec::truecolor_le(3, 2);
    spec_pad.bytes_per_line = 16;
    spec_pad.window_width = 3;
    let mut data_pad = Vec::new();
    for row in 0..2usize {
        for column in 0..3usize {
            let [r, g, b] = pixels[row * 3 + column];
            data_pad.extend_from_slice(&[b, g, r, 0xFF]);
        }
        data_pad.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
    }
    assert_eq!(data_pad.len(), 32);
    let frame = decode_xwd(&spec_pad.stream(&data_pad)).expect("decode padded rows");
    for (index, [r, g, b]) in pixels.iter().enumerate() {
        assert_pixel(&frame, (index % 3) as u32, (index / 3) as u32, [*r, *g, *b, 255]);
    }

    // 16-bit 5-6-5 TrueColor masks, little- and big-endian.
    let mut spec16 = Spec::truecolor_le(3, 1);
    spec16.depth = 16;
    spec16.bpp = 16;
    spec16.bytes_per_line = 6;
    spec16.bitmap_unit = 16;
    spec16.bitmap_pad = 16;
    spec16.red = 0xF800;
    spec16.green = 0x07E0;
    spec16.blue = 0x001F;
    let values = [0x0000u16, 0x8000u16, 0xFFFFu16];
    let mut data16 = Vec::new();
    for value in values {
        data16.extend_from_slice(&value.to_le_bytes());
    }
    let frame = decode_xwd(&spec16.stream(&data16)).expect("decode 16-bit 565");
    assert_pixel(&frame, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&frame, 1, 0, [132, 0, 0, 255]);
    assert_pixel(&frame, 2, 0, [255, 255, 255, 255]);
    let info = probe_media(&spec16.stream(&data16)).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(6));
    assert_eq!(info.video_bits_per_pixel, Some(16));
    let mut spec16_be = spec16.clone();
    spec16_be.little = false;
    let mut data16_be = Vec::new();
    for value in values {
        data16_be.extend_from_slice(&value.to_be_bytes());
    }
    let frame = decode_xwd(&spec16_be.stream(&data16_be)).expect("decode 16-bit big-endian");
    assert_pixel(&frame, 1, 0, [132, 0, 0, 255]);
    assert_pixel(&frame, 2, 0, [255, 255, 255, 255]);

    // 8-bit 3-3-2 TrueColor masks.
    let mut spec332 = Spec::truecolor_le(3, 1);
    spec332.depth = 8;
    spec332.bpp = 8;
    spec332.bytes_per_line = 3;
    spec332.bitmap_unit = 8;
    spec332.bitmap_pad = 8;
    spec332.red = 0xE0;
    spec332.green = 0x1C;
    spec332.blue = 0x03;
    let frame = decode_xwd(&spec332.stream(&[0x00, 0x80, 0xE3])).expect("decode 332");
    assert_pixel(&frame, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&frame, 1, 0, [146, 0, 0, 255]);
    assert_pixel(&frame, 2, 0, [255, 0, 255, 255]);
    let info = probe_media(&spec332.stream(&[0x00, 0x80, 0xE3])).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(3));

    // Grayscale StaticGray 8-bit ramp, alpha 255.
    let mut spec_gray = Spec::truecolor_le(3, 1);
    spec_gray.depth = 8;
    spec_gray.bpp = 8;
    spec_gray.bytes_per_line = 3;
    spec_gray.bitmap_unit = 8;
    spec_gray.bitmap_pad = 8;
    spec_gray.visual = 0;
    spec_gray.red = 0;
    spec_gray.green = 0;
    spec_gray.blue = 0;
    spec_gray.colormap_entries = 256;
    let frame = decode_xwd(&spec_gray.stream(&[0, 128, 255])).expect("decode 8-bit gray");
    assert_pixel(&frame, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&frame, 1, 0, [128, 128, 128, 255]);
    assert_pixel(&frame, 2, 0, [255, 255, 255, 255]);
    let info = probe_media(&spec_gray.stream(&[0, 128, 255])).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(info.video_bits_per_pixel, Some(8));

    // 16-bit grayscale (high-byte/rounded scaling to 8-bit).
    let mut spec_gray16 = spec_gray.clone();
    spec_gray16.depth = 16;
    spec_gray16.bpp = 16;
    spec_gray16.bytes_per_line = 6;
    spec_gray16.bitmap_unit = 16;
    spec_gray16.bitmap_pad = 16;
    spec_gray16.colormap_entries = 0;
    let mut gray16_data = Vec::new();
    for value in [0x0000u16, 0x8000u16, 0xFFFFu16] {
        gray16_data.extend_from_slice(&value.to_le_bytes());
    }
    let frame = decode_xwd(&spec_gray16.stream(&gray16_data)).expect("decode 16-bit gray");
    assert_pixel(&frame, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&frame, 1, 0, [128, 128, 128, 255]);
    assert_pixel(&frame, 2, 0, [255, 255, 255, 255]);
    let info = probe_media(&spec_gray16.stream(&gray16_data)).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(16));
    assert_eq!(info.video_bits_per_pixel, Some(16));

    // 1-bit StaticGray ZPixmap, MSBFirst padding bits ignored.
    let mut spec_gray1 = spec_gray.clone();
    spec_gray1.width = 5;
    spec_gray1.window_width = 5;
    spec_gray1.depth = 1;
    spec_gray1.bpp = 1;
    spec_gray1.bytes_per_line = 1;
    spec_gray1.bit_order = 1;
    spec_gray1.colormap_entries = 2;
    // width 5, bits 1 0 1 0 1 in top bits, low padding bits set.
    let frame = decode_xwd(&spec_gray1.stream(&[0xAF])).expect("decode 1-bit gray");
    assert_pixel(&frame, 0, 0, [255, 255, 255, 255]);
    assert_pixel(&frame, 1, 0, [0, 0, 0, 255]);
    assert_pixel(&frame, 2, 0, [255, 255, 255, 255]);
    assert_pixel(&frame, 3, 0, [0, 0, 0, 255]);
    assert_pixel(&frame, 4, 0, [255, 255, 255, 255]);
    let info = probe_media(&spec_gray1.stream(&[0xAF])).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("blackandwhite"));
    assert_eq!(info.video_bits_per_pixel, Some(1));
}

#[test]
fn xwd_indexed_palettes_and_xy_formats_decode() {
    // 8-bit PseudoColor indexed palette, palette pixels arbitrary/out of order,
    // 16-bit RGB entries reduced by high byte, header little-endian.
    let mut spec = Spec::truecolor_le(4, 1);
    spec.depth = 8;
    spec.bpp = 8;
    spec.bytes_per_line = 4;
    spec.bitmap_unit = 8;
    spec.bitmap_pad = 8;
    spec.visual = 3;
    spec.red = 0;
    spec.green = 0;
    spec.blue = 0;
    spec.colormap_entries = 256;
    spec.ncolors = 2;
    let mut tail = Vec::new();
    tail.extend_from_slice(&color_entry(0, 0xFFFF, 0x1234, 0x00FF));
    tail.extend_from_slice(&color_entry(5, 0x0000, 0x8000, 0xABCD));
    tail.extend_from_slice(&[0, 5, 0, 5]);
    let bytes = spec.stream(&tail);
    let frame = decode_xwd(&bytes).expect("decode 8-bit indexed");
    assert_pixel(&frame, 0, 0, [255, 0x12, 0x00, 255]);
    assert_pixel(&frame, 1, 0, [0, 0x80, 0xAB, 255]);
    assert_pixel(&frame, 2, 0, [255, 0x12, 0x00, 255]);
    assert_pixel(&frame, 3, 0, [0, 0x80, 0xAB, 255]);
    let info = probe_media(&bytes).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("indexed"));
    assert_eq!(info.video_bits_per_pixel, Some(8));

    // Big-endian indexed palette entries are read in header byte order.
    let mut spec_be = spec.clone();
    spec_be.little = false;
    let mut tail_be = Vec::new();
    tail_be.extend_from_slice(&color_entry(0, 0xFFFF, 0x1234, 0x00FF));
    tail_be.extend_from_slice(&color_entry(5, 0x0000, 0x8000, 0xABCD));
    tail_be.extend_from_slice(&[0, 5, 0, 5]);
    let frame = decode_xwd(&spec_be.stream(&tail_be)).expect("decode big-endian indexed");
    assert_pixel(&frame, 0, 0, [255, 0x12, 0x00, 255]);
    assert_pixel(&frame, 1, 0, [0, 0x80, 0xAB, 255]);

    // 1-bit 2-entry palette in ZPixmap LSBFirst bit order.
    let mut spec1 = spec.clone();
    spec1.depth = 1;
    spec1.bpp = 1;
    spec1.bytes_per_line = 1;
    spec1.colormap_entries = 2;
    let mut tail1 = Vec::new();
    tail1.extend_from_slice(&color_entry(0, 0x1111, 0x2222, 0x3333));
    tail1.extend_from_slice(&color_entry(1, 0xAAAA, 0xBBBB, 0xCCCC));
    tail1.extend_from_slice(&[0b0000_1010]); // pixels 0,1,0,1 LSBFirst
    let bytes1 = spec1.stream(&tail1);
    let frame = decode_xwd(&bytes1).expect("decode 1-bit indexed");
    assert_pixel(&frame, 0, 0, [0x11, 0x22, 0x33, 255]);
    assert_pixel(&frame, 1, 0, [0xAA, 0xBB, 0xCC, 255]);
    assert_pixel(&frame, 2, 0, [0x11, 0x22, 0x33, 255]);
    assert_pixel(&frame, 3, 0, [0xAA, 0xBB, 0xCC, 255]);
    let info = probe_media(&bytes1).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("indexed"));
    assert_eq!(info.video_bits_per_pixel, Some(1));

    // GrayScale with a color table is decoded as indexed.
    let mut spec_gray_pal = spec.clone();
    spec_gray_pal.visual = 1;
    spec_gray_pal.width = 2;
    spec_gray_pal.window_width = 2;
    spec_gray_pal.bytes_per_line = 2;
    spec_gray_pal.ncolors = 2;
    let mut tail_gray_pal = Vec::new();
    tail_gray_pal.extend_from_slice(&color_entry(0, 0, 0, 0));
    tail_gray_pal.extend_from_slice(&color_entry(1, 0xFFFF, 0xFFFF, 0xFFFF));
    tail_gray_pal.extend_from_slice(&[0, 1]);
    let frame = decode_xwd(&spec_gray_pal.stream(&tail_gray_pal)).expect("decode gray palette");
    assert_pixel(&frame, 0, 0, [0, 0, 0, 255]);
    assert_pixel(&frame, 1, 0, [255, 255, 255, 255]);

    // XYBitmap: MSBFirst bit order, padding bits set and ignored.
    let mut xy = Spec::truecolor_le(3, 2);
    xy.format = 0;
    xy.depth = 1;
    xy.bpp = 1;
    xy.bytes_per_line = 1;
    xy.bitmap_unit = 8;
    xy.bitmap_pad = 8;
    xy.bit_order = 1;
    xy.visual = 0;
    xy.red = 0;
    xy.green = 0;
    xy.blue = 0;
    xy.colormap_entries = 2;
    let xy_bytes = xy.stream(&[0xBF, 0x7F]); // 101xxxxx, 011xxxxx -> 1,0,1 / 0,1,1
    let frame = decode_xwd(&xy_bytes).expect("decode XYBitmap MSBFirst");
    assert_pixel(&frame, 0, 0, [255, 255, 255, 255]);
    assert_pixel(&frame, 1, 0, [0, 0, 0, 255]);
    assert_pixel(&frame, 2, 0, [255, 255, 255, 255]);
    assert_pixel(&frame, 0, 1, [0, 0, 0, 255]);
    assert_pixel(&frame, 1, 1, [255, 255, 255, 255]);
    assert_pixel(&frame, 2, 1, [255, 255, 255, 255]);
    let info = probe_media(&xy_bytes).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(1));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("blackandwhite"));
    assert_eq!(info.video_bits_per_pixel, Some(1));

    // XYBitmap LSBFirst with a 2-entry StaticColor palette.
    let mut xy_lsb = xy.clone();
    xy_lsb.visual = 2;
    xy_lsb.bit_order = 0;
    xy_lsb.ncolors = 2;
    let mut xy_pal = Vec::new();
    xy_pal.extend_from_slice(&color_entry(0, 0x0100, 0x0200, 0x0300));
    xy_pal.extend_from_slice(&color_entry(1, 0xAA00, 0xBB00, 0xCC00));
    xy_pal.extend_from_slice(&[0b1111_1101, 0b0000_0010]); // row0 bits 1,0,1; row1 0,1,0
    let frame = decode_xwd(&xy_lsb.stream(&xy_pal)).expect("decode XYBitmap LSBFirst palette");
    assert_pixel(&frame, 0, 0, [0xAA, 0xBB, 0xCC, 255]);
    assert_pixel(&frame, 1, 0, [0x01, 0x02, 0x03, 255]);
    assert_pixel(&frame, 2, 0, [0xAA, 0xBB, 0xCC, 255]);
    assert_pixel(&frame, 0, 1, [0x01, 0x02, 0x03, 255]);
    assert_pixel(&frame, 1, 1, [0xAA, 0xBB, 0xCC, 255]);
    assert_pixel(&frame, 2, 1, [0x01, 0x02, 0x03, 255]);

    // XYPixmap depth 3 indexed: planes MSB-first, bit order MSBFirst.
    let mut xyp = Spec::truecolor_le(4, 1);
    xyp.format = 1;
    xyp.depth = 3;
    xyp.bpp = 1;
    xyp.bytes_per_line = 1;
    xyp.bitmap_unit = 8;
    xyp.bitmap_pad = 8;
    xyp.bit_order = 1;
    xyp.visual = 3;
    xyp.red = 0;
    xyp.green = 0;
    xyp.blue = 0;
    xyp.colormap_entries = 8;
    xyp.ncolors = 4;
    let pixel_values = [0b101u32, 0b010, 0b111, 0b000];
    let mut xyp_tail = Vec::new();
    xyp_tail.extend_from_slice(&color_entry(5, 0xFF00, 0x0000, 0x0000));
    xyp_tail.extend_from_slice(&color_entry(2, 0x00FF, 0xFF00, 0x0000));
    xyp_tail.extend_from_slice(&color_entry(7, 0x0000, 0x00FF, 0xFF00));
    xyp_tail.extend_from_slice(&color_entry(0, 0x1000, 0x2000, 0x3000));
    xyp_tail.extend_from_slice(&xy_planes(4, 1, 3, true, &pixel_values));
    let bytes_xyp = xyp.stream(&xyp_tail);
    let frame = decode_xwd(&bytes_xyp).expect("decode XYPixmap indexed");
    assert_pixel(&frame, 0, 0, [255, 0, 0, 255]);
    assert_pixel(&frame, 1, 0, [0, 255, 0, 255]);
    assert_pixel(&frame, 2, 0, [0, 0, 255, 255]);
    assert_pixel(&frame, 3, 0, [0x10, 0x20, 0x30, 255]);
    let info = probe_media(&bytes_xyp).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(3));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("indexed"));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));
    assert_eq!(info.video_bits_per_pixel, Some(3));

    // XYPixmap depth 24 TrueColor: MSB-first planes assembled into 24-bit
    // pixel values and extracted with standard masks.
    let mut xyp_tc = Spec::truecolor_le(2, 1);
    xyp_tc.format = 1;
    xyp_tc.depth = 24;
    xyp_tc.bpp = 1;
    xyp_tc.bytes_per_line = 1;
    xyp_tc.bitmap_unit = 8;
    xyp_tc.bitmap_pad = 8;
    xyp_tc.bit_order = 1;
    let tc_values = [0x123456u32, 0xABCDEF];
    let tc_data = xy_planes(2, 1, 24, true, &tc_values);
    let bytes_tc = xyp_tc.stream(&tc_data);
    let frame = decode_xwd(&bytes_tc).expect("decode XYPixmap truecolor");
    assert_pixel(&frame, 0, 0, [0x12, 0x34, 0x56, 255]);
    assert_pixel(&frame, 1, 0, [0xAB, 0xCD, 0xEF, 255]);
    let info = probe_media(&bytes_tc).unwrap();
    assert_eq!(info.video_bits_per_pixel, Some(24));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
}

#[test]
fn xwd_header_always_big_endian_and_pixel_words_follow_byte_order() {
    let fields: [u32; 25] = [
        100, 7, 2, 24, 2, 1, 0, 0, 32, 0, 32, 32, 8, 4, 0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 8,
        0, 0, 2, 1, 0, 0, 0,
    ];
    let mut header = Vec::new();
    for value in fields {
        header.extend_from_slice(&value.to_be_bytes());
    }
    assert_eq!(header.len(), HEADER_BYTES);
    assert_eq!(&header[28..32], &[0, 0, 0, 0]);

    // Standard big-endian header with byte_order 0 (LSBFirst pixel words).
    let mut lsb = header.clone();
    lsb.extend_from_slice(&[0x56, 0x34, 0x12, 0x00, 0xEF, 0xCD, 0xAB, 0x00]);
    let frame = decode_xwd(&lsb).expect("standard big-endian header with byte_order 0");
    assert_pixel(&frame, 0, 0, [0x12, 0x34, 0x56, 255]);
    assert_pixel(&frame, 1, 0, [0xAB, 0xCD, 0xEF, 255]);

    // byte_order 1 selects MSBFirst pixel words without changing header parsing.
    let mut msb = header.clone();
    msb[28..32].copy_from_slice(&1u32.to_be_bytes());
    msb.extend_from_slice(&[0x00, 0x12, 0x34, 0x56, 0x00, 0xAB, 0xCD, 0xEF]);
    let frame = decode_xwd(&msb).expect("byte_order 1 MSBFirst pixel words");
    assert_pixel(&frame, 0, 0, [0x12, 0x34, 0x56, 255]);
    assert_pixel(&frame, 1, 0, [0xAB, 0xCD, 0xEF, 255]);

    // With byte_order 0, the same bytes are byte-swapped pixel words.
    let mut swapped = header.clone();
    swapped.extend_from_slice(&[0x00, 0x12, 0x34, 0x56, 0x00, 0xAB, 0xCD, 0xEF]);
    let frame = decode_xwd(&swapped).expect("byte_order 0 swaps multi-byte pixel words");
    assert_pixel(&frame, 0, 0, [0x34, 0x12, 0x00, 255]);
    assert_pixel(&frame, 1, 0, [0xCD, 0xAB, 0x00, 255]);

    // A legacy little-endian header is not a valid v7 header.
    let mut le_header = Vec::new();
    for value in fields {
        le_header.extend_from_slice(&value.to_le_bytes());
    }
    le_header.extend_from_slice(&[0u8; 8]);
    assert!(matches!(
        decode_xwd(&le_header),
        Err(CodecError::Unsupported(_) | CodecError::Decode(_))
    ));

    // Encoder writes a big-endian header with byte_order 0 and LSBFirst pixels.
    let source = rgba_pattern(3, 2, true);
    let encoded = encode_xwd(&source).unwrap();
    assert_eq!(&encoded[0..4], &108u32.to_be_bytes());
    assert_eq!(&encoded[4..8], &7u32.to_be_bytes());
    assert_eq!(&encoded[28..32], &0u32.to_be_bytes());
    assert_eq!(decode_xwd(&encoded).unwrap(), opaque_copy(&source));
}

#[test]
fn xwd_truecolor_color_table_accepts_and_validates_bounded_entries() {
    let build = |ncolors: u32, colormap_entries: u32, pixel_tail: &[u8]| -> Vec<u8> {
        let mut spec = Spec::truecolor_le(2, 1);
        spec.ncolors = ncolors;
        spec.colormap_entries = colormap_entries;
        let mut tail = Vec::new();
        for index in 0..ncolors {
            tail.extend_from_slice(&color_entry(index, 0x1111, 0x2222, 0x3333));
        }
        tail.extend_from_slice(pixel_tail);
        spec.stream(&tail)
    };

    // Xorg-style 256-entry TrueColor table is accepted and ignored for pixels.
    let pixels = [0x56u8, 0x34, 0x12, 0, 0xEF, 0xCD, 0xAB, 0];
    let bytes = build(256, 256, &pixels);
    let frame = decode_xwd(&bytes).expect("TrueColor 256-entry color table");
    assert_pixel(&frame, 0, 0, [0x12, 0x34, 0x56, 255]);
    assert_pixel(&frame, 1, 0, [0xAB, 0xCD, 0xEF, 255]);
    assert_eq!(probe_media(&bytes).unwrap().width, Some(2));

    // 65,536 entries (documented cap) are accepted and ignored.
    let one_row = [0x56u8, 0x34, 0x12, 0, 0, 0, 0, 0];
    let large = build(
        MAX_XWD_TRUECOLOR_COLORS as u32,
        MAX_XWD_TRUECOLOR_COLORS as u32,
        &one_row,
    );
    let frame = decode_xwd(&large).expect("TrueColor 65,536-entry color table");
    assert_pixel(&frame, 0, 0, [0x12, 0x34, 0x56, 255]);

    // Truncated table (entries missing before image data).
    let mut spec = Spec::truecolor_le(2, 1);
    spec.ncolors = 256;
    spec.colormap_entries = 256;
    let mut truncated = Vec::new();
    for index in 0..255 {
        truncated.extend_from_slice(&color_entry(index, 0, 0, 0));
    }
    truncated.extend_from_slice(&pixels);
    assert!(matches!(
        decode_xwd(&spec.stream(&truncated)),
        Err(CodecError::Decode(_))
    ));
    let mut truncated_tail = Vec::new();
    for index in 0..256 {
        truncated_tail.extend_from_slice(&color_entry(index, 0, 0, 0));
    }
    truncated_tail.pop();
    assert!(matches!(
        decode_xwd(&spec.stream(&truncated_tail)),
        Err(CodecError::Decode(_))
    ));

    // Malformed table entries (flags/pad) are rejected.
    let mut table = Vec::new();
    for index in 0..256 {
        table.extend_from_slice(&color_entry(index, 0, 0, 0));
    }
    table.extend_from_slice(&pixels);
    let palette_offset = HEADER_BYTES + WINDOW_NAME.len();
    let mut bad_flags = spec.stream(&table);
    bad_flags[palette_offset + 10] = 0x06;
    assert!(matches!(decode_xwd(&bad_flags), Err(CodecError::Decode(_))));
    let mut bad_pad = spec.stream(&table);
    bad_pad[palette_offset + 11] = 1;
    assert!(matches!(decode_xwd(&bad_pad), Err(CodecError::Decode(_))));

    // Oversized TrueColor tables are rejected before allocation/overflow.
    for ncolors in [MAX_XWD_TRUECOLOR_COLORS as u32 + 1, u32::MAX] {
        let mut spec = Spec::truecolor_le(2, 1);
        spec.ncolors = ncolors;
        spec.colormap_entries = ncolors.min(65_536);
        let bytes = spec.stream(&pixels);
        assert!(matches!(decode_xwd(&bytes), Err(CodecError::Unsupported(_))));
        assert!(matches!(probe_media(&bytes), Err(CodecError::Unsupported(_))));
    }

    // Indexed PseudoColor table count limit stays strict at 256 entries.
    let mut indexed = Spec::truecolor_le(2, 1);
    indexed.depth = 8;
    indexed.bpp = 8;
    indexed.bytes_per_line = 2;
    indexed.bitmap_unit = 8;
    indexed.bitmap_pad = 8;
    indexed.visual = 3;
    indexed.red = 0;
    indexed.green = 0;
    indexed.blue = 0;
    indexed.colormap_entries = 256;
    indexed.ncolors = 257;
    let mut tail = Vec::new();
    for index in 0..256 {
        tail.extend_from_slice(&color_entry(index, 0, 0, 0));
    }
    tail.extend_from_slice(&[0, 1]);
    assert!(matches!(
        decode_xwd(&indexed.stream(&tail)),
        Err(CodecError::Unsupported(_))
    ));
}

#[test]
fn xwd_xy_xoffset_bitmap_unit_orders_stride_and_zpixmap_stride() {
    let width = 13usize;
    let height = 2usize;
    let xoffset = 5usize;
    let bits: Vec<u32> = (0..width * height)
        .map(|index| u32::from((index * 7 + 3) % 5 < 2))
        .collect();
    for unit in [8u32, 16, 32] {
        for byte_order_lsb in [true, false] {
            for bit_order_msb in [false, true] {
                let pad = 32u32;
                let (data, bpl) = xy_data(
                    width,
                    height,
                    1,
                    xoffset,
                    unit,
                    byte_order_lsb,
                    bit_order_msb,
                    pad,
                    &bits,
                );
                assert_eq!(bpl, 4);
                let mut spec = Spec::truecolor_le(width as u32, height as u32);
                spec.format = 0;
                spec.depth = 1;
                spec.bpp = 1;
                spec.xoffset = xoffset as u32;
                spec.window_width = (width + xoffset) as u32;
                spec.bytes_per_line = bpl as u32;
                spec.bitmap_unit = unit;
                spec.bitmap_pad = pad;
                spec.bit_order = u32::from(bit_order_msb);
                spec.little = byte_order_lsb;
                spec.visual = 0;
                spec.red = 0;
                spec.green = 0;
                spec.blue = 0;
                spec.colormap_entries = 2;
                let bytes = spec.stream(&data);
                let frame = decode_xwd(&bytes).unwrap_or_else(|error| {
                    panic!(
                        "XYBitmap unit {unit} byte_order_lsb {byte_order_lsb} bit_order_msb {bit_order_msb}: {error}"
                    )
                });
                for y in 0..height {
                    for x in 0..width {
                        let expected = if bits[y * width + x] != 0 {
                            [255, 255, 255, 255]
                        } else {
                            [0, 0, 0, 255]
                        };
                        assert_pixel(&frame, x as u32, y as u32, expected);
                    }
                }
                let info = probe_media(&bytes).unwrap();
                assert_eq!(info.image_bits_per_channel, Some(1));
                assert_eq!(info.image_color_type.as_deref(), Some("blackandwhite"));
                assert_eq!(info.video_bits_per_pixel, Some(1));

                // Undersized stride is rejected even when the data length matches it.
                let mut bad = spec.clone();
                bad.bytes_per_line = (bpl - 1) as u32;
                let bad_data = vec![0u8; (bpl - 1) * height];
                assert!(matches!(
                    decode_xwd(&bad.stream(&bad_data)),
                    Err(CodecError::Decode(_))
                ));
            }
        }
    }

    // XYPixmap with xoffset, unit/order combinations, and 3-bit grayscale values.
    let width = 11usize;
    let height = 2usize;
    let xoffset = 7usize;
    let depth = 3usize;
    let values: Vec<u32> = (0..width * height)
        .map(|index| ((index * 3 + 1) % 8) as u32)
        .collect();
    for unit in [8u32, 16, 32] {
        for byte_order_lsb in [true, false] {
            for bit_order_msb in [false, true] {
                let pad = 32u32;
                let (data, bpl) = xy_data(
                    width,
                    height,
                    depth,
                    xoffset,
                    unit,
                    byte_order_lsb,
                    bit_order_msb,
                    pad,
                    &values,
                );
                assert_eq!(bpl, 4);
                let mut spec = Spec::truecolor_le(width as u32, height as u32);
                spec.format = 1;
                spec.depth = depth as u32;
                spec.bpp = 1;
                spec.xoffset = xoffset as u32;
                spec.window_width = (width + xoffset) as u32;
                spec.bytes_per_line = bpl as u32;
                spec.bitmap_unit = unit;
                spec.bitmap_pad = pad;
                spec.bit_order = u32::from(bit_order_msb);
                spec.little = byte_order_lsb;
                spec.visual = 0;
                spec.red = 0;
                spec.green = 0;
                spec.blue = 0;
                spec.colormap_entries = 8;
                let bytes = spec.stream(&data);
                let frame = decode_xwd(&bytes).unwrap_or_else(|error| {
                    panic!(
                        "XYPixmap unit {unit} byte_order_lsb {byte_order_lsb} bit_order_msb {bit_order_msb}: {error}"
                    )
                });
                for y in 0..height {
                    for x in 0..width {
                        let value = values[y * width + x];
                        let gray = ((value * 255 + 3) / 7) as u8;
                        assert_pixel(&frame, x as u32, y as u32, [gray, gray, gray, 255]);
                    }
                }
                let info = probe_media(&bytes).unwrap();
                assert_eq!(info.image_bits_per_channel, Some(3));
                assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));
                assert_eq!(info.video_bits_per_pixel, Some(3));

                let mut bad = spec.clone();
                bad.bytes_per_line = (bpl - 1) as u32;
                let bad_data = vec![0u8; (bpl - 1) * height * depth];
                assert!(matches!(
                    decode_xwd(&bad.stream(&bad_data)),
                    Err(CodecError::Decode(_))
                ));
            }
        }
    }

    // bitmap_pad 8/16/32 stride rounding and bitmap_unit > bitmap_pad rejection.
    let (data, bpl) = xy_data(9, 1, 1, 0, 8, true, false, 8, &[1, 0, 1, 0, 1, 0, 1, 0, 1]);
    assert_eq!(bpl, 2);
    let mut spec = Spec::truecolor_le(9, 1);
    spec.format = 0;
    spec.depth = 1;
    spec.bpp = 1;
    spec.bytes_per_line = 1;
    spec.bitmap_unit = 8;
    spec.bitmap_pad = 8;
    spec.bit_order = 0;
    spec.little = true;
    spec.visual = 0;
    spec.red = 0;
    spec.green = 0;
    spec.blue = 0;
    spec.colormap_entries = 2;
    assert!(matches!(
        decode_xwd(&spec.stream(&data[..1])),
        Err(CodecError::Decode(_))
    ));
    spec.bytes_per_line = 2;
    let frame = decode_xwd(&spec.stream(&data)).expect("padded XYBitmap row");
    assert_pixel(&frame, 0, 0, [255, 255, 255, 255]);
    assert_pixel(&frame, 1, 0, [0, 0, 0, 255]);

    let (data16, bpl16) = xy_data(7, 1, 1, 3, 16, true, true, 16, &[1, 1, 0, 1, 0, 0, 1]);
    assert_eq!(bpl16, 2);
    spec.xoffset = 3;
    spec.window_width = 10;
    spec.bytes_per_line = 1;
    spec.bitmap_unit = 16;
    spec.bitmap_pad = 16;
    spec.bit_order = 1;
    assert!(matches!(
        decode_xwd(&spec.stream(&data16[..1])),
        Err(CodecError::Decode(_))
    ));
    spec.bytes_per_line = 2;
    let frame = decode_xwd(&spec.stream(&data16)).expect("16-bit unit XYBitmap with xoffset");
    assert_pixel(&frame, 0, 0, [255, 255, 255, 255]);
    assert_pixel(&frame, 1, 0, [255, 255, 255, 255]);
    assert_pixel(&frame, 2, 0, [0, 0, 0, 255]);
    assert_pixel(&frame, 6, 0, [255, 255, 255, 255]);

    let mut bad_unit = spec.clone();
    bad_unit.bitmap_unit = 32;
    bad_unit.bitmap_pad = 8;
    bad_unit.bytes_per_line = 8;
    let bad_data = vec![0u8; 8];
    assert!(matches!(
        decode_xwd(&bad_unit.stream(&bad_data)),
        Err(CodecError::Decode(_))
    ));

    // ZPixmap stride follows XCreateImage bitmap_pad rounding.
    let mut zpix = Spec::truecolor_le(1, 1);
    zpix.depth = 24;
    zpix.bpp = 24;
    zpix.bytes_per_line = 3;
    zpix.bitmap_unit = 8;
    zpix.bitmap_pad = 32;
    assert!(matches!(
        decode_xwd(&zpix.stream(&[0, 0, 0])),
        Err(CodecError::Decode(_))
    ));
    zpix.bytes_per_line = 4;
    let frame = decode_xwd(&zpix.stream(&[3, 2, 1, 0])).expect("ZPixmap bitmap_pad-padded row");
    assert_pixel(&frame, 0, 0, [1, 2, 3, 255]);
}

#[test]
fn xwd_rejects_malformed_unsupported_and_probes_paths() {
    let valid = encode_xwd(&rgba_pattern(2, 2, false)).unwrap();
    assert_eq!(decode_xwd(&valid).unwrap().width(), 2);

    // Header truncation and invalid endianness word patterns.
    assert!(matches!(decode_xwd(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(
        decode_xwd(&valid[..HEADER_BYTES - 1]),
        Err(CodecError::Decode(_))
    ));
    for pattern in [
        [0u8, 0, 0, 2],
        [1, 0, 0, 0],
        [0, 0, 1, 0],
        [0xFF, 0, 0, 0],
    ] {
        let mut bad = valid.clone();
        bad[28..32].copy_from_slice(&pattern);
        assert!(
            matches!(decode_xwd(&bad), Err(CodecError::Decode(_))),
            "expected decode error for byte_order bytes {pattern:?}"
        );
    }
    let mut inconsistent_be = Spec::truecolor_le(2, 2);
    inconsistent_be.little = false;
    let mut bytes = inconsistent_be.stream(&vec![0u8; 16]);
    bytes[28..32].copy_from_slice(&[1, 0, 0, 0]);
    assert!(matches!(decode_xwd(&bytes), Err(CodecError::Decode(_))));

    // Header size, window name, version and format.
    let mut spec = Spec::truecolor_le(1, 1);
    spec.header_size = Some(99);
    assert!(matches!(
        decode_xwd(&spec.stream(&vec![0u8; 4])),
        Err(CodecError::Decode(_))
    ));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.header_size = Some(120);
    assert!(matches!(
        decode_xwd(&spec.stream(&[0u8; 4])),
        Err(CodecError::Decode(_))
    ));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.window_name = b"Very Long Window Name\0".to_vec();
    let ok = spec.stream(&vec![0u8; 4]);
    assert_eq!(decode_xwd(&ok).unwrap().width(), 1);
    let mut spec = Spec::truecolor_le(1, 1);
    spec.window_name = Vec::new();
    spec.header_size = Some(100);
    assert_eq!(decode_xwd(&spec.stream(&vec![0u8; 4])).unwrap().width(), 1);
    for version in [6u32, 8, 0xFFFF] {
        let mut spec = Spec::truecolor_le(1, 1);
        spec.version = version;
        let bytes = spec.stream(&vec![0u8; 4]);
        assert!(matches!(decode_xwd(&bytes), Err(CodecError::Unsupported(_))));
        assert!(matches!(probe_media(&bytes), Err(CodecError::Unsupported(_))));
    }
    for format in [3u32, 0xFFFF] {
        let mut spec = Spec::truecolor_le(1, 1);
        spec.format = format;
        let bytes = spec.stream(&vec![0u8; 4]);
        assert!(matches!(decode_xwd(&bytes), Err(CodecError::Unsupported(_))));
    }

    // Dimensions, depth, bits_per_pixel and alignment fields.
    let mut spec = Spec::truecolor_le(1, 1);
    spec.width = 0;
    assert!(matches!(decode_xwd(&spec.stream(&[])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.height = 0;
    assert!(matches!(decode_xwd(&spec.stream(&[])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.width = MAX_XWD_DIMENSION + 1;
    assert!(matches!(decode_xwd(&spec.stream(&[])), Err(CodecError::Unsupported(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.height = MAX_XWD_DIMENSION + 1;
    assert!(matches!(decode_xwd(&spec.stream(&[])), Err(CodecError::Unsupported(_))));
    let mut spec = Spec::truecolor_le(16_384, 4_097);
    spec.bytes_per_line = 16_384 * 4;
    spec.window_width = 16_384;
    spec.window_height = 4_097;
    assert!(matches!(decode_xwd(&spec.stream(&[])), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&spec.stream(&[])), Err(CodecError::Unsupported(_))));

    let mut spec = Spec::truecolor_le(1, 1);
    spec.depth = 0;
    assert!(matches!(decode_xwd(&spec.stream(&[])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.depth = 33;
    assert!(matches!(decode_xwd(&spec.stream(&[])), Err(CodecError::Unsupported(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.bpp = 0;
    assert!(matches!(decode_xwd(&spec.stream(&[])), Err(CodecError::Decode(_))));
    for bpp in [4u32, 12, 64] {
        let mut spec = Spec::truecolor_le(1, 1);
        spec.bpp = bpp;
        spec.bytes_per_line = 8;
        assert!(matches!(decode_xwd(&spec.stream(&[])), Err(CodecError::Unsupported(_))));
    }
    let mut spec = Spec::truecolor_le(1, 1);
    spec.bitmap_unit = 7;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.bit_order = 2;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.bitmap_pad = 7;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(3, 1);
    spec.bytes_per_line = 8;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 8])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.bytes_per_line = 4_294_967_295;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Unsupported(_))));

    // xoffset sanity against window_width.
    let mut spec = Spec::truecolor_le(2, 1);
    spec.xoffset = 3;
    spec.window_width = 2;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 8])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(2, 1);
    spec.xoffset = 1;
    spec.window_width = 0;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 8])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(2, 1);
    spec.xoffset = 2;
    spec.window_width = 2;
    assert_eq!(decode_xwd(&spec.stream(&vec![0u8; 8])).unwrap().width(), 2);

    // Visual class, bits_per_rgb, colormap_entries, ncolors limits.
    let mut spec = Spec::truecolor_le(1, 1);
    spec.visual = 6;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.visual = 5;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Unsupported(_))));
    for bits in [0u32, 17] {
        let mut spec = Spec::truecolor_le(1, 1);
        spec.bits_per_rgb = bits;
        assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Decode(_))));
    }
    let mut spec = Spec::truecolor_le(1, 1);
    spec.colormap_entries = 65_537;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Unsupported(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.ncolors = MAX_XWD_TRUECOLOR_COLORS as u32 + 1;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Unsupported(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.ncolors = u32::MAX;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Unsupported(_))));

    // TrueColor mask validation and color table rejection.
    for (red, green, blue) in [
        (0u32, 0x0000_FF00u32, 0x0000_00FFu32),
        (0x00FF_0000, 0x00FF_0000, 0x0000_00FF),
        (0x00AA_0000, 0x0000_FF00, 0x0000_00FF),
        (0x0100_0000, 0x0000_FF00, 0x0000_00FF),
    ] {
        let mut spec = Spec::truecolor_le(1, 1);
        spec.red = red;
        spec.green = green;
        spec.blue = blue;
        assert!(
            matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Decode(_))),
            "expected decode error for masks {red:08X}/{green:08X}/{blue:08X}"
        );
    }
    let mut spec = Spec::truecolor_le(1, 1);
    spec.bits_per_rgb = 4;
    assert!(matches!(decode_xwd(&spec.stream(&vec![0u8; 4])), Err(CodecError::Decode(_))));
    // TrueColor color tables are accepted and ignored for pixel extraction,
    // but entry structure (flags 0x07, pad 0) is still validated.
    let mut spec = Spec::truecolor_le(1, 1);
    spec.ncolors = 1;
    let mut tail = vec![0u8; 12 + 4];
    tail[10] = 0x07;
    let bytes = spec.stream(&tail);
    assert_eq!(decode_xwd(&bytes).unwrap().width(), 1);
    assert_eq!(probe_media(&bytes).unwrap().width, Some(1));
    let mut bad_flags = tail.clone();
    bad_flags[10] = 0x06;
    assert!(matches!(decode_xwd(&spec.stream(&bad_flags)), Err(CodecError::Decode(_))));
    let mut bad_pad = tail.clone();
    bad_pad[11] = 1;
    assert!(matches!(decode_xwd(&spec.stream(&bad_pad)), Err(CodecError::Decode(_))));

    // Indexed table validation: missing table, bounds, truncation, duplicate,
    // flags/pad, colormap_entries and index lookup.
    let indexed_spec = || {
        let mut spec = Spec::truecolor_le(2, 1);
        spec.depth = 8;
        spec.bpp = 8;
        spec.bytes_per_line = 2;
        spec.bitmap_unit = 8;
        spec.bitmap_pad = 8;
        spec.visual = 3;
        spec.red = 0;
        spec.green = 0;
        spec.blue = 0;
        spec.colormap_entries = 256;
        spec.ncolors = 2;
        spec
    };
    let mut spec = indexed_spec();
    spec.ncolors = 0;
    let bytes = spec.stream(&[0, 1]);
    assert!(matches!(decode_xwd(&bytes), Err(CodecError::Decode(_))));
    let mut spec = indexed_spec();
    spec.colormap_entries = 1;
    let mut tail = Vec::new();
    tail.extend_from_slice(&color_entry(0, 0, 0, 0));
    tail.extend_from_slice(&color_entry(1, 255, 255, 255));
    tail.extend_from_slice(&[0, 1]);
    let bytes = spec.stream(&tail);
    assert!(matches!(decode_xwd(&bytes), Err(CodecError::Decode(_))));
    let mut spec = indexed_spec();
    spec.colormap_entries = 257;
    assert!(matches!(decode_xwd(&spec.stream(&tail)), Err(CodecError::Decode(_))));

    let mut spec = indexed_spec();
    spec.ncolors = 2;
    let bytes = spec.stream(&[0, 1]);
    assert!(matches!(decode_xwd(&bytes), Err(CodecError::Decode(_))));

    let mut tail = Vec::new();
    tail.extend_from_slice(&color_entry(0, 0, 0, 0));
    tail.extend_from_slice(&[0, 1]); // missing second entry (truncated table)
    let bytes = indexed_spec().stream(&tail);
    assert!(matches!(decode_xwd(&bytes), Err(CodecError::Decode(_))));

    let mut tail = Vec::new();
    tail.extend_from_slice(&color_entry(0, 0, 0, 0));
    tail.extend_from_slice(&color_entry(0, 255, 255, 255));
    tail.extend_from_slice(&[0, 0]);
    let bytes = indexed_spec().stream(&tail);
    assert!(matches!(decode_xwd(&bytes), Err(CodecError::Decode(_))));

    let mut tail = Vec::new();
    tail.extend_from_slice(&color_entry(0, 0, 0, 0));
    tail.extend_from_slice(&color_entry(300, 255, 255, 255));
    tail.extend_from_slice(&[0, 1]);
    let bytes = indexed_spec().stream(&tail);
    assert!(matches!(decode_xwd(&bytes), Err(CodecError::Decode(_))));

    let mut tail = Vec::new();
    tail.extend_from_slice(&color_entry(0, 0, 0, 0));
    tail.extend_from_slice(&color_entry(1, 255, 255, 255));
    tail.extend_from_slice(&[0, 1]);
    let palette_offset = HEADER_BYTES + WINDOW_NAME.len();
    let mut bad_flags = indexed_spec().stream(&tail.clone());
    bad_flags[palette_offset + 10] = 0x06;
    assert!(matches!(decode_xwd(&bad_flags), Err(CodecError::Decode(_))));
    let mut bad_pad = indexed_spec().stream(&tail.clone());
    bad_pad[palette_offset + 11] = 1;
    assert!(matches!(decode_xwd(&bad_pad), Err(CodecError::Decode(_))));

    // Used index missing from palette.
    let mut tail_missing = Vec::new();
    tail_missing.extend_from_slice(&color_entry(0, 0, 0, 0));
    tail_missing.extend_from_slice(&color_entry(1, 255, 255, 255));
    tail_missing.extend_from_slice(&[0, 7]);
    let bytes = indexed_spec().stream(&tail_missing);
    assert!(matches!(decode_xwd(&bytes), Err(CodecError::Decode(_))));

    // 1-bit palette entry pixel out of range.
    let mut spec1 = indexed_spec();
    spec1.depth = 1;
    spec1.bpp = 1;
    spec1.bytes_per_line = 1;
    spec1.ncolors = 2;
    spec1.colormap_entries = 2;
    let mut tail1 = Vec::new();
    tail1.extend_from_slice(&color_entry(0, 0, 0, 0));
    tail1.extend_from_slice(&color_entry(2, 255, 255, 255));
    tail1.push(0);
    let bytes1 = spec1.stream(&tail1);
    assert!(matches!(decode_xwd(&bytes1), Err(CodecError::Decode(_))));

    // Unsupported indexed bpp 16 and grayscale bpp 24 (valid data lengths).
    let mut spec = Spec::truecolor_le(1, 1);
    spec.depth = 16;
    spec.bpp = 16;
    spec.bytes_per_line = 2;
    spec.bitmap_unit = 16;
    spec.bitmap_pad = 16;
    spec.visual = 3;
    spec.red = 0;
    spec.green = 0;
    spec.blue = 0;
    spec.ncolors = 1;
    spec.colormap_entries = 1;
    let mut tail = Vec::new();
    tail.extend_from_slice(&color_entry(0, 0, 0, 0));
    tail.extend_from_slice(&[0, 0]);
    assert!(matches!(
        decode_xwd(&spec.stream(&tail)),
        Err(CodecError::Unsupported(_))
    ));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.depth = 24;
    spec.bpp = 24;
    spec.bytes_per_line = 3;
    spec.bitmap_unit = 8;
    spec.bitmap_pad = 8;
    spec.visual = 0;
    spec.red = 0;
    spec.green = 0;
    spec.blue = 0;
    assert!(matches!(
        decode_xwd(&spec.stream(&[0, 0, 0])),
        Err(CodecError::Unsupported(_))
    ));

    // XY format structural mismatches and indexed XYPixmap depth > 8.
    let mut spec = Spec::truecolor_le(1, 1);
    spec.format = 0;
    spec.depth = 2;
    spec.bpp = 1;
    spec.bitmap_unit = 8;
    spec.bitmap_pad = 8;
    assert!(matches!(decode_xwd(&spec.stream(&[0])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.format = 0;
    spec.depth = 1;
    spec.bpp = 8;
    spec.bitmap_unit = 8;
    spec.bitmap_pad = 8;
    assert!(matches!(decode_xwd(&spec.stream(&[0])), Err(CodecError::Decode(_))));
    let mut spec = Spec::truecolor_le(1, 1);
    spec.format = 1;
    spec.depth = 9;
    spec.bpp = 1;
    spec.bytes_per_line = 1;
    spec.bitmap_unit = 8;
    spec.bitmap_pad = 8;
    spec.visual = 3;
    spec.red = 0;
    spec.green = 0;
    spec.blue = 0;
    spec.ncolors = 1;
    spec.colormap_entries = 256;
    let mut tail = Vec::new();
    tail.extend_from_slice(&color_entry(0, 0, 0, 0));
    tail.extend_from_slice(&vec![0u8; 9]);
    assert!(matches!(
        decode_xwd(&spec.stream(&tail)),
        Err(CodecError::Unsupported(_))
    ));

    // Probe classification keeps malformed XWD header fields typed decode
    // (not Unknown/unsupported) for version 7 ZPixmap headers.
    let mut bad_header = Spec::truecolor_le(1, 1);
    bad_header.header_size = Some(99);
    let bad_header_bytes = bad_header.stream(&[0u8; 4]);
    assert!(matches!(decode_xwd(&bad_header_bytes), Err(CodecError::Decode(_))));
    assert!(matches!(probe_media(&bad_header_bytes), Err(CodecError::Decode(_))));
    let mut bad_bpp = Spec::truecolor_le(1, 1);
    bad_bpp.bpp = 0;
    let bad_bpp_bytes = bad_bpp.stream(&[0u8; 4]);
    assert!(matches!(decode_xwd(&bad_bpp_bytes), Err(CodecError::Decode(_))));
    assert!(matches!(probe_media(&bad_bpp_bytes), Err(CodecError::Decode(_))));
    let mut bad_visual = Spec::truecolor_le(1, 1);
    bad_visual.visual = 6;
    let bad_visual_bytes = bad_visual.stream(&[0u8; 4]);
    assert!(matches!(decode_xwd(&bad_visual_bytes), Err(CodecError::Decode(_))));
    assert!(matches!(probe_media(&bad_visual_bytes), Err(CodecError::Decode(_))));
    let mut bad_unit = Spec::truecolor_le(1, 1);
    bad_unit.bitmap_unit = 7;
    let bad_unit_bytes = bad_unit.stream(&[0u8; 4]);
    assert!(matches!(decode_xwd(&bad_unit_bytes), Err(CodecError::Decode(_))));
    assert!(matches!(probe_media(&bad_unit_bytes), Err(CodecError::Decode(_))));

    // Truncation/trailing and probe classification/path probes.
    assert!(matches!(
        decode_xwd(&valid[..valid.len() - 1]),
        Err(CodecError::Decode(_))
    ));
    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(matches!(decode_xwd(&trailing), Err(CodecError::Decode(_))));
    let mut truncated = valid.clone();
    truncated.truncate(HEADER_BYTES + 2);
    assert!(matches!(probe_media(&truncated), Err(CodecError::Decode(_))));
    assert!(matches!(probe_media(&[]), Err(CodecError::Unsupported(_))));
    assert_eq!(
        probe_media(b"not an XWD image").unwrap_err().code(),
        "unsupported"
    );
    assert_eq!(
        probe_media(&valid).unwrap().container,
        ContainerFormat::Xwd
    );

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "ninocut-xwd-{}-{unique}.xwd",
        std::process::id()
    ));
    std::fs::write(&path, &valid).unwrap();
    assert_eq!(probe_path(&path).unwrap(), ContainerFormat::Xwd);
    assert_eq!(
        probe_media_path(&path).unwrap().container,
        ContainerFormat::Xwd
    );
    std::fs::remove_file(&path).unwrap();
}
