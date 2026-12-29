//! M35 codec coverage: Apple QuickDraw PICT still-image decode/encode,
//! probe metadata, deterministic roundtrips, indexed/bitmap/direct layouts,
//! regions, clipping, malformed/truncated/trailing/unsupported errors, and
//! resource limits.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_PICT_DIMENSION, MAX_PICT_INPUT_BYTES,
    MAX_PICT_OUTPUT_BYTES, MAX_PICT_PIXELS, MAX_PICT_WORKING_BYTES, decode_pict, encode_pict,
    probe_media,
};

const PAD: usize = 512;

#[derive(Clone, Copy, Debug)]
struct R {
    top: i16,
    left: i16,
    bottom: i16,
    right: i16,
}

const fn r(top: i16, left: i16, bottom: i16, right: i16) -> R {
    R {
        top,
        left,
        bottom,
        right,
    }
}

fn be16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn be32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_rect(out: &mut Vec<u8>, rect: R) {
    for value in [rect.top, rect.left, rect.bottom, rect.right] {
        be16(out, value as u16);
    }
}

fn v2_header(frame: R) -> Vec<u8> {
    let mut out = vec![0u8; PAD];
    be16(&mut out, 0);
    push_rect(&mut out, frame);
    be16(&mut out, 0x0011);
    be16(&mut out, 0x02FF);
    be16(&mut out, 0x0C00);
    be16(&mut out, 0xFFFE);
    be16(&mut out, 0x0000);
    be32(&mut out, 0x0048_0000);
    be32(&mut out, 0x0048_0000);
    push_rect(&mut out, frame);
    be32(&mut out, 0);
    out
}

fn v2_picture(frame: R, ops: &[u8]) -> Vec<u8> {
    let mut out = v2_header(frame);
    out.extend_from_slice(ops);
    if out.len() % 2 != 0 {
        out.push(0);
    }
    be16(&mut out, 0x00FF);
    out
}

fn v1_picture(frame: R, padded_stanza: bool, ops: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    be16(&mut out, 0);
    push_rect(&mut out, frame);
    if padded_stanza {
        out.extend_from_slice(&[0x00, 0x11, 0x01]);
    } else {
        out.extend_from_slice(&[0x11, 0x01]);
    }
    out.extend_from_slice(ops);
    out.push(0xFF);
    out
}

fn packbits_literal(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut index = 0usize;
    while index < data.len() {
        let end = (index + 128).min(data.len());
        out.push((end - index - 1) as u8);
        out.extend_from_slice(&data[index..end]);
        index = end;
    }
    out
}

fn row_record(row: &[u8], row_bytes: usize) -> Vec<u8> {
    let packed = packbits_literal(row);
    let mut out = Vec::new();
    if row_bytes > 250 {
        be16(&mut out, packed.len() as u16);
    } else {
        out.push(packed.len() as u8);
    }
    out.extend_from_slice(&packed);
    out
}

fn rect_region(bounds: R) -> Vec<u8> {
    let mut out = Vec::new();
    be16(&mut out, 10);
    push_rect(&mut out, bounds);
    out
}

fn inversion_region(bounds: R, tokens: &[i16]) -> Vec<u8> {
    let mut out = Vec::new();
    be16(&mut out, (10 + tokens.len() * 2) as u16);
    push_rect(&mut out, bounds);
    for token in tokens {
        be16(&mut out, *token as u16);
    }
    out
}

fn bits_op(
    opcode: u16,
    row_bytes: u16,
    bounds: R,
    src: R,
    dst: R,
    region: Option<&[u8]>,
    rows: &[Vec<u8>],
) -> Vec<u8> {
    let packed = matches!(opcode, 0x0098 | 0x0099);
    let with_region = matches!(opcode, 0x0091 | 0x0099);
    let mut out = Vec::new();
    be16(&mut out, opcode);
    be16(&mut out, row_bytes);
    push_rect(&mut out, bounds);
    push_rect(&mut out, src);
    push_rect(&mut out, dst);
    be16(&mut out, 0);
    if with_region {
        out.extend_from_slice(region.expect("region required"));
    }
    for row in rows {
        if packed && usize::from(row_bytes) >= 8 {
            out.extend_from_slice(&row_record(row, usize::from(row_bytes)));
        } else {
            out.extend_from_slice(row);
        }
    }
    out
}

fn v1_bits_op(opcode: u8, row_bytes: u16, bounds: R, src: R, dst: R, rows: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(opcode);
    be16(&mut out, row_bytes);
    push_rect(&mut out, bounds);
    push_rect(&mut out, src);
    push_rect(&mut out, dst);
    be16(&mut out, 0);
    for row in rows {
        out.extend_from_slice(row);
    }
    out
}

struct DirectOp<'a> {
    opcode: u16,
    row_bytes: u16,
    bounds: R,
    pack_type: u16,
    pixel_size: u16,
    components: u16,
    component_size: u16,
    pixel_type: u16,
    src: R,
    dst: R,
    region: Option<&'a [u8]>,
    data: &'a [u8],
}

impl<'a> DirectOp<'a> {
    fn new(
        row_bytes: u16,
        bounds: R,
        pack_type: u16,
        pixel_size: u16,
        components: u16,
        component_size: u16,
        data: &'a [u8],
    ) -> Self {
        Self {
            opcode: 0x009A,
            row_bytes,
            bounds,
            pack_type,
            pixel_size,
            components,
            component_size,
            pixel_type: 16,
            src: bounds,
            dst: bounds,
            region: None,
            data,
        }
    }

    fn build(&self) -> Vec<u8> {
        let mut out = Vec::new();
        be16(&mut out, self.opcode);
        be32(&mut out, 0);
        be16(&mut out, self.row_bytes | 0x8000);
        push_rect(&mut out, self.bounds);
        be16(&mut out, 0);
        be16(&mut out, self.pack_type);
        be32(&mut out, 0);
        be32(&mut out, 0x0048_0000);
        be32(&mut out, 0x0048_0000);
        be16(&mut out, self.pixel_type);
        be16(&mut out, self.pixel_size);
        be16(&mut out, self.components);
        be16(&mut out, self.component_size);
        be32(&mut out, 0);
        be32(&mut out, 0);
        be32(&mut out, 0);
        push_rect(&mut out, self.src);
        push_rect(&mut out, self.dst);
        be16(&mut out, 0);
        if let Some(region) = self.region {
            out.extend_from_slice(region);
        }
        out.extend_from_slice(self.data);
        out
    }
}

fn indexed_op(
    opcode: u16,
    row_bytes: u16,
    bounds: R,
    pixel_size: u16,
    ct_flags: u16,
    entries: &[(u16, u16, u16, u16)],
    src: R,
    dst: R,
    rows: &[Vec<u8>],
) -> Vec<u8> {
    let packed = matches!(opcode, 0x0098 | 0x0099);
    let mut out = Vec::new();
    be16(&mut out, opcode);
    be16(&mut out, row_bytes | 0x8000);
    push_rect(&mut out, bounds);
    be16(&mut out, 0);
    be16(&mut out, 0);
    be32(&mut out, 0);
    be32(&mut out, 0x0048_0000);
    be32(&mut out, 0x0048_0000);
    be16(&mut out, 0);
    be16(&mut out, pixel_size);
    be16(&mut out, 1);
    be16(&mut out, pixel_size);
    be32(&mut out, 0);
    be32(&mut out, 0);
    be32(&mut out, 0);
    be32(&mut out, 0);
    be16(&mut out, ct_flags);
    be16(&mut out, (entries.len() - 1) as u16);
    for &(value, red, green, blue) in entries {
        be16(&mut out, value);
        be16(&mut out, red);
        be16(&mut out, green);
        be16(&mut out, blue);
    }
    push_rect(&mut out, src);
    push_rect(&mut out, dst);
    be16(&mut out, 0);
    for row in rows {
        if packed && usize::from(row_bytes & 0x3FFF) >= 8 {
            out.extend_from_slice(&row_record(row, usize::from(row_bytes & 0x3FFF)));
        } else {
            out.extend_from_slice(row);
        }
    }
    out
}

fn pixel(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * frame.width() + x) * 4) as usize;
    let rgba = frame.rgba();
    [rgba[offset], rgba[offset + 1], rgba[offset + 2], rgba[offset + 3]]
}

fn pattern(width: u32, height: u32) -> Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            rgba.extend_from_slice(&[
                (index.wrapping_mul(53).wrapping_add(7) % 256) as u8,
                (index.wrapping_mul(29).wrapping_add(11) % 256) as u8,
                (index.wrapping_mul(97).wrapping_add(3) % 256) as u8,
                (index % 200) as u8,
            ]);
        }
    }
    Frame::new(width, height, rgba).unwrap()
}

#[test]
fn pict_roundtrip_encoder_deterministic_and_wrappers() {
    let frame = pattern(300, 3);
    let encoded = encode_pict(&frame).unwrap();
    assert_eq!(encoded.len() % 2, 0);
    assert_eq!(&encoded[..PAD], &vec![0u8; PAD][..]);
    let decoded = decode_pict(&encoded).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (300, 3));
    for y in 0..3 {
        for x in 0..300 {
            let expected = pixel(&frame, x, y);
            assert_eq!(
                pixel(&decoded, x, y),
                [expected[0], expected[1], expected[2], 255],
                "pixel ({x},{y})"
            );
        }
    }

    let trimmed = encoded[PAD..].to_vec();
    assert_eq!(decode_pict(&trimmed).unwrap(), decoded);
    let mut ole = b"PICT".to_vec();
    ole.extend_from_slice(&trimmed);
    assert_eq!(decode_pict(&ole).unwrap(), decoded);

    let small = pattern(1, 1);
    let small_encoded = encode_pict(&small).unwrap();
    assert_eq!(small_encoded, encode_pict(&small).unwrap());
    let small_decoded = decode_pict(&small_encoded).unwrap();
    let expected = pixel(&small, 0, 0);
    assert_eq!(
        pixel(&small_decoded, 0, 0),
        [expected[0], expected[1], expected[2], 255]
    );

    for bytes in [encoded.clone(), trimmed.clone(), ole.clone()] {
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Pict);
        assert_eq!(info.width, Some(300));
        assert_eq!(info.height, Some(3));
        assert_eq!(info.frame_count, Some(1));
        assert!(info.has_video);
        assert_eq!(info.video_codec.as_deref(), Some("pict"));
        assert_eq!(info.image_bits_per_channel, Some(8));
        assert_eq!(info.image_channels, Some(3));
        assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
        assert_eq!(info.image_compression.as_deref(), Some("packbits"));
    }
}

#[test]
fn pict_direct_bits_pack_types_and_alpha() {
    // packType 1, 16-bit raw RGB555.
    let data = [0x7C, 0x00, 0x03, 0xE0];
    let op = DirectOp::new(4, r(0, 0, 1, 2), 1, 16, 3, 5, &data).build();
    let pic = v2_picture(r(0, 0, 1, 2), &op);
    let frame = decode_pict(&pic).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&frame, 1, 0), [0, 255, 0, 255]);
    let info = probe_media(&pic).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(5));
    assert_eq!(info.image_channels, Some(3));
    assert_eq!(info.image_color_type.as_deref(), Some("rgb"));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));

    // packType 1, 32-bit raw straight ARGB (cmpCount 4).
    let data = [128, 10, 20, 30, 255, 40, 50, 60];
    let op = DirectOp::new(8, r(0, 0, 1, 2), 1, 32, 4, 8, &data).build();
    let pic = v2_picture(r(0, 0, 1, 2), &op);
    let frame = decode_pict(&pic).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [10, 20, 30, 128]);
    assert_eq!(pixel(&frame, 1, 0), [40, 50, 60, 255]);
    let info = probe_media(&pic).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));

    // packType 1, 32-bit raw XRGB (cmpCount 3 ignores the first byte).
    let data = [0xAA, 1, 2, 3, 0xBB, 4, 5, 6];
    let op = DirectOp::new(8, r(0, 0, 1, 2), 1, 32, 3, 8, &data).build();
    let frame = decode_pict(&v2_picture(r(0, 0, 1, 2), &op)).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [1, 2, 3, 255]);
    assert_eq!(pixel(&frame, 1, 0), [4, 5, 6, 255]);

    // packType 2, 24-bit raw RGB with a 32-bit PixMap header.
    let data = [1, 2, 3, 4, 5, 6];
    let op = DirectOp::new(8, r(0, 0, 1, 2), 2, 32, 3, 8, &data).build();
    let pic = v2_picture(r(0, 0, 1, 2), &op);
    let frame = decode_pict(&pic).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [1, 2, 3, 255]);
    assert_eq!(pixel(&frame, 1, 0), [4, 5, 6, 255]);
    assert_eq!(
        probe_media(&pic).unwrap().image_compression.as_deref(),
        Some("raw")
    );

    // packType 3, 16-bit PackBits: raw packet then run packet.
    let data = [9, 3, 0x7C, 0x00, 0x03, 0xE0, 0x00, 0x1F, 0x7F, 0xFF];
    let op = DirectOp::new(8, r(0, 0, 1, 4), 3, 16, 3, 5, &data).build();
    let pic = v2_picture(r(0, 0, 1, 4), &op);
    let frame = decode_pict(&pic).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&frame, 1, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(&frame, 2, 0), [0, 0, 255, 255]);
    assert_eq!(pixel(&frame, 3, 0), [255, 255, 255, 255]);
    assert_eq!(
        probe_media(&pic).unwrap().image_compression.as_deref(),
        Some("packbits")
    );
    let run = [3, 0xFD, 0x7C, 0x00];
    let op = DirectOp::new(8, r(0, 0, 1, 4), 3, 16, 3, 5, &run).build();
    let frame = decode_pict(&v2_picture(r(0, 0, 1, 4), &op)).unwrap();
    for x in 0..4 {
        assert_eq!(pixel(&frame, x, 0), [255, 0, 0, 255]);
    }

    // packType 4, planar PackBits RGB (three planes).
    let planes = [10, 20, 30, 40, 11, 21, 31, 41, 12, 22, 32, 42];
    let data = row_record(&planes, 16);
    let op = DirectOp::new(16, r(0, 0, 1, 4), 4, 32, 3, 8, &data).build();
    let pic = v2_picture(r(0, 0, 1, 4), &op);
    let frame = decode_pict(&pic).unwrap();
    for x in 0..4usize {
        assert_eq!(
            pixel(&frame, x as u32, 0),
            [planes[x], planes[4 + x], planes[8 + x], 255]
        );
    }
    assert_eq!(
        probe_media(&pic).unwrap().image_compression.as_deref(),
        Some("packbits")
    );

    // packType 4, planar PackBits ARGB (alpha plane first, straight alpha).
    let planes = [128, 255, 1, 2, 3, 4, 5, 6];
    let data = row_record(&planes, 8);
    let op = DirectOp::new(8, r(0, 0, 1, 2), 4, 32, 4, 8, &data).build();
    let pic = v2_picture(r(0, 0, 1, 2), &op);
    let frame = decode_pict(&pic).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [1, 3, 5, 128]);
    assert_eq!(pixel(&frame, 1, 0), [2, 4, 6, 255]);
    let info = probe_media(&pic).unwrap();
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));

    // packType 0 defaults: raw when rowBytes < 8, planar PackBits otherwise.
    let data = [128, 9, 8, 7];
    let op = DirectOp::new(4, r(0, 0, 1, 1), 0, 32, 4, 8, &data).build();
    let frame = decode_pict(&v2_picture(r(0, 0, 1, 1), &op)).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [9, 8, 7, 128]);

    let planes = [10, 20, 11, 21, 12, 22];
    let data = row_record(&planes, 8);
    let op = DirectOp::new(8, r(0, 0, 1, 2), 0, 32, 3, 8, &data).build();
    let frame = decode_pict(&v2_picture(r(0, 0, 1, 2), &op)).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [10, 11, 12, 255]);
    assert_eq!(pixel(&frame, 1, 0), [20, 21, 22, 255]);
}

#[test]
fn pict_bitmap_packbits_regions_crop_scaling_and_clip() {
    let bounds = r(0, 0, 1, 4);
    let rows = [vec![0xA0, 0x00]];

    // BitsRect 1-bit raw BitMap (1 = black, 0 = white).
    let op = bits_op(0x0090, 2, bounds, bounds, bounds, None, &rows);
    let pic = v2_picture(bounds, &op);
    let frame = decode_pict(&pic).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 1, 0), [255, 255, 255, 255]);
    assert_eq!(pixel(&frame, 2, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 3, 0), [255, 255, 255, 255]);
    let info = probe_media(&pic).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(1));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));

    // PackBitsRect with rowBytes < 8 also stores raw rows.
    let op = bits_op(0x0098, 2, bounds, bounds, bounds, None, &rows);
    let pic = v2_picture(bounds, &op);
    let frame = decode_pict(&pic).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 1, 0), [255, 255, 255, 255]);
    assert_eq!(
        probe_media(&pic).unwrap().image_compression.as_deref(),
        Some("raw")
    );

    // PackBitsRect BitMap: NOP + run packet on row 0, literal packet on row 1.
    let wide = r(0, 0, 2, 8);
    let mut rows_data = Vec::new();
    rows_data.extend_from_slice(&[3, 0x80, 0xF9, 0xFF]);
    rows_data.extend_from_slice(&row_record(&[0x80, 0, 0, 0, 0, 0, 0, 0], 8));
    let mut op = Vec::new();
    be16(&mut op, 0x0098);
    be16(&mut op, 8);
    push_rect(&mut op, wide);
    push_rect(&mut op, wide);
    push_rect(&mut op, wide);
    be16(&mut op, 0);
    op.extend_from_slice(&rows_data);
    let pic = v2_picture(wide, &op);
    let frame = decode_pict(&pic).unwrap();
    for x in 0..8 {
        assert_eq!(pixel(&frame, x, 0), [0, 0, 0, 255]);
    }
    assert_eq!(pixel(&frame, 0, 1), [0, 0, 0, 255]);
    for x in 1..8 {
        assert_eq!(pixel(&frame, x, 1), [255, 255, 255, 255]);
    }
    let info = probe_media(&pic).unwrap();
    assert_eq!(info.image_compression.as_deref(), Some("packbits"));
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));

    // Installed Clip region restricts subsequent raster blits.
    let mut ops = Vec::new();
    be16(&mut ops, 0x0001);
    ops.extend_from_slice(&rect_region(r(0, 0, 1, 2)));
    ops.extend_from_slice(&bits_op(
        0x0090,
        2,
        bounds,
        bounds,
        bounds,
        None,
        &[vec![0xFF, 0x00]],
    ));
    let frame = decode_pict(&v2_picture(bounds, &ops)).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 1, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 2, 0), [255, 255, 255, 255]);
    assert_eq!(pixel(&frame, 3, 0), [255, 255, 255, 255]);

    // PackBitsRgn with a non-rectangular inversion mask selecting column 0.
    let region = inversion_region(bounds, &[0, 0, 1, 0x7FFF, 0x7FFF]);
    let op = bits_op(0x0099, 2, bounds, bounds, bounds, Some(&region), &[vec![0xF0, 0x00]]);
    let frame = decode_pict(&v2_picture(bounds, &op)).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 255]);
    for x in 1..4 {
        assert_eq!(pixel(&frame, x, 0), [255, 255, 255, 255]);
    }

    // srcRect crops the bounds surface; dstRect places it relative to picFrame.
    let frame_rect = r(10, 20, 11, 24);
    let op = bits_op(
        0x0090,
        2,
        r(0, 0, 1, 4),
        r(0, 1, 1, 3),
        r(10, 21, 11, 23),
        None,
        &[vec![0x50, 0x00]],
    );
    let frame = decode_pict(&v2_picture(frame_rect, &op)).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [255, 255, 255, 255]);
    assert_eq!(pixel(&frame, 1, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 2, 0), [255, 255, 255, 255]);
    assert_eq!(pixel(&frame, 3, 0), [255, 255, 255, 255]);

    // dstRect scaling uses nearest-neighbor sampling.
    let op = bits_op(
        0x0090,
        2,
        r(0, 0, 1, 4),
        r(0, 0, 1, 4),
        r(0, 0, 1, 2),
        None,
        &[vec![0xA0, 0x00]],
    );
    let frame = decode_pict(&v2_picture(r(0, 0, 1, 4), &op)).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 1, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 2, 0), [255, 255, 255, 255]);
    assert_eq!(pixel(&frame, 3, 0), [255, 255, 255, 255]);

    // Empty picture records leave a white opaque canvas.
    let frame = decode_pict(&v2_picture(r(0, 0, 2, 2), &[])).unwrap();
    for y in 0..2 {
        for x in 0..2 {
            assert_eq!(pixel(&frame, x, y), [255, 255, 255, 255]);
        }
    }
}

#[test]
fn pict_indexed_pixmaps_value_and_position_tables() {
    // 2-bit indexed PixMap, PackBitsRect, value-keyed ColorTable.
    let bounds = r(0, 0, 2, 4);
    let entries = [
        (2, 0xFFFF, 0x0000, 0x0000),
        (0, 0x0000, 0xFFFF, 0x0000),
        (1, 0x0000, 0x0000, 0xFFFF),
        (3, 0x8080, 0x4040, 0x2020),
    ];
    let rows = [
        vec![0x1B, 0, 0, 0, 0, 0, 0, 0],
        vec![0xE4, 0, 0, 0, 0, 0, 0, 0],
    ];
    let op = indexed_op(0x0098, 8, bounds, 2, 0, &entries, bounds, bounds, &rows);
    let pic = v2_picture(bounds, &op);
    let frame = decode_pict(&pic).unwrap();
    let palette = [
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 0, 0, 255],
        [128, 64, 32, 255],
    ];
    for x in 0..4 {
        assert_eq!(pixel(&frame, x, 0), palette[x as usize]);
        assert_eq!(pixel(&frame, x, 1), palette[3 - x as usize]);
    }
    let info = probe_media(&pic).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(2));
    assert_eq!(info.image_channels, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("indexed"));
    assert_eq!(info.image_compression.as_deref(), Some("packbits"));

    // Position-keyed 1-bit PixMap table (device flag sets position keying).
    let bounds = r(0, 0, 1, 2);
    let entries = [(999, 0xFFFF, 0x0000, 0x0000), (0, 0x0000, 0xFFFF, 0x0000)];
    let rows = [vec![0x80, 0, 0, 0, 0, 0, 0, 0]];
    let op = indexed_op(
        0x0090,
        8,
        bounds,
        1,
        0x8000,
        &entries,
        bounds,
        bounds,
        &rows,
    );
    let pic = v2_picture(bounds, &op);
    let frame = decode_pict(&pic).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(&frame, 1, 0), [255, 0, 0, 255]);
    let info = probe_media(&pic).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(1));
    assert_eq!(info.image_color_type.as_deref(), Some("indexed"));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));

    // Missing value-keyed entries resolve to black.
    let bounds = r(0, 0, 1, 1);
    let entries = [(0, 0xFFFF, 0xFFFF, 0xFFFF)];
    let rows = [vec![0x40, 0, 0, 0, 0, 0, 0, 0]];
    let op = indexed_op(0x0090, 8, bounds, 2, 0, &entries, bounds, bounds, &rows);
    let frame = decode_pict(&v2_picture(bounds, &op)).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 255]);

    // 4-bit and 8-bit indexed PixMaps use MSB-first nibbles/bytes.
    let mut entries16 = Vec::new();
    for index in 0..16u16 {
        entries16.push((
            index,
            (index * 16) << 8,
            (index * 8) << 8,
            (index * 4) << 8,
        ));
    }
    let bounds = r(0, 0, 1, 2);
    let rows4 = [vec![0x1F, 0, 0, 0, 0, 0, 0, 0]];
    let op = indexed_op(
        0x0090,
        8,
        bounds,
        4,
        0x8000,
        &entries16,
        bounds,
        bounds,
        &rows4,
    );
    let frame = decode_pict(&v2_picture(bounds, &op)).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [16, 8, 4, 255]);
    assert_eq!(pixel(&frame, 1, 0), [240, 120, 60, 255]);

    let rows8 = [vec![1, 15, 0, 0, 0, 0, 0, 0]];
    let op = indexed_op(
        0x0090,
        8,
        bounds,
        8,
        0x8000,
        &entries16,
        bounds,
        bounds,
        &rows8,
    );
    let pic = v2_picture(bounds, &op);
    let frame = decode_pict(&pic).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [16, 8, 4, 255]);
    assert_eq!(pixel(&frame, 1, 0), [240, 120, 60, 255]);
    let info = probe_media(&pic).unwrap();
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_color_type.as_deref(), Some("indexed"));
}

#[test]
fn pict_v1_padded_stanza_and_comments() {
    let bounds = r(0, 0, 1, 4);
    let rows = [vec![0xA0, 0x00]];
    let v1_ops = v1_bits_op(0x90, 2, bounds, bounds, bounds, &rows);
    let canonical = v1_picture(bounds, false, &v1_ops);
    let frame = decode_pict(&canonical).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 1, 0), [255, 255, 255, 255]);
    assert_eq!(pixel(&frame, 2, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 3, 0), [255, 255, 255, 255]);
    let info = probe_media(&canonical).unwrap();
    assert_eq!(info.container, ContainerFormat::Pict);
    assert_eq!(info.image_color_type.as_deref(), Some("grayscale"));
    assert_eq!(info.image_compression.as_deref(), Some("raw"));

    let padded = v1_picture(bounds, true, &v1_ops);
    assert_eq!(decode_pict(&padded).unwrap(), frame);
    assert_eq!(probe_media(&padded).unwrap().width, Some(4));

    // Arbitrary 512-byte padding before the record is ignored.
    let v2_ops = bits_op(0x0090, 2, bounds, bounds, bounds, None, &rows);
    let mut arbitrary = v2_picture(bounds, &v2_ops);
    arbitrary[..PAD].fill(0xAB);
    let info = probe_media(&arbitrary).unwrap();
    assert_eq!(info.container, ContainerFormat::Pict);
    assert_eq!(decode_pict(&arbitrary).unwrap().width(), 4);

    // v2 ignores NOPs, comments, Version, and HeaderOp payload mid-stream.
    let mut ops = Vec::new();
    be16(&mut ops, 0x0000);
    be16(&mut ops, 0x00A0);
    be16(&mut ops, 0x1234);
    be16(&mut ops, 0x00A1);
    be16(&mut ops, 0x5678);
    be16(&mut ops, 3);
    ops.extend_from_slice(&[1, 2, 3]);
    ops.push(0); // odd-length comment data word padding
    be16(&mut ops, 0x0011);
    be16(&mut ops, 0x02FF);
    be16(&mut ops, 0x0C00);
    ops.extend_from_slice(&[0u8; 24]);
    ops.extend_from_slice(&bits_op(0x0090, 2, bounds, bounds, bounds, None, &rows));
    let frame = decode_pict(&v2_picture(bounds, &ops)).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 1, 0), [255, 255, 255, 255]);
    assert_eq!(pixel(&frame, 2, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&frame, 3, 0), [255, 255, 255, 255]);

    // HeaderOp version -1 (0xFFFF, plain v2) is accepted alongside -2.
    let mut plain_v2 = v2_header(bounds);
    plain_v2[PAD + 16..PAD + 18].copy_from_slice(&0xFFFFu16.to_be_bytes());
    be16(&mut plain_v2, 0x00FF);
    let frame = decode_pict(&plain_v2).unwrap();
    assert_eq!(pixel(&frame, 0, 0), [255, 255, 255, 255]);

    // Unsupported v1 opcode (Line 0x20).
    let bad_v1 = v1_picture(bounds, false, &[0x20]);
    assert!(matches!(decode_pict(&bad_v1), Err(CodecError::Unsupported(_))));
}

#[test]
fn pict_rejects_malformed_unsupported_and_limits() {
    assert_eq!(MAX_PICT_DIMENSION, 16_384);
    assert_eq!(MAX_PICT_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_PICT_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_PICT_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_PICT_WORKING_BYTES, 256 * 1024 * 1024);

    let bounds = r(0, 0, 1, 4);
    let rows = [vec![0xA0, 0x00]];
    let valid_op = bits_op(0x0090, 2, bounds, bounds, bounds, None, &rows);
    let valid = v2_picture(bounds, &valid_op);
    assert!(decode_pict(&valid).is_ok());

    // Empty, truncated, and missing-record streams.
    assert!(matches!(decode_pict(&[]), Err(CodecError::Decode(_))));
    assert!(matches!(decode_pict(b"PICT"), Err(CodecError::Decode(_))));
    assert!(probe_media(&[]).is_err());
    assert!(matches!(decode_pict(&valid[..PAD]), Err(CodecError::Decode(_))));
    assert!(matches!(decode_pict(&valid[..520]), Err(CodecError::Decode(_))));
    assert!(matches!(decode_pict(&valid[..530]), Err(CodecError::Decode(_))));
    let mut missing_end = valid.clone();
    missing_end.truncate(valid.len() - 2);
    assert!(matches!(decode_pict(&missing_end), Err(CodecError::Decode(_))));
    let mut trailing = valid.clone();
    trailing.extend_from_slice(&[0x00, 0x00]);
    assert!(matches!(decode_pict(&trailing), Err(CodecError::Decode(_))));

    // Frame validation and limits.
    for frame in [r(-1, 0, 1, 2), r(0, 0, 0, 2), r(0, 0, 1, 0)] {
        let bad = v2_picture(frame, &[]);
        assert!(matches!(decode_pict(&bad), Err(CodecError::Decode(_))));
    }
    let too_wide = v2_picture(r(0, 0, 1, 16385), &[]);
    assert!(matches!(decode_pict(&too_wide), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&too_wide), Err(CodecError::Unsupported(_))));
    let too_many = v2_picture(r(0, 0, 4097, 16384), &[]);
    assert!(matches!(decode_pict(&too_many), Err(CodecError::Unsupported(_))));
    assert!(matches!(probe_media(&too_many), Err(CodecError::Unsupported(_))));

    // Invalid HeaderOp payload version word.
    let mut bad_version = valid.clone();
    bad_version[PAD + 16..PAD + 18].copy_from_slice(&0x1234u16.to_be_bytes());
    assert!(matches!(decode_pict(&bad_version), Err(CodecError::Decode(_))));

    // rowBytes reserved bit and insufficient width capacity.
    let reserved = bits_op(
        0x0090,
        0x4002,
        bounds,
        bounds,
        bounds,
        None,
        &[vec![0xA0, 0x00]],
    );
    assert!(matches!(
        decode_pict(&v2_picture(bounds, &reserved)),
        Err(CodecError::Decode(_))
    ));
    let tiny_row = bits_op(
        0x0090,
        1,
        r(0, 0, 1, 16),
        r(0, 0, 1, 16),
        r(0, 0, 1, 16),
        None,
        &[vec![0x00]],
    );
    assert!(matches!(
        decode_pict(&v2_picture(r(0, 0, 1, 16), &tiny_row)),
        Err(CodecError::Decode(_))
    ));

    // PackBits row errors: truncated, raw overrun, literal truncation, trailing.
    let packbits_picture = |row_data: &[u8]| {
        let b = r(0, 0, 1, 8);
        let mut op = Vec::new();
        be16(&mut op, 0x0098);
        be16(&mut op, 8);
        push_rect(&mut op, b);
        push_rect(&mut op, b);
        push_rect(&mut op, b);
        be16(&mut op, 0);
        op.extend_from_slice(row_data);
        v2_picture(b, &op)
    };
    assert!(matches!(
        decode_pict(&packbits_picture(&[2, 0x01])),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_pict(&packbits_picture(&[2, 0x0F, 0x00])),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_pict(&packbits_picture(&[3, 2, 0xAA, 0xBB])),
        Err(CodecError::Decode(_))
    ));
    assert!(matches!(
        decode_pict(&packbits_picture(&[10, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0])),
        Err(CodecError::Decode(_))
    ));

    // Region validation.
    let bad_size = [0x00, 0x09, 0, 0, 0, 0, 0, 1, 0, 4];
    let op = bits_op(
        0x0091,
        2,
        bounds,
        bounds,
        bounds,
        Some(&bad_size),
        &[vec![0xA0, 0x00]],
    );
    assert!(matches!(
        decode_pict(&v2_picture(bounds, &op)),
        Err(CodecError::Decode(_))
    ));
    let mut odd_region = Vec::new();
    be16(&mut odd_region, 11);
    push_rect(&mut odd_region, bounds);
    odd_region.push(0);
    let op = bits_op(
        0x0091,
        2,
        bounds,
        bounds,
        bounds,
        Some(&odd_region),
        &[vec![0xA0, 0x00]],
    );
    assert!(matches!(
        decode_pict(&v2_picture(bounds, &op)),
        Err(CodecError::Decode(_))
    ));
    let region_cases: [&[i16]; 2] = [&[0], &[0x7FFF, 0]];
    for tokens in region_cases {
        let region = inversion_region(bounds, tokens);
        let op = bits_op(
            0x0091,
            2,
            bounds,
            bounds,
            bounds,
            Some(&region),
            &[vec![0xA0, 0x00]],
        );
        assert!(matches!(
            decode_pict(&v2_picture(bounds, &op)),
            Err(CodecError::Decode(_))
        ));
    }
    let huge_region = rect_region(r(0, 0, 1, 16385));
    let mut clip_ops = Vec::new();
    be16(&mut clip_ops, 0x0001);
    clip_ops.extend_from_slice(&huge_region);
    assert!(matches!(
        decode_pict(&v2_picture(bounds, &clip_ops)),
        Err(CodecError::Unsupported(_))
    ));

    // Unsupported v2 opcodes: QuickTime, text/font, and unknown QuickDraw.
    for opcode in [0x8200u16, 0x8201, 0x001C, 0x00B0] {
        let mut ops = Vec::new();
        be16(&mut ops, opcode);
        assert!(
            matches!(decode_pict(&v2_picture(bounds, &ops)), Err(CodecError::Unsupported(_))),
            "opcode 0x{opcode:04X}"
        );
    }

    // DirectBits unsupported layouts and rowBytes errors.
    let two = r(0, 0, 1, 2);
    let mut op = DirectOp::new(4, two, 1, 16, 3, 5, &[]);
    op.pixel_type = 0;
    assert!(matches!(
        decode_pict(&v2_picture(two, &op.build())),
        Err(CodecError::Unsupported(_))
    ));
    let op = DirectOp::new(8, two, 5, 32, 3, 8, &[]).build();
    assert!(matches!(
        decode_pict(&v2_picture(two, &op)),
        Err(CodecError::Unsupported(_))
    ));
    let op = DirectOp::new(4, two, 1, 16, 4, 5, &[]).build();
    assert!(matches!(
        decode_pict(&v2_picture(two, &op)),
        Err(CodecError::Unsupported(_))
    ));
    let mut op = DirectOp::new(8, two, 1, 32, 3, 8, &[0u8; 8]).build();
    op[6..8].copy_from_slice(&8u16.to_be_bytes());
    assert!(matches!(
        decode_pict(&v2_picture(two, &op)),
        Err(CodecError::Decode(_))
    ));
    let op = DirectOp::new(4, two, 2, 32, 3, 8, &[]).build();
    assert!(matches!(
        decode_pict(&v2_picture(two, &op)),
        Err(CodecError::Decode(_))
    ));
    let four = r(0, 0, 1, 4);
    let op = DirectOp::new(8, four, 4, 32, 3, 8, &[]).build();
    assert!(matches!(
        decode_pict(&v2_picture(four, &op)),
        Err(CodecError::Decode(_))
    ));

    // Indexed PixMap unsupported pixel size and invalid ColorTable size.
    let one = r(0, 0, 1, 1);
    let op = indexed_op(
        0x0090,
        8,
        two,
        16,
        0,
        &[(0, 0, 0, 0)],
        two,
        two,
        &[vec![0; 8]],
    );
    assert!(matches!(
        decode_pict(&v2_picture(two, &op)),
        Err(CodecError::Unsupported(_))
    ));
    let mut op = indexed_op(
        0x0090,
        8,
        one,
        2,
        0,
        &[(0, 0, 0, 0)],
        one,
        one,
        &[vec![0; 8]],
    );
    op[54..56].copy_from_slice(&256u16.to_be_bytes());
    assert!(matches!(
        decode_pict(&v2_picture(one, &op)),
        Err(CodecError::Decode(_))
    ));

    // Encoder limits: 14-bit rowBytes caps width at 4095.
    let wide = Frame::new(4096, 1, vec![255u8; 4096 * 4]).unwrap();
    assert!(matches!(encode_pict(&wide), Err(CodecError::Unsupported(_))));
}
