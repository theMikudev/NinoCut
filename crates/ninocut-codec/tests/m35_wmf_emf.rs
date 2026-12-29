//! M35 codec coverage: EMF (.emf) and WMF (.wmf) strict header/record
//! validation, DIB layouts and palettes, raster-record compositing/clipping
//! onto opaque white, alpha blending, typed unsupported errors, deterministic
//! encode roundtrips, probe metadata, and limits.

use ninocut_codec::{
    CodecError, ContainerFormat, Frame, MAX_EMF_COMPOSITE_PIXELS, MAX_EMF_DIMENSION,
    MAX_EMF_INPUT_BYTES, MAX_EMF_OUTPUT_BYTES, MAX_EMF_PIXELS, MAX_EMF_WORKING_BYTES,
    MAX_WMF_COMPOSITE_PIXELS, MAX_WMF_DIMENSION, MAX_WMF_INPUT_BYTES, MAX_WMF_OUTPUT_BYTES,
    MAX_WMF_PIXELS, MAX_WMF_WORKING_BYTES, decode_emf, decode_wmf, encode_emf, encode_wmf,
    probe_media, probe_media_path, probe_path,
};

const SRCCOPY: u32 = 0x00CC_0020;
const IDENTITY: [u32; 6] = [0x3F80_0000, 0, 0, 0x3F80_0000, 0, 0];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const YELLOW: [u8; 3] = [255, 255, 0];
const CYAN: [u8; 3] = [0, 255, 255];
const MAGENTA: [u8; 3] = [255, 0, 255];

fn put_u16_at(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}
fn put_u32_at(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
fn put_i16_at(bytes: &mut [u8], offset: usize, value: i16) {
    put_u16_at(bytes, offset, value as u16);
}
fn put_i32_at(bytes: &mut [u8], offset: usize, value: i32) {
    put_u32_at(bytes, offset, value as u32);
}
fn get_u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}
fn get_u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
fn get_i16_at(bytes: &[u8], offset: usize) -> i16 {
    get_u16_at(bytes, offset) as i16
}
fn get_i32_at(bytes: &[u8], offset: usize) -> i32 {
    get_u32_at(bytes, offset) as i32
}

fn rgba(rgb: [u8; 3]) -> [u8; 4] {
    [rgb[0], rgb[1], rgb[2], 255]
}
fn assert_pixel(frame: &Frame, x: u32, y: u32, expected: [u8; 4]) {
    let offset = ((y * frame.width() + x) * 4) as usize;
    assert_eq!(
        &frame.rgba()[offset..offset + 4],
        &expected,
        "pixel ({x}, {y})"
    );
}
fn assert_rgb_pixel(frame: &Frame, x: u32, y: u32, expected: [u8; 3]) {
    assert_pixel(frame, x, y, rgba(expected));
}
fn blank_canvas(width: u32, height: u32) -> Vec<u8> {
    vec![255u8; (width * height * 4) as usize]
}
fn paint(canvas: &mut [u8], width: u32, x: u32, y: u32, color: [u8; 4]) {
    let offset = ((y * width + x) * 4) as usize;
    canvas[offset..offset + 4].copy_from_slice(&color);
}
fn rgba_pattern(width: u32, height: u32, vary_alpha: bool) -> Frame {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for index in 0..width * height {
        let alpha = if vary_alpha {
            (index * 13 % 256) as u8
        } else {
            255
        };
        pixels.extend_from_slice(&[
            (index * 29 % 256) as u8,
            (index * 53 + 7) as u8,
            (index * 97 + 19) as u8,
            alpha,
        ]);
    }
    Frame::new(width, height, pixels).unwrap()
}
fn opaque_copy(frame: &Frame) -> Frame {
    let mut pixels = frame.rgba().to_vec();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    Frame::new(frame.width(), frame.height(), pixels).unwrap()
}
fn expect_decode(result: Result<Frame, CodecError>, needle: &str) {
    match result {
        Err(CodecError::Decode(message)) => assert!(
            message.to_ascii_lowercase().contains(&needle.to_ascii_lowercase()),
            "decode error {message:?} did not contain {needle:?}"
        ),
        other => panic!("expected Decode error containing {needle:?}, got {other:?}"),
    }
}
fn expect_unsupported(result: Result<Frame, CodecError>, needle: &str) {
    match result {
        Err(CodecError::Unsupported(message)) => assert!(
            message.to_ascii_lowercase().contains(&needle.to_ascii_lowercase()),
            "unsupported error {message:?} did not contain {needle:?}"
        ),
        other => panic!("expected Unsupported error containing {needle:?}, got {other:?}"),
    }
}
fn expect_probe_decode(result: Result<ninocut_codec::MediaInfo, CodecError>, needle: &str) {
    match result {
        Err(CodecError::Decode(message)) => assert!(
            message.to_ascii_lowercase().contains(&needle.to_ascii_lowercase()),
            "decode error {message:?} did not contain {needle:?}"
        ),
        other => panic!("expected Decode error containing {needle:?}, got {other:?}"),
    }
}
fn expect_probe_unsupported(result: Result<ninocut_codec::MediaInfo, CodecError>, needle: &str) {
    match result {
        Err(CodecError::Unsupported(message)) => assert!(
            message.to_ascii_lowercase().contains(&needle.to_ascii_lowercase()),
            "unsupported error {message:?} did not contain {needle:?}"
        ),
        other => panic!("expected Unsupported error containing {needle:?}, got {other:?}"),
    }
}
fn scale_mask(raw: u32, mask: u32) -> u8 {
    let shift = mask.trailing_zeros();
    let max = mask >> shift;
    let value = (raw & mask) >> shift;
    ((u64::from(value) * 255 + u64::from(max) / 2) / u64::from(max)) as u8
}
fn blend_channel(source: u8, destination: u8, alpha: u8) -> u8 {
    let blended = u32::from(source) * u32::from(alpha)
        + u32::from(destination) * (255 - u32::from(alpha))
        + 127;
    (blended / 255) as u8
}

#[derive(Clone)]
struct Dib {
    header: Vec<u8>,
    bits: Vec<u8>,
}
impl Dib {
    fn packed(&self) -> Vec<u8> {
        let mut packed = self.header.clone();
        packed.extend_from_slice(&self.bits);
        packed
    }
}

fn info_header_40(
    width: i32,
    height: i32,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    clr_used: u32,
) -> Vec<u8> {
    let mut header = vec![0u8; 40];
    put_u32_at(&mut header, 0, 40);
    put_i32_at(&mut header, 4, width);
    put_i32_at(&mut header, 8, height);
    put_u16_at(&mut header, 12, 1);
    put_u16_at(&mut header, 14, bit_count);
    put_u32_at(&mut header, 16, compression);
    put_u32_at(&mut header, 20, size_image);
    put_u32_at(&mut header, 32, clr_used);
    header
}

fn dib_32_bgra(width: u32, height: u32, top_down: bool, pixels: &[[u8; 4]]) -> Dib {
    let w = width as usize;
    let h = height as usize;
    assert_eq!(pixels.len(), w * h);
    let mut bits = vec![0u8; w * h * 4];
    for y in 0..h {
        let dst_row = if top_down { y } else { h - 1 - y };
        for x in 0..w {
            let pixel = pixels[y * w + x];
            let offset = (dst_row * w + x) * 4;
            bits[offset] = pixel[2];
            bits[offset + 1] = pixel[1];
            bits[offset + 2] = pixel[0];
            bits[offset + 3] = pixel[3];
        }
    }
    let header_height = if top_down {
        -(height as i32)
    } else {
        height as i32
    };
    let header = info_header_40(
        width as i32,
        header_height,
        32,
        0,
        (w * h * 4) as u32,
        0,
    );
    Dib { header, bits }
}

fn dib_24_bgr(width: u32, height: u32, pixels: &[[u8; 3]]) -> Dib {
    let w = width as usize;
    let h = height as usize;
    assert_eq!(pixels.len(), w * h);
    let stride = ((w * 3 + 3) / 4) * 4;
    let mut bits = vec![0u8; stride * h];
    for y in 0..h {
        let dst_row = h - 1 - y;
        for x in 0..w {
            let pixel = pixels[y * w + x];
            let offset = dst_row * stride + x * 3;
            bits[offset] = pixel[2];
            bits[offset + 1] = pixel[1];
            bits[offset + 2] = pixel[0];
        }
    }
    let header = info_header_40(width as i32, height as i32, 24, 0, (stride * h) as u32, 0);
    Dib { header, bits }
}

fn dib_8_indexed(width: u32, height: u32, palette: &[[u8; 3]], indices: &[u8]) -> Dib {
    let w = width as usize;
    let h = height as usize;
    assert_eq!(indices.len(), w * h);
    let stride = ((w + 3) / 4) * 4;
    let mut bits = vec![0u8; stride * h];
    for y in 0..h {
        let dst_row = h - 1 - y;
        for x in 0..w {
            bits[dst_row * stride + x] = indices[y * w + x];
        }
    }
    let mut header = info_header_40(
        width as i32,
        height as i32,
        8,
        0,
        (stride * h) as u32,
        palette.len() as u32,
    );
    for color in palette {
        header.extend_from_slice(&[color[2], color[1], color[0], 0]);
    }
    Dib { header, bits }
}

fn dib_1bpp(width: u32, height: u32, palette: &[[u8; 3]], indices: &[u8]) -> Dib {
    let w = width as usize;
    let h = height as usize;
    assert_eq!(indices.len(), w * h);
    let stride = ((w + 31) / 32) * 4;
    let mut bits = vec![0u8; stride * h];
    for y in 0..h {
        let dst_row = h - 1 - y;
        for x in 0..w {
            if indices[y * w + x] != 0 {
                bits[dst_row * stride + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    let mut header = info_header_40(
        width as i32,
        height as i32,
        1,
        0,
        (stride * h) as u32,
        palette.len() as u32,
    );
    for color in palette {
        header.extend_from_slice(&[color[2], color[1], color[0], 0]);
    }
    Dib { header, bits }
}

fn dib_core_4bpp(width: u32, height: u32, palette: &[[u8; 3]], indices: &[u8]) -> Dib {
    let w = width as usize;
    let h = height as usize;
    assert_eq!(palette.len(), 16);
    assert_eq!(indices.len(), w * h);
    let mut header = vec![0u8; 12];
    put_u32_at(&mut header, 0, 12);
    put_u16_at(&mut header, 4, width as u16);
    put_u16_at(&mut header, 6, height as u16);
    put_u16_at(&mut header, 8, 1);
    put_u16_at(&mut header, 10, 4);
    for color in palette {
        header.extend_from_slice(&[color[2], color[1], color[0]]);
    }
    let stride = ((w * 4 + 31) / 32) * 4;
    let mut bits = vec![0u8; stride * h];
    for y in 0..h {
        let dst_row = h - 1 - y;
        for x in 0..w {
            let index = indices[y * w + x] & 0x0F;
            let byte = dst_row * stride + x / 2;
            if x % 2 == 0 {
                bits[byte] |= index << 4;
            } else {
                bits[byte] |= index;
            }
        }
    }
    Dib { header, bits }
}

fn dib_16_555(width: u32, height: u32, pixels: &[u16]) -> Dib {
    let w = width as usize;
    let h = height as usize;
    assert_eq!(pixels.len(), w * h);
    let stride = ((w * 2 + 3) / 4) * 4;
    let mut bits = vec![0u8; stride * h];
    for y in 0..h {
        let dst_row = h - 1 - y;
        for x in 0..w {
            let offset = dst_row * stride + x * 2;
            bits[offset..offset + 2].copy_from_slice(&pixels[y * w + x].to_le_bytes());
        }
    }
    let header = info_header_40(width as i32, height as i32, 16, 0, (stride * h) as u32, 0);
    Dib { header, bits }
}

fn dib_bitfields_16_565(width: u32, height: u32, pixels: &[u16]) -> Dib {
    let w = width as usize;
    let h = height as usize;
    assert_eq!(pixels.len(), w * h);
    let stride = ((w * 2 + 3) / 4) * 4;
    let mut bits = vec![0u8; stride * h];
    for y in 0..h {
        let dst_row = h - 1 - y;
        for x in 0..w {
            let offset = dst_row * stride + x * 2;
            bits[offset..offset + 2].copy_from_slice(&pixels[y * w + x].to_le_bytes());
        }
    }
    let mut header = info_header_40(width as i32, height as i32, 16, 3, (stride * h) as u32, 0);
    for mask in [0xF800u32, 0x07E0, 0x001F] {
        header.extend_from_slice(&mask.to_le_bytes());
    }
    Dib { header, bits }
}

fn dib_bitfields_32_v3(width: u32, height: u32, pixels: &[u32]) -> Dib {
    let w = width as usize;
    let h = height as usize;
    assert_eq!(pixels.len(), w * h);
    let mut header = vec![0u8; 56];
    put_u32_at(&mut header, 0, 56);
    put_i32_at(&mut header, 4, width as i32);
    put_i32_at(&mut header, 8, height as i32);
    put_u16_at(&mut header, 12, 1);
    put_u16_at(&mut header, 14, 32);
    put_u32_at(&mut header, 16, 3);
    put_u32_at(&mut header, 20, (w * h * 4) as u32);
    put_u32_at(&mut header, 40, 0x00FF_0000);
    put_u32_at(&mut header, 44, 0x0000_FF00);
    put_u32_at(&mut header, 48, 0x0000_00FF);
    put_u32_at(&mut header, 52, 0xFF00_0000);
    let mut bits = vec![0u8; w * h * 4];
    for y in 0..h {
        let dst_row = h - 1 - y;
        for x in 0..w {
            let offset = (dst_row * w + x) * 4;
            bits[offset..offset + 4].copy_from_slice(&pixels[y * w + x].to_le_bytes());
        }
    }
    Dib { header, bits }
}

fn emf_record(record_type: u32, size: usize) -> Vec<u8> {
    let mut record = vec![0u8; size];
    put_u32_at(&mut record, 0, record_type);
    put_u32_at(&mut record, 4, size as u32);
    record
}

fn emf_eof_record() -> Vec<u8> {
    let mut record = vec![0u8; 20];
    put_u32_at(&mut record, 0, 14);
    put_u32_at(&mut record, 4, 20);
    put_u32_at(&mut record, 8, 0);
    put_u32_at(&mut record, 12, 16);
    put_u32_at(&mut record, 16, 20);
    record
}

fn emf_eof_palette_record(entry: [u8; 4]) -> Vec<u8> {
    let mut record = vec![0u8; 24];
    put_u32_at(&mut record, 0, 14);
    put_u32_at(&mut record, 4, 24);
    put_u32_at(&mut record, 8, 1);
    put_u32_at(&mut record, 12, 16);
    record[16..20].copy_from_slice(&entry);
    put_u32_at(&mut record, 20, 24);
    record
}

fn emf_header_record(
    record_size: usize,
    n_bytes: u32,
    n_records: u32,
    bounds: (i32, i32, i32, i32),
    frame: (i32, i32, i32, i32),
    desc: Option<&[u8]>,
    pf: Option<&[u8]>,
) -> Vec<u8> {
    let mut header = vec![0u8; record_size];
    put_u32_at(&mut header, 0, 1);
    put_u32_at(&mut header, 4, record_size as u32);
    put_i32_at(&mut header, 8, bounds.0);
    put_i32_at(&mut header, 12, bounds.1);
    put_i32_at(&mut header, 16, bounds.2);
    put_i32_at(&mut header, 20, bounds.3);
    put_i32_at(&mut header, 24, frame.0);
    put_i32_at(&mut header, 28, frame.1);
    put_i32_at(&mut header, 32, frame.2);
    put_i32_at(&mut header, 36, frame.3);
    put_u32_at(&mut header, 40, 0x464D_4520);
    put_u32_at(&mut header, 44, 0x0001_0000);
    put_u32_at(&mut header, 48, n_bytes);
    put_u32_at(&mut header, 52, n_records);
    put_u16_at(&mut header, 56, 0);
    put_u16_at(&mut header, 58, 0);
    put_u32_at(&mut header, 60, 0);
    put_u32_at(&mut header, 64, 0);
    put_u32_at(&mut header, 68, 0);
    let width = bounds.2 - bounds.0;
    let height = bounds.3 - bounds.1;
    put_i32_at(&mut header, 72, width);
    put_i32_at(&mut header, 76, height);
    put_i32_at(&mut header, 80, (width * 127 + 240) / 480);
    put_i32_at(&mut header, 84, (height * 127 + 240) / 480);
    let base = if record_size >= 108 {
        108
    } else if record_size >= 100 {
        100
    } else {
        88
    };
    let desc_len = desc.map(|bytes| bytes.len()).unwrap_or(0);
    let pf_len = pf.map(|bytes| bytes.len()).unwrap_or(0);
    if pf.is_some() {
        assert!(record_size >= 100);
    }
    assert!(record_size >= base + desc_len + pf_len);
    if let Some(bytes) = desc {
        header[base..base + bytes.len()].copy_from_slice(bytes);
        put_u32_at(&mut header, 60, (bytes.len() / 2) as u32);
        put_u32_at(&mut header, 64, base as u32);
    }
    if let Some(bytes) = pf {
        let offset = base + desc_len;
        header[offset..offset + bytes.len()].copy_from_slice(bytes);
        put_u32_at(&mut header, 88, bytes.len() as u32);
        put_u32_at(&mut header, 92, offset as u32);
    }
    if record_size >= 108 {
        put_i32_at(&mut header, 100, (width * 3175 + 6) / 12);
        put_i32_at(&mut header, 104, (height * 3175 + 6) / 12);
    }
    header
}

fn emf_build(
    header_record_size: usize,
    bounds: (i32, i32, i32, i32),
    frame: (i32, i32, i32, i32),
    desc: Option<&[u8]>,
    pf: Option<&[u8]>,
    body: &[u8],
    record_count: u32,
    n_bytes_override: Option<u32>,
) -> Vec<u8> {
    let total = header_record_size + body.len();
    let header = emf_header_record(
        header_record_size,
        n_bytes_override.unwrap_or(total as u32),
        record_count,
        bounds,
        frame,
        desc,
        pf,
    );
    let mut file = header;
    file.extend_from_slice(body);
    file
}

fn emf_valid(
    bounds: (i32, i32, i32, i32),
    frame: (i32, i32, i32, i32),
    records: &[Vec<u8>],
) -> Vec<u8> {
    let mut body = Vec::new();
    for record in records {
        body.extend_from_slice(record);
    }
    body.extend_from_slice(&emf_eof_record());
    emf_build(
        108,
        bounds,
        frame,
        None,
        None,
        &body,
        1 + records.len() as u32 + 1,
        None,
    )
}

fn emf_body(records: &[Vec<u8>]) -> Vec<u8> {
    let mut body = Vec::new();
    for record in records {
        body.extend_from_slice(record);
    }
    body
}

fn emf_append_dib(record: &mut Vec<u8>, dib: &Dib) -> (u32, u32, u32, u32) {
    let bmi_offset = record.len() as u32;
    let cb_bmi = dib.header.len() as u32;
    record.extend_from_slice(&dib.header);
    let bits_offset = record.len() as u32;
    let cb_bits = dib.bits.len() as u32;
    record.extend_from_slice(&dib.bits);
    while record.len() % 4 != 0 {
        record.push(0);
    }
    let record_len = record.len() as u32;
    put_u32_at(record, 4, record_len);
    (bmi_offset, cb_bmi, bits_offset, cb_bits)
}

fn emf_stretchdibits_record(
    x_dest: i32,
    y_dest: i32,
    cx_dest: i32,
    cy_dest: i32,
    x_src: i32,
    y_src: i32,
    cx_src: i32,
    cy_src: i32,
    dib: &Dib,
    usage: u32,
    rop: u32,
) -> Vec<u8> {
    let mut record = vec![0u8; 80];
    put_u32_at(&mut record, 0, 81);
    put_i32_at(&mut record, 24, x_dest);
    put_i32_at(&mut record, 28, y_dest);
    put_i32_at(&mut record, 32, x_src);
    put_i32_at(&mut record, 36, y_src);
    put_i32_at(&mut record, 40, cx_src);
    put_i32_at(&mut record, 44, cy_src);
    put_u32_at(&mut record, 64, usage);
    put_u32_at(&mut record, 68, rop);
    put_i32_at(&mut record, 72, cx_dest);
    put_i32_at(&mut record, 76, cy_dest);
    let (bmi_offset, cb_bmi, bits_offset, cb_bits) = emf_append_dib(&mut record, dib);
    put_u32_at(&mut record, 48, bmi_offset);
    put_u32_at(&mut record, 52, cb_bmi);
    put_u32_at(&mut record, 56, bits_offset);
    put_u32_at(&mut record, 60, cb_bits);
    record
}

fn emf_bitblt_record(
    x_dest: i32,
    y_dest: i32,
    cx_dest: i32,
    cy_dest: i32,
    x_src: i32,
    y_src: i32,
    dib: &Dib,
    usage: u32,
    rop: u32,
    transform: [u32; 6],
) -> Vec<u8> {
    let mut record = vec![0u8; 100];
    put_u32_at(&mut record, 0, 76);
    put_i32_at(&mut record, 24, x_dest);
    put_i32_at(&mut record, 28, y_dest);
    put_i32_at(&mut record, 32, cx_dest);
    put_i32_at(&mut record, 36, cy_dest);
    put_u32_at(&mut record, 40, rop);
    put_i32_at(&mut record, 44, x_src);
    put_i32_at(&mut record, 48, y_src);
    for (index, value) in transform.iter().enumerate() {
        put_u32_at(&mut record, 52 + index * 4, *value);
    }
    put_u32_at(&mut record, 80, usage);
    let (bmi_offset, cb_bmi, bits_offset, cb_bits) = emf_append_dib(&mut record, dib);
    put_u32_at(&mut record, 84, bmi_offset);
    put_u32_at(&mut record, 88, cb_bmi);
    put_u32_at(&mut record, 92, bits_offset);
    put_u32_at(&mut record, 96, cb_bits);
    record
}

fn emf_stretchblt_record(
    x_dest: i32,
    y_dest: i32,
    cx_dest: i32,
    cy_dest: i32,
    x_src: i32,
    y_src: i32,
    cx_src: i32,
    cy_src: i32,
    dib: &Dib,
    usage: u32,
    rop: u32,
    transform: [u32; 6],
) -> Vec<u8> {
    let mut record = vec![0u8; 108];
    put_u32_at(&mut record, 0, 77);
    put_i32_at(&mut record, 24, x_dest);
    put_i32_at(&mut record, 28, y_dest);
    put_i32_at(&mut record, 32, cx_dest);
    put_i32_at(&mut record, 36, cy_dest);
    put_u32_at(&mut record, 40, rop);
    put_i32_at(&mut record, 44, x_src);
    put_i32_at(&mut record, 48, y_src);
    for (index, value) in transform.iter().enumerate() {
        put_u32_at(&mut record, 52 + index * 4, *value);
    }
    put_u32_at(&mut record, 80, usage);
    put_i32_at(&mut record, 100, cx_src);
    put_i32_at(&mut record, 104, cy_src);
    let (bmi_offset, cb_bmi, bits_offset, cb_bits) = emf_append_dib(&mut record, dib);
    put_u32_at(&mut record, 84, bmi_offset);
    put_u32_at(&mut record, 88, cb_bmi);
    put_u32_at(&mut record, 92, bits_offset);
    put_u32_at(&mut record, 96, cb_bits);
    record
}

fn emf_alphablend_record(
    x_dest: i32,
    y_dest: i32,
    cx_dest: i32,
    cy_dest: i32,
    x_src: i32,
    y_src: i32,
    cx_src: i32,
    cy_src: i32,
    dib: &Dib,
    usage: u32,
    blend: [u8; 4],
    transform: [u32; 6],
) -> Vec<u8> {
    let mut record = vec![0u8; 108];
    put_u32_at(&mut record, 0, 114);
    put_i32_at(&mut record, 24, x_dest);
    put_i32_at(&mut record, 28, y_dest);
    put_i32_at(&mut record, 32, cx_dest);
    put_i32_at(&mut record, 36, cy_dest);
    record[40..44].copy_from_slice(&blend);
    put_i32_at(&mut record, 44, x_src);
    put_i32_at(&mut record, 48, y_src);
    for (index, value) in transform.iter().enumerate() {
        put_u32_at(&mut record, 52 + index * 4, *value);
    }
    put_u32_at(&mut record, 80, usage);
    put_i32_at(&mut record, 100, cx_src);
    put_i32_at(&mut record, 104, cy_src);
    let (bmi_offset, cb_bmi, bits_offset, cb_bits) = emf_append_dib(&mut record, dib);
    put_u32_at(&mut record, 84, bmi_offset);
    put_u32_at(&mut record, 88, cb_bmi);
    put_u32_at(&mut record, 92, bits_offset);
    put_u32_at(&mut record, 96, cb_bits);
    record
}

fn emf_setdibitstodevice_record(
    x_dest: i32,
    y_dest: i32,
    x_src: i32,
    y_src: i32,
    cx_src: i32,
    cy_src: i32,
    dib: &Dib,
    usage: u32,
    start_scan: u32,
    c_scans: u32,
) -> Vec<u8> {
    let mut record = vec![0u8; 76];
    put_u32_at(&mut record, 0, 80);
    put_i32_at(&mut record, 24, x_dest);
    put_i32_at(&mut record, 28, y_dest);
    put_i32_at(&mut record, 32, x_src);
    put_i32_at(&mut record, 36, y_src);
    put_i32_at(&mut record, 40, cx_src);
    put_i32_at(&mut record, 44, cy_src);
    put_u32_at(&mut record, 64, usage);
    put_u32_at(&mut record, 68, start_scan);
    put_u32_at(&mut record, 72, c_scans);
    let (bmi_offset, cb_bmi, bits_offset, cb_bits) = emf_append_dib(&mut record, dib);
    put_u32_at(&mut record, 48, bmi_offset);
    put_u32_at(&mut record, 52, cb_bmi);
    put_u32_at(&mut record, 56, bits_offset);
    put_u32_at(&mut record, 60, cb_bits);
    record
}

fn wmf_eof_bytes() -> Vec<u8> {
    let mut eof = vec![0u8; 6];
    put_u32_at(&mut eof, 0, 3);
    put_u16_at(&mut eof, 4, 0);
    eof
}

fn fix_placeable_checksum(placeable: &mut [u8]) {
    let mut checksum = 0u16;
    for index in 0..10 {
        checksum ^= get_u16_at(placeable, index * 2);
    }
    put_u16_at(placeable, 20, checksum);
}

fn wmf_placeable(left: i16, top: i16, right: i16, bottom: i16) -> Vec<u8> {
    let mut placeable = vec![0u8; 22];
    put_u32_at(&mut placeable, 0, 0x9AC6_CDD7);
    put_u16_at(&mut placeable, 4, 0);
    put_i16_at(&mut placeable, 6, left);
    put_i16_at(&mut placeable, 8, top);
    put_i16_at(&mut placeable, 10, right);
    put_i16_at(&mut placeable, 12, bottom);
    put_u16_at(&mut placeable, 14, 1440);
    put_u32_at(&mut placeable, 16, 0);
    fix_placeable_checksum(&mut placeable);
    placeable
}

fn wmf_raw(
    placeable: Option<Vec<u8>>,
    mt_type: u16,
    version: u16,
    region: &[u8],
    max_record_override: Option<u32>,
    declared_words_delta: i64,
) -> Vec<u8> {
    assert!(region.len() % 2 == 0);
    let total_words = 9u32 + (region.len() / 2) as u32;
    let declared = (i64::from(total_words) + declared_words_delta) as u32;
    let max_record = max_record_override.unwrap_or_else(|| ((region.len() / 2) as u32).max(3));
    let mut header = vec![0u8; 18];
    put_u16_at(&mut header, 0, mt_type);
    put_u16_at(&mut header, 2, 9);
    put_u16_at(&mut header, 4, version);
    put_u16_at(&mut header, 6, (declared & 0xFFFF) as u16);
    put_u16_at(&mut header, 8, (declared >> 16) as u16);
    put_u16_at(&mut header, 10, 0);
    put_u32_at(&mut header, 12, max_record);
    put_u16_at(&mut header, 16, 0);
    let mut file = Vec::new();
    if let Some(bytes) = placeable {
        file.extend_from_slice(&bytes);
    }
    file.extend_from_slice(&header);
    file.extend_from_slice(region);
    file
}

fn wmf_region(records: &[Vec<u8>], include_eof: bool) -> Vec<u8> {
    let mut region = Vec::new();
    for record in records {
        region.extend_from_slice(record);
    }
    if include_eof {
        region.extend_from_slice(&wmf_eof_bytes());
    }
    region
}

fn wmf_valid(placeable: Option<(i16, i16, i16, i16)>, records: &[Vec<u8>]) -> Vec<u8> {
    let region = wmf_region(records, true);
    wmf_raw(
        placeable.map(|(left, top, right, bottom)| wmf_placeable(left, top, right, bottom)),
        1,
        0x0300,
        &region,
        None,
        0,
    )
}

fn wmf_function_record(function: u16, words: u32) -> Vec<u8> {
    let mut record = vec![0u8; (words as usize) * 2];
    put_u32_at(&mut record, 0, words);
    put_u16_at(&mut record, 4, function);
    record
}

fn wmf_dibbitblt_record(
    rop: u32,
    x_dest: i16,
    y_dest: i16,
    width: i16,
    height: i16,
    x_src: i16,
    y_src: i16,
    dib: &Dib,
) -> Vec<u8> {
    let packed = dib.packed();
    let total = 22 + packed.len();
    assert!(total % 2 == 0);
    let words = (total / 2) as u32;
    let mut record = vec![0u8; total];
    put_u32_at(&mut record, 0, words);
    put_u16_at(&mut record, 4, (9u16 << 8) | 0x40);
    put_u32_at(&mut record, 6, rop);
    put_i16_at(&mut record, 10, y_src);
    put_i16_at(&mut record, 12, x_src);
    put_i16_at(&mut record, 14, height);
    put_i16_at(&mut record, 16, width);
    put_i16_at(&mut record, 18, y_dest);
    put_i16_at(&mut record, 20, x_dest);
    record[22..].copy_from_slice(&packed);
    record
}

fn wmf_dibstretchblt_record(
    rop: u32,
    x_dest: i16,
    y_dest: i16,
    dest_w: i16,
    dest_h: i16,
    x_src: i16,
    y_src: i16,
    src_w: i16,
    src_h: i16,
    dib: &Dib,
) -> Vec<u8> {
    let packed = dib.packed();
    let total = 26 + packed.len();
    assert!(total % 2 == 0);
    let words = (total / 2) as u32;
    let mut record = vec![0u8; total];
    put_u32_at(&mut record, 0, words);
    put_u16_at(&mut record, 4, (11u16 << 8) | 0x41);
    put_u32_at(&mut record, 6, rop);
    put_i16_at(&mut record, 10, src_h);
    put_i16_at(&mut record, 12, src_w);
    put_i16_at(&mut record, 14, y_src);
    put_i16_at(&mut record, 16, x_src);
    put_i16_at(&mut record, 18, dest_h);
    put_i16_at(&mut record, 20, dest_w);
    put_i16_at(&mut record, 22, y_dest);
    put_i16_at(&mut record, 24, x_dest);
    record[26..].copy_from_slice(&packed);
    record
}

fn wmf_setdibtodev_record(
    color_usage: u16,
    scan_count: u16,
    start_scan: u16,
    y_dib: i16,
    x_dib: i16,
    height: i16,
    width: i16,
    y_dest: i16,
    x_dest: i16,
    dib: &Dib,
) -> Vec<u8> {
    let packed = dib.packed();
    let total = 24 + packed.len();
    assert!(total % 2 == 0);
    let words = (total / 2) as u32;
    let mut record = vec![0u8; total];
    put_u32_at(&mut record, 0, words);
    put_u16_at(&mut record, 4, 0x0033);
    put_u16_at(&mut record, 6, color_usage);
    put_u16_at(&mut record, 8, scan_count);
    put_u16_at(&mut record, 10, start_scan);
    put_i16_at(&mut record, 12, y_dib);
    put_i16_at(&mut record, 14, x_dib);
    put_i16_at(&mut record, 16, height);
    put_i16_at(&mut record, 18, width);
    put_i16_at(&mut record, 20, y_dest);
    put_i16_at(&mut record, 22, x_dest);
    record[24..].copy_from_slice(&packed);
    record
}

fn wmf_stretchdib_record(
    rop: u32,
    color_usage: u16,
    x_dest: i16,
    y_dest: i16,
    dest_w: i16,
    dest_h: i16,
    x_src: i16,
    y_src: i16,
    src_w: i16,
    src_h: i16,
    dib: &Dib,
) -> Vec<u8> {
    let packed = dib.packed();
    let total = 28 + packed.len();
    assert!(total % 2 == 0);
    let words = (total / 2) as u32;
    let mut record = vec![0u8; total];
    put_u32_at(&mut record, 0, words);
    put_u16_at(&mut record, 4, 0x0F43);
    put_u32_at(&mut record, 6, rop);
    put_u16_at(&mut record, 10, color_usage);
    put_i16_at(&mut record, 12, src_h);
    put_i16_at(&mut record, 14, src_w);
    put_i16_at(&mut record, 16, y_src);
    put_i16_at(&mut record, 18, x_src);
    put_i16_at(&mut record, 20, dest_h);
    put_i16_at(&mut record, 22, dest_w);
    put_i16_at(&mut record, 24, y_dest);
    put_i16_at(&mut record, 26, x_dest);
    record[28..].copy_from_slice(&packed);
    record
}

fn wmf_one_pixel_dib(rgb: [u8; 3]) -> Dib {
    dib_24_bgr(1, 1, &[rgb])
}

fn wmf_simple(color: [u8; 3]) -> Vec<u8> {
    let dib = wmf_one_pixel_dib(color);
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 1, 1, &dib);
    wmf_valid(Some((0, 0, 1, 1)), &[record])
}

fn decode_emf_stretch(
    dib: &Dib,
    width: i32,
    height: i32,
    usage: u32,
    rop: u32,
) -> Result<Frame, CodecError> {
    let record = emf_stretchdibits_record(
        0, 0, width, height, 0, 0, width, height, dib, usage, rop,
    );
    let file = emf_valid(
        (0, 0, width, height),
        (0, 0, width, height),
        &[record],
    );
    decode_emf(&file)
}

fn decode_wmf_stretch(dib: &Dib, width: i16, height: i16) -> Result<Frame, CodecError> {
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, width, height, 0, 0, width, height, dib);
    let file = wmf_valid(Some((0, 0, width, height)), &[record]);
    decode_wmf(&file)
}

#[test]
fn emf_wmf_limits_constants() {
    assert_eq!(MAX_EMF_DIMENSION, 16_384);
    assert_eq!(MAX_EMF_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_EMF_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_EMF_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_EMF_WORKING_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_EMF_COMPOSITE_PIXELS, 4 * 64 * 1024 * 1024);
    assert_eq!(MAX_WMF_DIMENSION, 16_384);
    assert_eq!(MAX_WMF_PIXELS, 64 * 1024 * 1024);
    assert_eq!(MAX_WMF_INPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_WMF_OUTPUT_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_WMF_WORKING_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_WMF_COMPOSITE_PIXELS, 4 * 64 * 1024 * 1024);
}

fn assert_emf_probe(bytes: &[u8], width: u32, height: u32) {
    let info = probe_media(bytes).expect("probe EMF");
    assert_eq!(info.container, ContainerFormat::Emf);
    assert_eq!(info.width, Some(width));
    assert_eq!(info.height, Some(height));
    assert_eq!(info.frame_count, Some(1));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("emf"));
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.image_compression.as_deref(), Some("metafile"));
    assert_eq!(info.video_bits_per_pixel, Some(32));
}

fn assert_wmf_probe(bytes: &[u8], width: u32, height: u32) {
    let info = probe_media(bytes).expect("probe WMF");
    assert_eq!(info.container, ContainerFormat::Wmf);
    assert_eq!(info.width, Some(width));
    assert_eq!(info.height, Some(height));
    assert_eq!(info.frame_count, Some(1));
    assert!(info.has_video);
    assert!(!info.has_audio);
    assert_eq!(info.video_codec.as_deref(), Some("wmf"));
    assert_eq!(info.image_bits_per_channel, Some(8));
    assert_eq!(info.image_channels, Some(4));
    assert_eq!(info.image_color_type.as_deref(), Some("rgba"));
    assert_eq!(info.image_compression.as_deref(), Some("metafile"));
    assert_eq!(info.video_bits_per_pixel, Some(32));
}

#[test]
fn emf_encode_decode_roundtrip_determinism_probe_and_limits() {
    for (width, height) in [(1, 1), (2, 2), (3, 2), (7, 5), (17, 3), (32, 16)] {
        let source = rgba_pattern(width, height, true);
        let expected = opaque_copy(&source);
        let first = encode_emf(&source).expect("encode EMF");
        let second = encode_emf(&source).expect("encode EMF again");
        assert_eq!(first, second, "EMF encoding must be deterministic");

        let pixels = width * height;
        let bits = pixels * 4;
        let stretch_size = 120 + bits;
        let total = 108 + stretch_size + 20;
        assert_eq!(first.len(), total as usize);
        assert_eq!(get_u32_at(&first, 0), 1);
        assert_eq!(get_u32_at(&first, 4), 108);
        assert_eq!(get_i32_at(&first, 8), 0);
        assert_eq!(get_i32_at(&first, 12), 0);
        assert_eq!(get_i32_at(&first, 16), width as i32);
        assert_eq!(get_i32_at(&first, 20), height as i32);
        assert_eq!(get_i32_at(&first, 24), 0);
        assert_eq!(get_i32_at(&first, 28), 0);
        assert_eq!(get_i32_at(&first, 32), width as i32);
        assert_eq!(get_i32_at(&first, 36), height as i32);
        assert_eq!(get_u32_at(&first, 40), 0x464D_4520);
        assert_eq!(get_u32_at(&first, 44), 0x0001_0000);
        assert_eq!(get_u32_at(&first, 48) as usize, first.len());
        assert_eq!(get_u32_at(&first, 52), 3);
        assert_eq!(get_u16_at(&first, 56), 0);
        assert_eq!(get_u16_at(&first, 58), 0);
        assert_eq!(get_u32_at(&first, 60), 0);
        assert_eq!(get_u32_at(&first, 64), 0);
        assert_eq!(get_u32_at(&first, 68), 0);
        assert_eq!(get_i32_at(&first, 72), width as i32);
        assert_eq!(get_i32_at(&first, 76), height as i32);
        assert_eq!(get_i32_at(&first, 80), ((width as i64 * 127 + 240) / 480) as i32);
        assert_eq!(get_i32_at(&first, 84), ((height as i64 * 127 + 240) / 480) as i32);
        assert_eq!(get_u32_at(&first, 88), 0);
        assert_eq!(get_u32_at(&first, 92), 0);
        assert_eq!(get_u32_at(&first, 96), 0);
        assert_eq!(get_i32_at(&first, 100), ((width as i64 * 3175 + 6) / 12) as i32);
        assert_eq!(get_i32_at(&first, 104), ((height as i64 * 3175 + 6) / 12) as i32);

        let record = 108usize;
        assert_eq!(get_u32_at(&first, record), 81);
        assert_eq!(get_u32_at(&first, record + 4) as usize, stretch_size as usize);
        assert_eq!(get_i32_at(&first, record + 8), 0);
        assert_eq!(get_i32_at(&first, record + 12), 0);
        assert_eq!(get_i32_at(&first, record + 16), width as i32);
        assert_eq!(get_i32_at(&first, record + 20), height as i32);
        assert_eq!(get_i32_at(&first, record + 24), 0);
        assert_eq!(get_i32_at(&first, record + 28), 0);
        assert_eq!(get_i32_at(&first, record + 32), 0);
        assert_eq!(get_i32_at(&first, record + 36), 0);
        assert_eq!(get_i32_at(&first, record + 40), width as i32);
        assert_eq!(get_i32_at(&first, record + 44), height as i32);
        assert_eq!(get_u32_at(&first, record + 48), 80);
        assert_eq!(get_u32_at(&first, record + 52), 40);
        assert_eq!(get_u32_at(&first, record + 56), 120);
        assert_eq!(get_u32_at(&first, record + 60), bits);
        assert_eq!(get_u32_at(&first, record + 64), 0);
        assert_eq!(get_u32_at(&first, record + 68), SRCCOPY);
        assert_eq!(get_i32_at(&first, record + 72), width as i32);
        assert_eq!(get_i32_at(&first, record + 76), height as i32);
        let bmi = record + 80;
        assert_eq!(get_u32_at(&first, bmi), 40);
        assert_eq!(get_i32_at(&first, bmi + 4), width as i32);
        assert_eq!(get_i32_at(&first, bmi + 8), height as i32);
        assert_eq!(get_u16_at(&first, bmi + 12), 1);
        assert_eq!(get_u16_at(&first, bmi + 14), 32);
        assert_eq!(get_u32_at(&first, bmi + 16), 0);
        assert_eq!(get_u32_at(&first, bmi + 20), bits);
        let bits_start = record + 120;
        for y in 0..height {
            for x in 0..width {
                let source_offset = ((y * width + x) * 4) as usize;
                let pixel = &source.rgba()[source_offset..source_offset + 4];
                let offset = bits_start + (((height - 1 - y) * width + x) * 4) as usize;
                assert_eq!(
                    &first[offset..offset + 4],
                    &[pixel[2], pixel[1], pixel[0], 255],
                    "BGRA bits ({x}, {y})"
                );
            }
        }
        let eof = total as usize - 20;
        assert_eq!(get_u32_at(&first, eof), 14);
        assert_eq!(get_u32_at(&first, eof + 4), 20);
        assert_eq!(get_u32_at(&first, eof + 8), 0);
        assert_eq!(get_u32_at(&first, eof + 12), 16);
        assert_eq!(get_u32_at(&first, eof + 16), 20);

        let decoded = decode_emf(&first).expect("decode EMF");
        assert_eq!(decoded.width(), width);
        assert_eq!(decoded.height(), height);
        assert_eq!(decoded.rgba(), expected.rgba());
        assert_emf_probe(&first, width, height);
        if width == 32 {
            let path = std::env::temp_dir().join(format!(
                "ninocut-m35-emf-{}-{width}x{height}.emf",
                std::process::id()
            ));
            std::fs::write(&path, &first).expect("write EMF fixture");
            assert_eq!(probe_path(&path).expect("probe EMF path"), ContainerFormat::Emf);
            let path_info = probe_media_path(&path).expect("probe EMF media path");
            assert_eq!(path_info.container, ContainerFormat::Emf);
            assert_eq!(path_info.width, Some(width));
            assert_eq!(path_info.height, Some(height));
            assert_eq!(path_info.video_codec.as_deref(), Some("emf"));
            let _ = std::fs::remove_file(&path);
        }
    }

    let mut all_levels = Vec::with_capacity(256 * 4);
    for value in 0..=255u8 {
        all_levels.extend_from_slice(&[value, 255 - value, value.wrapping_mul(37), value]);
    }
    let levels = Frame::new(16, 16, all_levels).unwrap();
    let encoded_levels = encode_emf(&levels).unwrap();
    assert_eq!(decode_emf(&encoded_levels).unwrap().rgba(), opaque_copy(&levels).rgba());

    let mut max_rgba = Vec::with_capacity(16_384 * 4);
    for index in 0..16_384u32 {
        max_rgba.extend_from_slice(&[(index % 256) as u8, 77, 177, 255]);
    }
    let max_side = Frame::new(16_384, 1, max_rgba).unwrap();
    let encoded_max = encode_emf(&max_side).expect("encode 16,384-wide EMF");
    assert_eq!(encoded_max.len(), 108 + 120 + 16_384 * 4 + 20);
    assert_eq!(decode_emf(&encoded_max).unwrap().rgba(), max_side.rgba());
    let too_wide = Frame::new(16_385, 1, vec![0u8; 16_385 * 4]).unwrap();
    assert!(matches!(encode_emf(&too_wide), Err(CodecError::Unsupported(_))));
    let too_tall = Frame::new(1, 16_385, vec![0u8; 16_385 * 4]).unwrap();
    assert!(matches!(encode_emf(&too_tall), Err(CodecError::Unsupported(_))));

    let dib = wmf_one_pixel_dib([1, 2, 3]);
    let raster = emf_stretchdibits_record(0, 0, 1, 1, 0, 0, 1, 1, &dib, 0, SRCCOPY);
    let wide = emf_valid((0, 0, 16_385, 1), (0, 0, 16_385, 1), &[raster.clone()]);
    expect_unsupported(decode_emf(&wide), "side limit");
    let body = emf_body(&[raster]);
    let wide_88 = emf_build(
        88,
        (0, 0, 16_385, 1),
        (0, 0, 16_385, 1),
        None,
        None,
        &body,
        2,
        None,
    );
    expect_unsupported(decode_emf(&wide_88), "side limit");
    let many = emf_valid((0, 0, 16_384, 4_097), (0, 0, 16_384, 4_097), &[wmf_one_pixel_dib([1, 2, 3])].iter().map(|dib| emf_stretchdibits_record(0, 0, 1, 1, 0, 0, 1, 1, dib, 0, SRCCOPY)).collect::<Vec<_>>());
    expect_unsupported(decode_emf(&many), "pixel limit");
}

#[test]
fn wmf_encode_decode_roundtrip_determinism_probe_and_limits() {
    for (width, height) in [(1, 1), (2, 2), (3, 2), (7, 5), (17, 3), (32, 16)] {
        let source = rgba_pattern(width, height, true);
        let expected = opaque_copy(&source);
        let first = encode_wmf(&source).expect("encode WMF");
        let second = encode_wmf(&source).expect("encode WMF again");
        assert_eq!(first, second, "WMF encoding must be deterministic");

        let pixels = width * height;
        let bits = pixels * 4;
        let stretch_bytes = 68 + bits;
        let total = 22 + 18 + stretch_bytes + 6;
        assert_eq!(first.len(), total as usize);
        assert_eq!(get_u32_at(&first, 0), 0x9AC6_CDD7);
        assert_eq!(get_u16_at(&first, 4), 0);
        assert_eq!(get_i16_at(&first, 6), 0);
        assert_eq!(get_i16_at(&first, 8), 0);
        assert_eq!(get_i16_at(&first, 10), width as i16);
        assert_eq!(get_i16_at(&first, 12), height as i16);
        assert_eq!(get_u16_at(&first, 14), 1440);
        assert_eq!(get_u32_at(&first, 16), 0);
        let mut checksum = 0u16;
        for index in 0..10 {
            checksum ^= get_u16_at(&first, index * 2);
        }
        assert_eq!(get_u16_at(&first, 20), checksum);
        let header = 22usize;
        let total_words = ((18 + stretch_bytes + 6) / 2) as u32;
        let stretch_words = (stretch_bytes / 2) as u32;
        assert_eq!(get_u16_at(&first, header), 1);
        assert_eq!(get_u16_at(&first, header + 2), 9);
        assert_eq!(get_u16_at(&first, header + 4), 0x0300);
        assert_eq!(
            u32::from(get_u16_at(&first, header + 6))
                | (u32::from(get_u16_at(&first, header + 8)) << 16),
            total_words
        );
        assert_eq!(get_u16_at(&first, header + 10), 0);
        assert_eq!(get_u32_at(&first, header + 12), stretch_words);
        assert_eq!(get_u16_at(&first, header + 16), 0);
        let record = header + 18;
        assert_eq!(get_u32_at(&first, record), stretch_words);
        assert_eq!(get_u16_at(&first, record + 4), 0x0F43);
        assert_eq!(get_u32_at(&first, record + 6), SRCCOPY);
        assert_eq!(get_u16_at(&first, record + 10), 0);
        assert_eq!(get_i16_at(&first, record + 12), height as i16);
        assert_eq!(get_i16_at(&first, record + 14), width as i16);
        assert_eq!(get_i16_at(&first, record + 16), 0);
        assert_eq!(get_i16_at(&first, record + 18), 0);
        assert_eq!(get_i16_at(&first, record + 20), height as i16);
        assert_eq!(get_i16_at(&first, record + 22), width as i16);
        assert_eq!(get_i16_at(&first, record + 24), 0);
        assert_eq!(get_i16_at(&first, record + 26), 0);
        let bmi = record + 28;
        assert_eq!(get_u32_at(&first, bmi), 40);
        assert_eq!(get_i32_at(&first, bmi + 4), width as i32);
        assert_eq!(get_i32_at(&first, bmi + 8), height as i32);
        assert_eq!(get_u16_at(&first, bmi + 12), 1);
        assert_eq!(get_u16_at(&first, bmi + 14), 32);
        assert_eq!(get_u32_at(&first, bmi + 16), 0);
        assert_eq!(get_u32_at(&first, bmi + 20), bits);
        let bits_start = record + 68;
        for y in 0..height {
            for x in 0..width {
                let source_offset = ((y * width + x) * 4) as usize;
                let pixel = &source.rgba()[source_offset..source_offset + 4];
                let offset = bits_start + (((height - 1 - y) * width + x) * 4) as usize;
                assert_eq!(
                    &first[offset..offset + 4],
                    &[pixel[2], pixel[1], pixel[0], 255],
                    "BGRA bits ({x}, {y})"
                );
            }
        }
        let eof = record + stretch_bytes as usize;
        assert_eq!(get_u32_at(&first, eof), 3);
        assert_eq!(get_u16_at(&first, eof + 4), 0);

        let decoded = decode_wmf(&first).expect("decode WMF");
        assert_eq!(decoded.width(), width);
        assert_eq!(decoded.height(), height);
        assert_eq!(decoded.rgba(), expected.rgba());
        assert_wmf_probe(&first, width, height);
        if width == 32 {
            let path = std::env::temp_dir().join(format!(
                "ninocut-m35-wmf-{}-{width}x{height}.wmf",
                std::process::id()
            ));
            std::fs::write(&path, &first).expect("write WMF fixture");
            assert_eq!(probe_path(&path).expect("probe WMF path"), ContainerFormat::Wmf);
            let path_info = probe_media_path(&path).expect("probe WMF media path");
            assert_eq!(path_info.container, ContainerFormat::Wmf);
            assert_eq!(path_info.width, Some(width));
            assert_eq!(path_info.height, Some(height));
            assert_eq!(path_info.video_codec.as_deref(), Some("wmf"));
            let _ = std::fs::remove_file(&path);
        }
    }

    let mut all_levels = Vec::with_capacity(256 * 4);
    for value in 0..=255u8 {
        all_levels.extend_from_slice(&[value, 255 - value, value.wrapping_mul(37), value]);
    }
    let levels = Frame::new(16, 16, all_levels).unwrap();
    let encoded_levels = encode_wmf(&levels).unwrap();
    assert_eq!(decode_wmf(&encoded_levels).unwrap().rgba(), opaque_copy(&levels).rgba());

    let mut max_rgba = Vec::with_capacity(16_384 * 4);
    for index in 0..16_384u32 {
        max_rgba.extend_from_slice(&[(index % 256) as u8, 77, 177, 255]);
    }
    let max_side = Frame::new(16_384, 1, max_rgba).unwrap();
    let encoded_max = encode_wmf(&max_side).expect("encode 16,384-wide WMF");
    assert_eq!(encoded_max.len(), 22 + 18 + 68 + 16_384 * 4 + 6);
    assert_eq!(decode_wmf(&encoded_max).unwrap().rgba(), max_side.rgba());
    let too_wide = Frame::new(16_385, 1, vec![0u8; 16_385 * 4]).unwrap();
    assert!(matches!(encode_wmf(&too_wide), Err(CodecError::Unsupported(_))));
    let too_tall = Frame::new(1, 16_385, vec![0u8; 16_385 * 4]).unwrap();
    assert!(matches!(encode_wmf(&too_tall), Err(CodecError::Unsupported(_))));

    let dib = wmf_one_pixel_dib([1, 2, 3]);
    let raster = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 1, 1, &dib);
    let wide_placeable = wmf_valid(Some((0, 0, 16_385, 1)), &[raster.clone()]);
    expect_unsupported(decode_wmf(&wide_placeable), "side limit");
    let many_placeable = wmf_valid(Some((0, 0, 16_384, 4_097)), &[raster.clone()]);
    expect_unsupported(decode_wmf(&many_placeable), "pixel limit");
    let wide_extent = wmf_valid(
        None,
        &[wmf_stretchdib_record(SRCCOPY, 0, 20_000, 0, 1, 1, 0, 0, 1, 1, &dib)],
    );
    expect_unsupported(decode_wmf(&wide_extent), "side limit");
}

fn emf_simple_record(rgb: [u8; 3]) -> Vec<u8> {
    let dib = wmf_one_pixel_dib(rgb);
    emf_stretchdibits_record(0, 0, 1, 1, 0, 0, 1, 1, &dib, 0, SRCCOPY)
}

fn emf_body_with_eof(records: &[Vec<u8>]) -> Vec<u8> {
    let mut body = emf_body(records);
    body.extend_from_slice(&emf_eof_record());
    body
}

fn emf_decorated_file(
    header_record_size: usize,
    bounds: (i32, i32, i32, i32),
    frame: (i32, i32, i32, i32),
    desc: Option<&[u8]>,
    pf: Option<&[u8]>,
    records: &[Vec<u8>],
) -> Vec<u8> {
    let body = emf_body_with_eof(records);
    emf_build(
        header_record_size,
        bounds,
        frame,
        desc,
        pf,
        &body,
        1 + records.len() as u32 + 1,
        None,
    )
}

#[test]
fn emf_header_variants_probe_and_header_validation() {
    let red = emf_simple_record(RED);
    for record_size in [88usize, 92, 100, 104, 108, 116, 124] {
        let file = emf_decorated_file(
            record_size,
            (0, 0, 1, 1),
            (0, 0, 1, 1),
            None,
            None,
            &[red.clone()],
        );
        let frame = decode_emf(&file).expect("header size variant decodes");
        assert_rgb_pixel(&frame, 0, 0, RED);
        assert_emf_probe(&file, 1, 1);
    }

    let desc: Vec<u8> = "M35\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let pf = vec![0u8; 8];
    let decorated = emf_decorated_file(
        108 + desc.len() + pf.len(),
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        Some(&desc),
        Some(&pf),
        &[red.clone()],
    );
    assert_rgb_pixel(&decode_emf(&decorated).unwrap(), 0, 0, RED);

    // Header-only streams (no records at all) still probe but have no raster.
    let header_only = emf_build(
        108,
        (0, 0, 3, 2),
        (0, 0, 3, 2),
        None,
        None,
        &emf_eof_record(),
        2,
        None,
    );
    assert_emf_probe(&header_only, 3, 2);
    expect_unsupported(decode_emf(&header_only), "no raster records");

    // No-op records only: probe metadata still succeeds, decode is unsupported.
    let noop = emf_decorated_file(
        108,
        (0, 0, 2, 4),
        (0, 0, 2, 4),
        None,
        None,
        &[emf_record(18, 8), emf_record(70, 12)],
    );
    assert_emf_probe(&noop, 2, 4);
    expect_unsupported(decode_emf(&noop), "no raster records");

    // Truncated and malformed headers.
    expect_decode(decode_emf(&[0u8; 87]), "truncated header record");
    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[red.clone()]);
    put_u32_at(&mut file, 0, 2);
    expect_decode(decode_emf(&file), "first record type must be emr_header");

    for bad_size in [84u32, 86] {
        let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[red.clone()]);
        put_u32_at(&mut file, 4, bad_size);
        expect_decode(decode_emf(&file), "must be a multiple of 4 and at least 88");
    }
    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[red.clone()]);
    file.truncate(100);
    expect_decode(decode_emf(&file), "truncated header record (declared 108");

    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[red.clone()]);
    put_u32_at(&mut file, 40, 0x1234_5678);
    expect_decode(decode_emf(&file), "header signature");
    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[red.clone()]);
    put_u32_at(&mut file, 44, 0x0002_0000);
    expect_decode(decode_emf(&file), "unsupported emf header version");
    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[red.clone()]);
    let wrong_len = (file.len() + 4) as u32;
    put_u32_at(&mut file, 48, wrong_len);
    expect_decode(decode_emf(&file), "header nbytes");
    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[red.clone()]);
    put_u16_at(&mut file, 58, 1);
    expect_decode(decode_emf(&file), "header reserved field must be 0");

    // Bounds and frame rectangles.
    let body = emf_body_with_eof(&[red.clone()]);
    for bounds in [(0, 0, 0, 1), (0, 0, -4, 1), (5, 5, 2, 8)] {
        let file = emf_build(108, bounds, (0, 0, 1, 1), None, None, &body, 3, None);
        expect_decode(decode_emf(&file), "header bounds rectangle must have positive width and height");
    }
    for frame in [(0, 0, 0, 1), (0, 0, 1, -1), (4, 4, 4, 8)] {
        let file = emf_build(108, (0, 0, 1, 1), frame, None, None, &body, 3, None);
        expect_decode(decode_emf(&file), "header frame rectangle must have positive width and height");
    }

    // Description and pixel format offsets, bounds, and overlap.
    let mut file = emf_decorated_file(
        108 + desc.len() + pf.len(),
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        Some(&desc),
        Some(&pf),
        &[red.clone()],
    );
    put_u32_at(&mut file, 60, 1);
    put_u32_at(&mut file, 64, 0);
    expect_decode(decode_emf(&file), "header description offset must be nonzero");

    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[red.clone()]);
    put_u32_at(&mut file, 64, 108);
    expect_decode(decode_emf(&file), "header description offset must be 0");

    let mut file = emf_decorated_file(
        108 + desc.len() + pf.len(),
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        Some(&desc),
        Some(&pf),
        &[red.clone()],
    );
    put_u32_at(&mut file, 60, 100);
    expect_decode(decode_emf(&file), "header description range lies outside");
    let mut file = emf_decorated_file(
        108 + desc.len() + pf.len(),
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        Some(&desc),
        Some(&pf),
        &[red.clone()],
    );
    put_u32_at(&mut file, 64, 80);
    expect_decode(decode_emf(&file), "header description range lies outside");

    let mut file = emf_decorated_file(
        108 + desc.len() + pf.len(),
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        Some(&desc),
        Some(&pf),
        &[red.clone()],
    );
    put_u32_at(&mut file, 92, 0);
    expect_decode(decode_emf(&file), "header pixel format offset must be nonzero");
    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[red.clone()]);
    put_u32_at(&mut file, 92, 108);
    expect_decode(decode_emf(&file), "header pixel format offset must be 0");
    let mut file = emf_decorated_file(
        108 + desc.len() + pf.len(),
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        Some(&desc),
        Some(&pf),
        &[red.clone()],
    );
    put_u32_at(&mut file, 92, 80);
    expect_decode(decode_emf(&file), "header pixel format range lies outside");
    let mut file = emf_decorated_file(
        108 + desc.len() + pf.len(),
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        Some(&desc),
        Some(&pf),
        &[red.clone()],
    );
    put_u32_at(&mut file, 96, 2);
    expect_decode(decode_emf(&file), "header bopengl must be 0 or 1");
    let mut file = emf_decorated_file(
        108 + desc.len() + pf.len(),
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        Some(&desc),
        Some(&pf),
        &[red.clone()],
    );
    put_u32_at(&mut file, 92, 112);
    expect_decode(decode_emf(&file), "header description and pixel format ranges overlap");

    // EOF validation and record-count checks.
    let raster = emf_simple_record(RED);
    let no_eof = emf_build(
        108,
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        None,
        None,
        &emf_body(&[raster.clone()]),
        2,
        None,
    );
    expect_decode(decode_emf(&no_eof), "emf is missing its eof record");
    let mut after_eof = emf_body_with_eof(&[raster.clone()]);
    after_eof.extend_from_slice(&emf_record(18, 8));
    let trailing = emf_build(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &after_eof, 4, None);
    expect_decode(decode_emf(&trailing), "data after the eof record");

    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[raster.clone()]);
    let eof_offset = file.len() - 20;
    put_u32_at(&mut file, eof_offset + 16, 24);
    expect_decode(decode_emf(&file), "eof sizelast 24 does not match record size 20");

    let short_eof = emf_build(
        108,
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        None,
        None,
        &{
            let mut body = emf_body(&[raster.clone()]);
            let mut eof = vec![0u8; 16];
            put_u32_at(&mut eof, 0, 14);
            put_u32_at(&mut eof, 4, 16);
            put_u32_at(&mut eof, 12, 16);
            body.extend_from_slice(&eof);
            body
        },
        3,
        None,
    );
    expect_decode(decode_emf(&short_eof), "eof record is truncated");

    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[raster.clone()]);
    put_u32_at(&mut file, eof_offset + 12, 12);
    expect_decode(decode_emf(&file), "eof offpalentries must be 16");

    let palette_eof = {
        let mut body = emf_body(&[raster.clone()]);
        body.extend_from_slice(&emf_eof_palette_record([1, 2, 3, 4]));
        emf_build(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &body, 3, None)
    };
    assert_rgb_pixel(&decode_emf(&palette_eof).unwrap(), 0, 0, RED);
    let mut bad_palette = palette_eof.clone();
    let bad_eof = bad_palette.len() - 24;
    put_u32_at(&mut bad_palette, bad_eof + 8, 2);
    expect_decode(decode_emf(&bad_palette), "eof palette entries exceed the record bounds");

    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[raster.clone()]);
    put_u32_at(&mut file, 52, 4);
    expect_decode(decode_emf(&file), "header declares 4 records but found 3");
    put_u32_at(&mut file, 52, 2);
    expect_decode(decode_emf(&file), "header declares 2 records but found 3");

    let duplicate = emf_decorated_file(
        108,
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        None,
        None,
        &[emf_record(1, 8), raster.clone()],
    );
    expect_decode(decode_emf(&duplicate), "more than one header record");

    let short_header = emf_build(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[0u8; 4], 2, None);
    expect_decode(decode_emf(&short_header), "truncated emf record header");

    let misaligned = emf_decorated_file(
        108,
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        None,
        None,
        &[emf_record(18, 12).into_iter().enumerate().map(|(i, b)| if i == 4 { 10 } else { b }).collect()],
    );
    expect_decode(decode_emf(&misaligned), "has invalid size 10");
    let tiny = emf_decorated_file(
        108,
        (0, 0, 1, 1),
        (0, 0, 1, 1),
        None,
        None,
        &[{
            let mut r = emf_record(18, 8);
            put_u32_at(&mut r, 4, 4);
            r.truncate(8);
            r
        }],
    );
    // The 8-byte record above declares size 4; its bytes still occupy 8 bytes.
    expect_decode(decode_emf(&tiny), "has invalid size 4");

    let mut file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &[raster.clone()]);
    let new_len = file.len() - 4;
    file.truncate(new_len);
    put_u32_at(&mut file, 48, new_len as u32);
    expect_decode(decode_emf(&file), "truncated emf record type 14");

    // Unsupported record types name the operation; supported no-op records pass.
    for (record_type, name) in [
        (3u32, "EMR_POLYGON"),
        (78, "EMR_MASKBLT"),
        (84, "EMR_EXTTEXTOUTW"),
        (999, "unrecognized record type"),
    ] {
        let file = emf_decorated_file(
            108,
            (0, 0, 1, 1),
            (0, 0, 1, 1),
            None,
            None,
            &[emf_record(record_type, 8)],
        );
        expect_unsupported(decode_emf(&file), name);
    }
    let mut noop_types = vec![
        16u32, 18, 19, 20, 21, 22, 23, 24, 25, 37, 38, 39, 40, 48, 49, 50, 51, 52, 57, 58, 70,
        82, 93, 94, 95, 98, 99, 100, 101, 115, 120, 122,
    ];
    let mut records: Vec<Vec<u8>> = noop_types.drain(..).map(|t| emf_record(t, 8)).collect();
    records.push(emf_simple_record(GREEN));
    let file = emf_decorated_file(108, (0, 0, 1, 1), (0, 0, 1, 1), None, None, &records);
    let frame = decode_emf(&file).expect("no-op records decode");
    assert_rgb_pixel(&frame, 0, 0, GREEN);
}

fn emf_three_color_dib() -> Dib {
    dib_24_bgr(3, 2, &[RED, GREEN, BLUE, YELLOW, CYAN, MAGENTA])
}

fn emf_blend_over_background(
    background: &[[u8; 3]],
    source: &[[u8; 4]],
    blend: [u8; 4],
) -> Frame {
    assert_eq!(background.len(), 2);
    assert_eq!(source.len(), 2);
    let bg_dib = dib_24_bgr(2, 1, background);
    let src_dib = dib_32_bgra(2, 1, false, source);
    let background_record = emf_stretchdibits_record(0, 0, 2, 1, 0, 0, 2, 1, &bg_dib, 0, SRCCOPY);
    let blend_record =
        emf_alphablend_record(0, 0, 2, 1, 0, 0, 2, 1, &src_dib, 0, blend, IDENTITY);
    let file = emf_valid(
        (0, 0, 2, 1),
        (0, 0, 2, 1),
        &[background_record, blend_record],
    );
    decode_emf(&file).expect("alpha blend decode")
}

#[test]
fn emf_stretchdibits_compositing_scaling_mirroring_and_origin() {
    let dib = emf_three_color_dib();

    // Scaling 3x2 into 4x2 with a nonzero header bounds origin.
    let record = emf_stretchdibits_record(11, 21, 4, 2, 0, 0, 3, 2, &dib, 0, SRCCOPY);
    let file = emf_valid((10, 20, 16, 24), (0, 0, 6, 4), &[record]);
    let frame = decode_emf(&file).expect("origin-shifted scaled stretchdibits");
    assert_eq!((frame.width(), frame.height()), (6, 4));
    for y in 0..4 {
        for x in 0..6 {
            let expected = match (x, y) {
                (1, 1) | (2, 1) => RED,
                (3, 1) => GREEN,
                (4, 1) => BLUE,
                (1, 2) | (2, 2) => YELLOW,
                (3, 2) => CYAN,
                (4, 2) => MAGENTA,
                _ => [255, 255, 255],
            };
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }

    // Negative source width mirrors horizontally; negative source height
    // mirrors vertically; mixing signs also mirrors.
    let cases: [(i32, i32, i32, i32, [[u8; 3]; 6]); 3] = [
        (-3, 2, 3, 2, [BLUE, GREEN, RED, MAGENTA, CYAN, YELLOW]),
        (3, -2, 3, 2, [YELLOW, CYAN, MAGENTA, RED, GREEN, BLUE]),
        (-3, -2, 3, 2, [MAGENTA, CYAN, YELLOW, BLUE, GREEN, RED]),
    ];
    for (cx_src, cy_src, cx_dest, cy_dest, expected_rows) in cases {
        let record =
            emf_stretchdibits_record(0, 0, cx_dest, cy_dest, 0, 0, cx_src, cy_src, &dib, 0, SRCCOPY);
        let file = emf_valid((0, 0, 3, 2), (0, 0, 3, 2), &[record]);
        let frame = decode_emf(&file).expect("mirrored stretchdibits");
        for y in 0..2u32 {
            for x in 0..3u32 {
                assert_rgb_pixel(&frame, x, y, expected_rows[(y * 3 + x) as usize]);
            }
        }
    }
    // Negative destination width with positive source width also mirrors.
    let record = emf_stretchdibits_record(0, 0, -3, 2, 0, 0, 3, 2, &dib, 0, SRCCOPY);
    let file = emf_valid((0, 0, 3, 2), (0, 0, 3, 2), &[record]);
    let frame = decode_emf(&file).unwrap();
    for x in 0..3u32 {
        assert_rgb_pixel(&frame, x, 0, [BLUE, GREEN, RED][x as usize]);
        assert_rgb_pixel(&frame, x, 1, [MAGENTA, CYAN, YELLOW][x as usize]);
    }

    // Destination clipping on all sides keeps out-of-canvas pixels white.
    let record = emf_stretchdibits_record(-2, 0, 3, 2, 0, 0, 3, 2, &dib, 0, SRCCOPY);
    let file = emf_valid((0, 0, 3, 2), (0, 0, 3, 2), &[record]);
    let frame = decode_emf(&file).unwrap();
    for y in 0..2u32 {
        for x in 0..3u32 {
            let expected = if x == 0 {
                if y == 0 { BLUE } else { MAGENTA }
            } else {
                [255, 255, 255]
            };
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }
    let record = emf_stretchdibits_record(2, 1, 3, 2, 0, 0, 3, 2, &dib, 0, SRCCOPY);
    let file = emf_valid((0, 0, 3, 2), (0, 0, 3, 2), &[record]);
    let frame = decode_emf(&file).unwrap();
    assert_rgb_pixel(&frame, 2, 1, RED);
    assert_rgb_pixel(&frame, 0, 0, [255, 255, 255]);

    // Source sub-rectangle selection and fully off-canvas destinations.
    let record = emf_stretchdibits_record(0, 0, 2, 1, 1, 1, 2, 1, &dib, 0, SRCCOPY);
    let file = emf_valid((0, 0, 3, 1), (0, 0, 3, 1), &[record]);
    let frame = decode_emf(&file).unwrap();
    assert_rgb_pixel(&frame, 0, 0, CYAN);
    assert_rgb_pixel(&frame, 1, 0, MAGENTA);
    assert_rgb_pixel(&frame, 2, 0, [255, 255, 255]);

    let record = emf_stretchdibits_record(10, 10, 1, 1, 0, 0, 1, 1, &dib, 0, SRCCOPY);
    let file = emf_valid((0, 0, 2, 2), (0, 0, 2, 2), &[record]);
    let frame = decode_emf(&file).unwrap();
    assert_eq!(frame.rgba(), blank_canvas(2, 2).as_slice());

    // Negative header origin shifts world coordinates into canvas space.
    let one = wmf_one_pixel_dib(GREEN);
    let record = emf_stretchdibits_record(-4, -2, 1, 1, 0, 0, 1, 1, &one, 0, SRCCOPY);
    let file = emf_valid((-5, -3, 2, 3), (0, 0, 7, 6), &[record]);
    let frame = decode_emf(&file).unwrap();
    for y in 0..6u32 {
        for x in 0..7u32 {
            let expected = if (x, y) == (1, 1) { GREEN } else { [255, 255, 255] };
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }
}

#[test]
fn emf_bitblt_stretchblt_and_setdibitstodevice_compositing() {
    let dib = emf_three_color_dib();

    // BITBLT copies an unscaled source sub-rectangle.
    let record = emf_bitblt_record(1, 1, 2, 2, 1, 0, &dib, 0, SRCCOPY, IDENTITY);
    let file = emf_valid((0, 0, 3, 3), (0, 0, 3, 3), &[record]);
    let frame = decode_emf(&file).expect("bitblt decode");
    assert_rgb_pixel(&frame, 0, 0, [255, 255, 255]);
    assert_rgb_pixel(&frame, 1, 1, GREEN);
    assert_rgb_pixel(&frame, 2, 1, BLUE);
    assert_rgb_pixel(&frame, 1, 2, CYAN);
    assert_rgb_pixel(&frame, 2, 2, MAGENTA);
    assert_rgb_pixel(&frame, 0, 2, [255, 255, 255]);

    // STRETCHBLT scales nearest-neighbor.
    let record = emf_stretchblt_record(0, 0, 2, 3, 0, 0, 3, 2, &dib, 0, SRCCOPY, IDENTITY);
    let file = emf_valid((0, 0, 2, 3), (0, 0, 2, 3), &[record]);
    let frame = decode_emf(&file).expect("stretchblt decode");
    let expected = [
        [RED, GREEN],
        [RED, GREEN],
        [YELLOW, CYAN],
    ];
    for y in 0..3u32 {
        for x in 0..2u32 {
            assert_rgb_pixel(&frame, x, y, expected[y as usize][x as usize]);
        }
    }

    // SETDIBITSTODEVICE uses the signed lower-left source rectangle, unsigned
    // iStartScan/cScans, clamps bottom-up scanline bands, clips the source
    // rectangle, and draws at cxSrc by cySrc with source offsets.
    let row2 = [[10, 20, 30], [40, 50, 60], [70, 80, 90]];
    let tall = dib_24_bgr(
        3,
        3,
        &[RED, GREEN, BLUE, YELLOW, CYAN, MAGENTA, row2[0], row2[1], row2[2]],
    );
    // Starting at scan 1 with two scans and a lower-left source rectangle
    // (ySrc=0, cySrc=2) trims to one effective bottom-up row and clips the
    // visible 2x1 source rectangle (xSrc=1) to destination (0,0).
    let record = emf_setdibitstodevice_record(0, 0, 1, 0, 2, 2, &tall, 0, 1, 2);
    let file = emf_valid((0, 0, 4, 3), (0, 0, 4, 3), &[record]);
    let frame = decode_emf(&file).expect("setdibitstodevice decode");
    assert_eq!((frame.width(), frame.height()), (4, 3));
    for y in 0..3u32 {
        for x in 0..4u32 {
            let expected = match (x, y) {
                (0, 0) => row2[1],
                (1, 0) => row2[2],
                _ => [255, 255, 255],
            };
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }
    // A full bottom-up band with a lower-left source rectangle covering two
    // rows maps rows 1 and 2 to the top two destination rows.
    let record = emf_setdibitstodevice_record(0, 0, 1, 0, 2, 2, &tall, 0, 0, 3);
    let file = emf_valid((0, 0, 2, 2), (0, 0, 2, 2), &[record]);
    let frame = decode_emf(&file).expect("setdibitstodevice lower-left mapping");
    let expected = [[CYAN, MAGENTA], [row2[1], row2[2]]];
    for y in 0..2u32 {
        for x in 0..2u32 {
            assert_rgb_pixel(&frame, x, y, expected[y as usize][x as usize]);
        }
    }
    // Partial banded BitsSrc payloads are accepted for the effective band and
    // map through the effective bottom-up DIB rows.
    let band_dib = Dib {
        header: tall.header.clone(),
        bits: tall.bits[..24].to_vec(),
    };
    let record = emf_setdibitstodevice_record(0, 0, 0, 0, 2, 2, &band_dib, 0, 0, 3);
    let file = emf_valid((0, 0, 2, 2), (0, 0, 2, 2), &[record]);
    let frame = decode_emf(&file).expect("setdibitstodevice banded bits");
    assert_rgb_pixel(&frame, 0, 0, YELLOW);
    assert_rgb_pixel(&frame, 1, 0, CYAN);
    assert_rgb_pixel(&frame, 0, 1, row2[0]);
    assert_rgb_pixel(&frame, 1, 1, row2[1]);
    // Negative destination coordinates clip against the canvas.
    let record = emf_setdibitstodevice_record(-1, -1, 1, 0, 2, 2, &tall, 0, 0, 3);
    let file = emf_valid((0, 0, 3, 3), (0, 0, 3, 3), &[record]);
    let frame = decode_emf(&file).expect("setdibitstodevice negative destination");
    assert_rgb_pixel(&frame, 0, 0, row2[2]);
    assert_rgb_pixel(&frame, 1, 0, [255, 255, 255]);
    assert_rgb_pixel(&frame, 0, 1, [255, 255, 255]);
    // A negative source x coordinate clips the left source columns and shifts
    // the visible source rectangle right in destination space.
    let record = emf_setdibitstodevice_record(0, 0, -1, 0, 3, 2, &tall, 0, 0, 3);
    let file = emf_valid((0, 0, 3, 2), (0, 0, 3, 2), &[record]);
    let frame = decode_emf(&file).expect("setdibitstodevice negative source x");
    assert_rgb_pixel(&frame, 0, 0, [255, 255, 255]);
    assert_rgb_pixel(&frame, 1, 0, YELLOW);
    assert_rgb_pixel(&frame, 2, 0, CYAN);
    assert_rgb_pixel(&frame, 1, 1, row2[0]);
    assert_rgb_pixel(&frame, 2, 1, row2[1]);
    // Top-down DIBs keep the mapped src.y and clamp the effective band height
    // to the declared bitmap height.
    let top_down = dib_32_bgra(
        3,
        3,
        true,
        &[
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 0, 255],
            [0, 255, 255, 255],
            [255, 0, 255, 255],
            [10, 20, 30, 255],
            [40, 50, 60, 255],
            [70, 80, 90, 255],
        ],
    );
    let record = emf_setdibitstodevice_record(0, 0, 0, 0, 2, 2, &top_down, 0, 0, 4);
    let file = emf_valid((0, 0, 2, 2), (0, 0, 2, 2), &[record]);
    let frame = decode_emf(&file).expect("setdibitstodevice top-down");
    assert_rgb_pixel(&frame, 0, 0, row2[0]);
    assert_rgb_pixel(&frame, 1, 0, row2[1]);
    assert_rgb_pixel(&frame, 0, 1, [255, 255, 255]);
    assert_rgb_pixel(&frame, 1, 1, [255, 255, 255]);
    let record = emf_setdibitstodevice_record(0, 0, 0, 0, 1, 1, &top_down, 0, 2, 2);
    let file = emf_valid((0, 0, 1, 1), (0, 0, 1, 1), &[record]);
    let frame = decode_emf(&file).expect("setdibitstodevice top-down no-draw");
    assert_eq!(frame.rgba(), blank_canvas(1, 1).as_slice());
    // Zero scans, start scans past the bitmap height, source rectangles above
    // the band, and empty intersections are valid no-draw no-ops.
    for (y_src, start_scan, c_scans) in [
        (0i32, 0u32, 0u32),
        (0, 3, 1),
        (0, 2, 1),
        (2, 0, 1),
        (99, 1, 2),
        (4, 0, 1),
    ] {
        let record = emf_setdibitstodevice_record(
            0, 0, 0, y_src, 1, 1, &tall, 0, start_scan, c_scans,
        );
        let file = emf_valid((0, 0, 2, 2), (0, 0, 2, 2), &[record]);
        let frame = decode_emf(&file).expect("setdibitstodevice no-draw");
        assert_eq!(frame.rgba(), blank_canvas(2, 2).as_slice());
    }
    // Unsigned scan fields and extreme signed coordinates stay bounded and
    // clip without wrapping or panicking.
    let record = emf_setdibitstodevice_record(0, 0, 0, 0, 1, 1, &dib, 0, 0, u32::MAX);
    let file = emf_valid((0, 0, 1, 1), (0, 0, 1, 1), &[record]);
    let frame = decode_emf(&file).expect("setdibitstodevice unsigned cScans");
    assert_rgb_pixel(&frame, 0, 0, YELLOW);
    let record = emf_setdibitstodevice_record(
        i32::MIN,
        i32::MAX,
        0,
        0,
        1,
        1,
        &dib,
        0,
        0,
        1,
    );
    let file = emf_valid((0, 0, 1, 1), (0, 0, 1, 1), &[record]);
    let frame = decode_emf(&file).expect("setdibitstodevice extreme destination");
    assert_eq!(frame.rgba(), blank_canvas(1, 1).as_slice());

    // Multiple raster records composite in order.
    let first = emf_bitblt_record(0, 0, 2, 2, 0, 0, &dib, 0, SRCCOPY, IDENTITY);
    let second = emf_stretchblt_record(1, 1, 2, 1, 2, 1, 1, 1, &dib, 0, SRCCOPY, IDENTITY);
    let file = emf_valid((0, 0, 3, 2), (0, 0, 3, 2), &[first, second]);
    let frame = decode_emf(&file).unwrap();
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
    assert_rgb_pixel(&frame, 0, 1, YELLOW);
    assert_rgb_pixel(&frame, 1, 1, MAGENTA);
    assert_rgb_pixel(&frame, 2, 1, MAGENTA);
}

#[test]
fn emf_dib_layouts_decode_through_stretchdibits() {
    let one_bpp = dib_1bpp(2, 1, &[RED, BLUE], &[0, 1]);
    let frame = decode_emf_stretch(&one_bpp, 2, 1, 0, SRCCOPY).expect("1bpp DIB");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, BLUE);

    let mut palette16 = vec![[0u8; 3]; 16];
    palette16[0] = RED;
    palette16[1] = GREEN;
    palette16[2] = BLUE;
    palette16[3] = YELLOW;
    palette16[4] = CYAN;
    let core = dib_core_4bpp(4, 1, &palette16, &[0, 1, 2, 3]);
    let frame = decode_emf_stretch(&core, 4, 1, 0, SRCCOPY).expect("4bpp core DIB");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
    assert_rgb_pixel(&frame, 2, 0, BLUE);
    assert_rgb_pixel(&frame, 3, 0, YELLOW);

    let indexed = dib_8_indexed(2, 2, &[RED, GREEN, BLUE], &[0, 1, 2, 1]);
    let frame = decode_emf_stretch(&indexed, 2, 2, 0, SRCCOPY).expect("8bpp indexed DIB");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
    assert_rgb_pixel(&frame, 0, 1, BLUE);
    assert_rgb_pixel(&frame, 1, 1, GREEN);

    let pixels_555 = [0x7C00u16, 0x03E0, 0x001F, 0x7FFF, 0x0000, 0x4210];
    let bpp16 = dib_16_555(3, 2, &pixels_555);
    let frame = decode_emf_stretch(&bpp16, 3, 2, 0, SRCCOPY).expect("16bpp 555 DIB");
    for y in 0..2u32 {
        for x in 0..3u32 {
            let raw = u32::from(pixels_555[(y * 3 + x) as usize]);
            let expected = [
                scale_mask(raw, 0x7C00),
                scale_mask(raw, 0x03E0),
                scale_mask(raw, 0x001F),
            ];
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
    assert_rgb_pixel(&frame, 2, 0, BLUE);
    assert_rgb_pixel(&frame, 0, 1, [255, 255, 255]);

    let pixels_565 = [0xF800u16, 0x07E0, 0x001F, 0xFFFF];
    let bpp565 = dib_bitfields_16_565(2, 2, &pixels_565);
    let frame = decode_emf_stretch(&bpp565, 2, 2, 0, SRCCOPY).expect("16bpp 565 bitfields");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
    assert_rgb_pixel(&frame, 0, 1, BLUE);
    assert_rgb_pixel(&frame, 1, 1, [255, 255, 255]);

    let top_down = dib_32_bgra(
        2,
        2,
        true,
        &[
            [255, 0, 0, 255],
            [0, 255, 0, 10],
            [0, 0, 255, 128],
            [255, 255, 0, 0],
        ],
    );
    let frame = decode_emf_stretch(&top_down, 2, 2, 0, SRCCOPY).expect("32bpp top-down DIB");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
    assert_rgb_pixel(&frame, 0, 1, BLUE);
    assert_rgb_pixel(&frame, 1, 1, YELLOW);

    let v3 = dib_bitfields_32_v3(2, 1, &[0x80FF_0000, 0x4000_FF00]);
    let frame = decode_emf_stretch(&v3, 2, 1, 0, SRCCOPY).expect("32bpp V3 bitfields");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
}

#[test]
fn emf_alphablend_exact_integer_blending() {
    // Constant alpha 128 ignores the source DIB alpha byte.
    let source = [[0, 255, 0, 255], [255, 255, 0, 0]];
    let frame = emf_blend_over_background(&[RED, BLUE], &source, [0, 0, 128, 0]);
    assert_pixel(
        &frame,
        0,
        0,
        [
            blend_channel(0, 255, 128),
            blend_channel(255, 0, 128),
            blend_channel(0, 0, 128),
            255,
        ],
    );
    assert_pixel(
        &frame,
        1,
        0,
        [
            blend_channel(255, 0, 128),
            blend_channel(255, 0, 128),
            blend_channel(0, 255, 128),
            255,
        ],
    );

    // AC_SRC_ALPHA scales source alpha by the constant alpha.
    let frame = emf_blend_over_background(&[RED, BLUE], &source, [0, 0, 128, 1]);
    assert_pixel(
        &frame,
        0,
        0,
        [
            blend_channel(0, 255, 128),
            blend_channel(255, 0, 128),
            blend_channel(0, 0, 128),
            255,
        ],
    );
    assert_rgb_pixel(&frame, 1, 0, BLUE);

    // Source alpha 64 with constant 255 circles through (a*255+127)/255.
    let bg = [[100, 150, 200], [7, 8, 9]];
    let src = [[10, 200, 30, 64], [250, 1, 2, 0]];
    let frame = emf_blend_over_background(&bg, &src, [0, 0, 255, 1]);
    assert_pixel(
        &frame,
        0,
        0,
        [
            blend_channel(10, 100, 64),
            blend_channel(200, 150, 64),
            blend_channel(30, 200, 64),
            255,
        ],
    );
    assert_rgb_pixel(&frame, 1, 0, [7, 8, 9]);

    // Constant alpha 255 copies colors regardless of DIB alpha.
    let src = [[10, 20, 30, 0], [200, 100, 50, 7]];
    let frame = emf_blend_over_background(&bg, &src, [0, 0, 255, 0]);
    assert_rgb_pixel(&frame, 0, 0, [10, 20, 30]);
    assert_rgb_pixel(&frame, 1, 0, [200, 100, 50]);

    // Constant alpha 0 leaves the destination unchanged.
    let frame = emf_blend_over_background(&bg, &src, [0, 0, 0, 0]);
    assert_rgb_pixel(&frame, 0, 0, bg[0]);
    assert_rgb_pixel(&frame, 1, 0, bg[1]);

    // Rounding matches the documented integer formula at boundary values.
    let frame = emf_blend_over_background(
        &[[0, 0, 0], [254, 254, 254]],
        &[[255, 255, 255, 255], [1, 1, 1, 255]],
        [0, 0, 127, 0],
    );
    assert_rgb_pixel(&frame, 0, 0, [127, 127, 127]);
    let frame = emf_blend_over_background(
        &[[0, 0, 0], [254, 254, 254]],
        &[[255, 255, 255, 255], [1, 1, 1, 255]],
        [0, 0, 128, 1],
    );
    assert_rgb_pixel(&frame, 0, 0, [128, 128, 128]);
    assert_rgb_pixel(
        &frame,
        1,
        0,
        [
            blend_channel(1, 254, 128),
            blend_channel(1, 254, 128),
            blend_channel(1, 254, 128),
        ],
    );
}

fn emf_single_record_file(record: Vec<u8>, width: i32, height: i32) -> Vec<u8> {
    emf_valid((0, 0, width, height), (0, 0, width, height), &[record])
}

#[test]
fn emf_raster_record_errors_unsupported_and_validation() {
    for (record_type, name) in [
        (81u32, "EMR_STRETCHDIBITS"),
        (80, "EMR_SETDIBITSTODEVICE"),
        (76, "EMR_BITBLT"),
        (77, "EMR_STRETCHBLT"),
        (114, "EMR_ALPHABLEND"),
    ] {
        let file = emf_valid((0, 0, 1, 1), (0, 0, 1, 1), &[emf_record(record_type, 8)]);
        expect_decode(
            decode_emf(&file),
            &format!("{name} record is truncated"),
        );
    }

    let dib1 = wmf_one_pixel_dib([1, 2, 3]);
    let dib3 = emf_three_color_dib();
    let tall = dib_24_bgr(
        3,
        3,
        &[
            RED, GREEN, BLUE, YELLOW, CYAN, MAGENTA, [10, 20, 30], [40, 50, 60], [70, 80, 90],
        ],
    );
    let dib32 = dib_32_bgra(1, 1, false, &[[10, 20, 30, 128]]);

    // Unsupported ROPs and color usage.
    expect_unsupported(decode_emf_stretch(&dib1, 1, 1, 0, 0x00F0_0021), "SRCCOPY");
    expect_unsupported(decode_emf_stretch(&dib1, 1, 1, 1, SRCCOPY), "DIB_RGB_COLORS");
    expect_unsupported(decode_emf_stretch(&dib1, 1, 1, 2, SRCCOPY), "DIB_RGB_COLORS");

    // Non-identity source transforms on every transformed raster record.
    for index in [0usize, 1, 2, 3, 4, 5] {
        let mut transform = IDENTITY;
        transform[index] = 0x4000_0000;
        let record = emf_bitblt_record(0, 0, 1, 1, 0, 0, &dib1, 0, SRCCOPY, transform);
        expect_unsupported(
            decode_emf(&emf_single_record_file(record, 1, 1)),
            "EMR_BITBLT source transform is not the identity transform",
        );
    }
    let record = emf_stretchblt_record(
        0,
        0,
        1,
        1,
        0,
        0,
        1,
        1,
        &dib1,
        0,
        SRCCOPY,
        [0x3F80_0000, 0, 0, 0x3F80_0000, 1, 0],
    );
    expect_unsupported(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_STRETCHBLT source transform is not the identity transform",
    );
    let record = emf_alphablend_record(
        0,
        0,
        1,
        1,
        0,
        0,
        1,
        1,
        &dib32,
        0,
        [0, 0, 255, 1],
        [0x3F80_0000, 0, 0, 0x3F80_0000, 1, 0],
    );
    expect_unsupported(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_ALPHABLEND source transform is not the identity transform",
    );

    let record = emf_bitblt_record(0, 0, 1, 1, 0, 0, &dib1, 0, 0x00F0_0021, IDENTITY);
    expect_unsupported(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_BITBLT ROP 0x00F00021 is not supported",
    );
    let record = emf_bitblt_record(0, 0, 1, 1, 0, 0, &dib1, 1, SRCCOPY, IDENTITY);
    expect_unsupported(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_BITBLT source color usage 1",
    );
    let record = emf_stretchblt_record(0, 0, 1, 1, 0, 0, 1, 1, &dib1, 0, 0, IDENTITY);
    expect_unsupported(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_STRETCHBLT ROP 0x00000000 is not supported",
    );
    let record = emf_stretchblt_record(0, 0, 1, 1, 0, 0, 1, 1, &dib1, 3, SRCCOPY, IDENTITY);
    expect_unsupported(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_STRETCHBLT source color usage 3",
    );
    let record = emf_alphablend_record(0, 0, 1, 1, 0, 0, 1, 1, &dib1, 1, [0, 0, 255, 0], IDENTITY);
    expect_unsupported(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_ALPHABLEND source color usage 1",
    );

    // ALPHABLEND field validation.
    let record = emf_alphablend_record(0, 0, 1, 1, 0, 0, 1, 1, &dib32, 0, [1, 0, 255, 0], IDENTITY);
    expect_unsupported(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "blend operation 1 is not supported",
    );
    let record = emf_alphablend_record(0, 0, 1, 1, 0, 0, 1, 1, &dib32, 0, [0, 1, 255, 0], IDENTITY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "blend flags must be 0, got 1",
    );
    let record = emf_alphablend_record(0, 0, 1, 1, 0, 0, 1, 1, &dib32, 0, [0, 0, 255, 2], IDENTITY);
    expect_unsupported(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "alpha format 2 is not supported",
    );
    let record = emf_alphablend_record(0, 0, 1, 1, 0, 0, 1, 1, &dib1, 0, [0, 0, 255, 1], IDENTITY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "ac_src_alpha requires a 32-bit source dib, got 24-bit",
    );
    let record = emf_alphablend_record(0, 0, 0, 1, 0, 0, 1, 1, &dib32, 0, [0, 0, 255, 1], IDENTITY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_ALPHABLEND destination dimensions must be positive",
    );
    let record = emf_alphablend_record(0, 0, 1, 1, 0, 0, 1, 0, &dib32, 0, [0, 0, 255, 1], IDENTITY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_ALPHABLEND source dimensions must be positive",
    );
    let record = emf_alphablend_record(0, 0, 1, 1, 1, 0, 1, 1, &dib32, 0, [0, 0, 255, 1], IDENTITY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "source rectangle exceeds bitmap dimensions",
    );
    // Constant-alpha blend with a 24-bit DIB is valid.
    let record = emf_alphablend_record(0, 0, 1, 1, 0, 0, 1, 1, &dib1, 0, [0, 0, 255, 0], IDENTITY);
    let frame = decode_emf(&emf_single_record_file(record, 1, 1)).expect("24-bit constant alpha");
    assert_rgb_pixel(&frame, 0, 0, [1, 2, 3]);

    // Destination dimension checks.
    let record = emf_bitblt_record(0, 0, 0, 1, 0, 0, &dib1, 0, SRCCOPY, IDENTITY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_BITBLT destination dimensions must be positive",
    );
    let record = emf_bitblt_record(0, 0, 1, -1, 0, 0, &dib1, 0, SRCCOPY, IDENTITY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_BITBLT destination dimensions must be positive",
    );
    let record = emf_stretchblt_record(0, 0, 0, 1, 0, 0, 1, 1, &dib1, 0, SRCCOPY, IDENTITY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_STRETCHBLT destination dimensions must be positive",
    );
    let record = emf_stretchblt_record(0, 0, 1, 1, 0, 0, 0, 1, &dib1, 0, SRCCOPY, IDENTITY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_STRETCHBLT source dimensions must be positive",
    );
    let record = emf_stretchblt_record(0, 0, 1, 1, 0, 0, 1, 1, &dib3, 0, SRCCOPY, IDENTITY);
    let frame = decode_emf(&emf_single_record_file(record, 1, 1)).unwrap();
    assert_rgb_pixel(&frame, 0, 0, RED);

    let record = emf_stretchdibits_record(0, 0, 1, 1, 0, 0, 0, 1, &dib1, 0, SRCCOPY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_STRETCHDIBITS source and destination dimensions must be nonzero",
    );
    let record = emf_stretchdibits_record(0, 0, 1, 1, -1, 0, 1, 1, &dib1, 0, SRCCOPY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "source rectangle starts outside the bitmap",
    );
    let record = emf_stretchdibits_record(0, 0, 1, 1, 1, 0, 1, 1, &dib1, 0, SRCCOPY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "source rectangle exceeds bitmap dimensions",
    );
    let record = emf_bitblt_record(0, 0, 2, 1, 0, 0, &dib1, 0, SRCCOPY, IDENTITY);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "source rectangle exceeds bitmap dimensions",
    );

    // SETDIBITSTODEVICE validation.
    for (cx_src, cy_src) in [(0i32, 1i32), (1, 0), (-1, 1), (1, -1)] {
        let record =
            emf_setdibitstodevice_record(0, 0, 0, 0, cx_src, cy_src, &dib1, 0, 0, 1);
        expect_decode(
            decode_emf(&emf_single_record_file(record, 1, 1)),
            "EMR_SETDIBITSTODEVICE source rectangle must have positive dimensions",
        );
    }
    let record = emf_setdibitstodevice_record(0, 0, 0, 0, 1, 1, &dib1, 1, 0, 1);
    expect_unsupported(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_SETDIBITSTODEVICE source color usage 1 is not supported (only DIB_RGB_COLORS 0)",
    );
    // Zero scans, start scans past the bitmap height, and source rectangles
    // that clip to nothing are valid no-draw records with valid full bits.
    let record = emf_setdibitstodevice_record(0, 0, 0, 0, 1, 1, &dib1, 0, 0, 0);
    let frame = decode_emf(&emf_single_record_file(record, 1, 1))
        .expect("setdibitstodevice zero scans");
    assert_eq!(frame.rgba(), blank_canvas(1, 1).as_slice());
    let record = emf_setdibitstodevice_record(0, 0, 0, 0, 1, 1, &dib1, 0, 1, 1);
    let frame = decode_emf(&emf_single_record_file(record, 1, 1))
        .expect("setdibitstodevice start past height");
    assert_eq!(frame.rgba(), blank_canvas(1, 1).as_slice());
    let record = emf_setdibitstodevice_record(0, 0, 2, 0, 1, 1, &dib1, 0, 0, 1);
    let frame = decode_emf(&emf_single_record_file(record, 1, 1))
        .expect("setdibitstodevice clipped source");
    assert_eq!(frame.rgba(), blank_canvas(1, 1).as_slice());
    let record = emf_setdibitstodevice_record(3, 3, 0, 0, 1, 1, &dib1, 0, 0, 1);
    let frame = decode_emf(&emf_single_record_file(record, 1, 1))
        .expect("setdibitstodevice clipped destination");
    assert_eq!(frame.rgba(), blank_canvas(1, 1).as_slice());
    // No-draw records still require the full bitmap payload.
    let mut record = emf_setdibitstodevice_record(0, 0, 0, 0, 1, 1, &dib1, 0, 0, 0);
    put_u32_at(&mut record, 60, 2);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_SETDIBITSTODEVICE source DIB bits size 2 does not match the expected 0 band bytes (0 scanline(s)) or full bitmap 4 bytes",
    );
    // Full-size and effective-band BitsSrc sizes are accepted; other sizes are
    // rejected with the expected band and full sizes.
    let base = emf_setdibitstodevice_record(0, 0, 0, 0, 1, 1, &dib1, 0, 0, 1);
    let mut record = base.clone();
    put_u32_at(&mut record, 60, 2);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 1, 1)),
        "EMR_SETDIBITSTODEVICE source DIB bits size 2 does not match the expected 4 bytes",
    );
    let base = emf_setdibitstodevice_record(0, 0, 0, 0, 1, 1, &tall, 0, 0, 2);
    let mut record = base.clone();
    put_u32_at(&mut record, 60, 20);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 3, 2)),
        "EMR_SETDIBITSTODEVICE source DIB bits size 20 does not match the expected 12 band bytes (1 scanline(s)) or full bitmap 36 bytes",
    );
    let mut record = base.clone();
    put_u32_at(&mut record, 60, 32);
    expect_decode(
        decode_emf(&emf_single_record_file(record, 3, 2)),
        "EMR_SETDIBITSTODEVICE source DIB bits size 32 does not match the expected 12 band bytes (1 scanline(s)) or full bitmap 36 bytes",
    );
    // SETDIBITSTODEVICE source DIB offset and size validation.
    for (field_offset, value, needle) in [
        (48u32, 72u32, "source DIB range overlaps the fixed record header"),
        (56, 72, "source DIB range overlaps the fixed record header"),
        (52, 0xFFFF_FFF0, "source DIB range exceeds the record bounds"),
        (60, 0x8000_0000, "source DIB range exceeds the record bounds"),
        (52, 0, "source DIB header and bits sizes must be nonzero"),
        (60, 0, "source DIB header and bits sizes must be nonzero"),
    ] {
        let mut record = base.clone();
        put_u32_at(&mut record, field_offset as usize, value);
        expect_decode(
            decode_emf(&emf_single_record_file(record, 3, 2)),
            &format!("EMR_SETDIBITSTODEVICE {needle}"),
        );
    }
    let mut overlap = base.clone();
    put_u32_at(&mut overlap, 52, 44);
    expect_decode(
        decode_emf(&emf_single_record_file(overlap, 3, 2)),
        "EMR_SETDIBITSTODEVICE source DIB header and bits ranges overlap",
    );
    let mut sized = base.clone();
    sized.extend_from_slice(&[0u8; 4]);
    let sized_len = sized.len() as u32;
    put_u32_at(&mut sized, 4, sized_len);
    put_u32_at(&mut sized, 56, 120);
    put_u32_at(&mut sized, 52, 44);
    expect_decode(
        decode_emf(&emf_single_record_file(sized, 3, 2)),
        "EMR_SETDIBITSTODEVICE source DIB header size 44 does not match the complete header and palette size 40",
    );

    // EMR_STRETCHDIBITS source DIB offset and size validation.
    let base = emf_stretchdibits_record(0, 0, 1, 1, 0, 0, 1, 1, &dib1, 0, SRCCOPY);
    for (field_offset, value, needle) in [
        (52u32, 0u32, "header and bits sizes must be nonzero"),
        (60, 0, "header and bits sizes must be nonzero"),
        (48, 76, "range overlaps the fixed record header"),
        (56, 76, "range overlaps the fixed record header"),
        (52, 0xFFFF_FFF0, "range exceeds the record bounds"),
        (60, 0x8000_0000, "range exceeds the record bounds"),
    ] {
        let mut record = base.clone();
        put_u32_at(&mut record, field_offset as usize, value);
        expect_decode(
            decode_emf(&emf_single_record_file(record, 1, 1)),
            needle,
        );
    }
    let mut overlap = base.clone();
    put_u32_at(&mut overlap, 52, 44);
    expect_decode(
        decode_emf(&emf_single_record_file(overlap, 1, 1)),
        "source DIB header and bits ranges overlap",
    );
    let mut sized = base.clone();
    sized.extend_from_slice(&[0u8; 4]);
    put_u32_at(&mut sized, 4, 128);
    put_u32_at(&mut sized, 56, 124);
    put_u32_at(&mut sized, 52, 44);
    expect_decode(
        decode_emf(&emf_single_record_file(sized, 1, 1)),
        "source DIB header size 44 does not match the complete header and palette size 40",
    );
    let mut bad_bits = base.clone();
    put_u32_at(&mut bad_bits, 60, 2);
    expect_decode(
        decode_emf(&emf_single_record_file(bad_bits, 1, 1)),
        "source DIB bits size 2 does not match the expected 4 bytes",
    );
}

#[test]
fn emf_dib_validation_and_unsupported_errors() {
    let out_of_range = dib_8_indexed(1, 1, &[RED], &[1]);
    expect_decode(
        decode_emf_stretch(&out_of_range, 1, 1, 0, SRCCOPY),
        "bitmap palette index 1 is out of range",
    );
    let out_of_range_1 = dib_1bpp(1, 1, &[RED], &[1]);
    expect_decode(
        decode_emf_stretch(&out_of_range_1, 1, 1, 0, SRCCOPY),
        "bitmap palette index 1 is out of range",
    );

    let base24 = dib_24_bgr(1, 1, &[RED]);
    let mut header = base24.header.clone();
    put_u16_at(&mut header, 12, 2);
    let dib = Dib {
        header,
        bits: base24.bits.clone(),
    };
    expect_decode(
        decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY),
        "bitmap planes must be 1, got 2",
    );

    let mut core = vec![0u8; 12];
    put_u32_at(&mut core, 0, 12);
    put_u16_at(&mut core, 4, 1);
    put_u16_at(&mut core, 6, 1);
    put_u16_at(&mut core, 8, 2);
    put_u16_at(&mut core, 10, 4);
    let dib = Dib {
        header: core,
        bits: vec![0u8; 4],
    };
    expect_decode(
        decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY),
        "bitmap planes must be 1, got 2",
    );

    let mut core = vec![0u8; 12];
    put_u32_at(&mut core, 0, 12);
    put_u16_at(&mut core, 4, 0);
    put_u16_at(&mut core, 6, 1);
    put_u16_at(&mut core, 8, 1);
    put_u16_at(&mut core, 10, 4);
    let dib = Dib {
        header: core,
        bits: vec![0u8; 4],
    };
    expect_decode(
        decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY),
        "bitmap dimensions must be positive",
    );

    let mut core24 = vec![0u8; 12];
    put_u32_at(&mut core24, 0, 12);
    put_u16_at(&mut core24, 4, 2);
    put_u16_at(&mut core24, 6, 1);
    put_u16_at(&mut core24, 8, 1);
    put_u16_at(&mut core24, 10, 24);
    let dib = Dib {
        header: core24,
        bits: vec![0, 0, 255, 255, 0, 0, 0, 0],
    };
    let frame = decode_emf_stretch(&dib, 2, 1, 0, SRCCOPY).expect("24bpp core DIB");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, BLUE);

    for (bit_count, needle) in [
        (3u16, "invalid bitmap bit depth 3"),
        (64, "invalid bitmap bit depth 64"),
        (0, "bit depth 0 requires a compressed dib format that is not supported"),
    ] {
        let dib = Dib {
            header: info_header_40(1, 1, bit_count, 0, 4, 0),
            bits: vec![0u8; 4],
        };
        expect_decode(decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY), needle);
    }

    for compression in [1u32, 2, 4, 5, 6, 11] {
        let dib = Dib {
            header: info_header_40(1, 1, 8, compression, 4, 0),
            bits: vec![0u8; 4],
        };
        expect_unsupported(
            decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY),
            &format!("bitmap compression {compression} is not supported"),
        );
    }
    for bit_count in [8u16, 24] {
        let dib = Dib {
            header: info_header_40(1, 1, bit_count, 3, 4, 0),
            bits: vec![0u8; 4],
        };
        expect_decode(
            decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY),
            &format!("BI_BITFIELDS requires 16- or 32-bit pixels, got {bit_count}"),
        );
    }

    let base565 = dib_bitfields_16_565(1, 1, &[0xF800]);
    let with_mask = |offset: usize, mask: u32| {
        let mut header = base565.header.clone();
        put_u32_at(&mut header, offset, mask);
        Dib {
            header,
            bits: base565.bits.clone(),
        }
    };
    expect_decode(
        decode_emf_stretch(&with_mask(40, 0), 1, 1, 0, SRCCOPY),
        "bitmap red mask must not be zero",
    );
    expect_decode(
        decode_emf_stretch(&with_mask(44, 0), 1, 1, 0, SRCCOPY),
        "bitmap green mask must not be zero",
    );
    expect_decode(
        decode_emf_stretch(&with_mask(48, 0), 1, 1, 0, SRCCOPY),
        "bitmap blue mask must not be zero",
    );
    expect_decode(
        decode_emf_stretch(&with_mask(40, 0x1_F800), 1, 1, 0, SRCCOPY),
        "bitmap red mask exceeds the 16-bit pixel width",
    );
    expect_decode(
        decode_emf_stretch(&with_mask(44, 0x0500), 1, 1, 0, SRCCOPY),
        "bitmap green mask is not contiguous",
    );
    expect_decode(
        decode_emf_stretch(&with_mask(48, 0x8001), 1, 1, 0, SRCCOPY),
        "bitmap blue mask is not contiguous",
    );
    let mut overlap_header = base565.header.clone();
    put_u32_at(&mut overlap_header, 40, 0xFF00);
    put_u32_at(&mut overlap_header, 44, 0xF000);
    put_u32_at(&mut overlap_header, 48, 0x000F);
    let overlap = Dib {
        header: overlap_header,
        bits: base565.bits.clone(),
    };
    expect_decode(
        decode_emf_stretch(&overlap, 1, 1, 0, SRCCOPY),
        "bitmap channel masks overlap",
    );

    let base_v3 = dib_bitfields_32_v3(1, 1, &[0x0000_00FF]);
    let with_alpha = |mask: u32| {
        let mut header = base_v3.header.clone();
        put_u32_at(&mut header, 52, mask);
        Dib {
            header,
            bits: base_v3.bits.clone(),
        }
    };
    let frame = decode_emf_stretch(&with_alpha(0), 1, 1, 0, SRCCOPY).expect("zero alpha mask");
    assert_rgb_pixel(&frame, 0, 0, BLUE);
    expect_decode(
        decode_emf_stretch(&with_alpha(0x8000_0001), 1, 1, 0, SRCCOPY),
        "bitmap alpha mask is not contiguous",
    );
    expect_decode(
        decode_emf_stretch(&with_alpha(0x00FF_0000), 1, 1, 0, SRCCOPY),
        "bitmap alpha mask overlaps color masks",
    );
    expect_decode(
        decode_emf_stretch(&with_alpha(0x0000_0003), 1, 1, 0, SRCCOPY),
        "bitmap alpha mask overlaps color masks",
    );

    for header_size in [52usize, 56, 108, 124] {
        let mut header = info_header_40(1, 1, 24, 0, 4, 0);
        header.resize(header_size, 0);
        put_u32_at(&mut header, 0, header_size as u32);
        let dib = Dib {
            header,
            bits: base24.bits.clone(),
        };
        let frame = decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY).expect("extended DIB header");
        assert_rgb_pixel(&frame, 0, 0, RED);
    }

    for bad_header in [8usize, 16, 44, 128] {
        let mut header = vec![0u8; bad_header];
        put_u32_at(&mut header, 0, bad_header as u32);
        let dib = Dib {
            header,
            bits: vec![0u8; 4],
        };
        expect_decode(
            decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY),
            &format!("invalid bitmap header size {bad_header}"),
        );
    }

    let mut header = vec![0u8; 20];
    put_u32_at(&mut header, 0, 40);
    let dib = Dib {
        header,
        bits: vec![0u8; 4],
    };
    expect_decode(
        decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY),
        "truncated bitmap header (need 40 bytes, got 20)",
    );

    let mut header = info_header_40(1, 1, 8, 0, 4, 256);
    header.extend_from_slice(&[0u8; 4]);
    let dib = Dib {
        header,
        bits: vec![0u8; 4],
    };
    expect_decode(
        decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY),
        "truncated bitmap color table (need 1064 bytes, got 44)",
    );
    let dib = Dib {
        header: info_header_40(1, 1, 8, 0, 4, 257),
        bits: vec![0u8; 4],
    };
    expect_decode(
        decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY),
        "invalid bitmap color table size 257 for 8-bit pixels",
    );
    let dib = Dib {
        header: info_header_40(1, 1, 24, 0, 4, 257),
        bits: vec![0u8; 4],
    };
    expect_decode(
        decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY),
        "bitmap color table size 257 exceeds 256 entries",
    );

    for (header, needle) in [
        (
            info_header_40(0, 1, 24, 0, 4, 0),
            "bitmap width 0 must be positive",
        ),
        (
            info_header_40(-3, 1, 24, 0, 4, 0),
            "bitmap width -3 must be positive",
        ),
        (
            info_header_40(1, 0, 24, 0, 4, 0),
            "invalid bitmap height 0",
        ),
        (
            info_header_40(1, i32::MIN, 24, 0, 4, 0),
            "invalid bitmap height -2147483648",
        ),
    ] {
        let dib = Dib {
            header,
            bits: vec![0u8; 4],
        };
        expect_decode(decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY), needle);
    }

    let dib = Dib {
        header: info_header_40(16_385, 1, 32, 0, 4, 0),
        bits: vec![0u8; 4],
    };
    expect_unsupported(decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY), "side limit");
    let dib = Dib {
        header: info_header_40(16_384, 4_097, 32, 0, 0, 0),
        bits: vec![0u8; 4],
    };
    expect_unsupported(decode_emf_stretch(&dib, 1, 1, 0, SRCCOPY), "pixel limit");
}

#[test]
fn wmf_placeable_header_and_canvas_validation() {
    let dib = emf_three_color_dib();
    let one_pixel = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 1, 1, &wmf_one_pixel_dib(GREEN));

    // A nonzero placeable origin does not shift raster coordinates; the
    // placeable width and height define the canvas.
    let file = wmf_valid(Some((-5, -3, 7, 9)), std::slice::from_ref(&one_pixel));
    let frame = decode_wmf(&file).expect("placeable WMF");
    assert_eq!((frame.width(), frame.height()), (12, 12));
    assert_rgb_pixel(&frame, 0, 0, GREEN);
    assert_rgb_pixel(&frame, 11, 11, [255, 255, 255]);
    assert_wmf_probe(&file, 12, 12);

    // Without a placeable header the canvas comes from the maximum positive
    // destination extents; negative extents are ignored.
    let off_canvas = wmf_stretchdib_record(SRCCOPY, 0, -4, -4, 1, 1, 0, 0, 1, 1, &dib);
    let visible = wmf_stretchdib_record(SRCCOPY, 0, 2, 1, 2, 2, 1, 0, 2, 2, &dib);
    let extent_file = wmf_valid(None, &[off_canvas, visible]);
    let frame = decode_wmf(&extent_file).expect("extent-derived WMF");
    assert_eq!((frame.width(), frame.height()), (4, 3));
    for y in 0..3u32 {
        for x in 0..4u32 {
            let expected = match (x, y) {
                (2, 1) => GREEN,
                (3, 1) => BLUE,
                (2, 2) => CYAN,
                (3, 2) => MAGENTA,
                _ => [255, 255, 255],
            };
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }
    assert_wmf_probe(&extent_file, 4, 3);

    // The placeable rectangle wins over larger raster destination extents.
    let clipped_by_placeable = wmf_stretchdib_record(SRCCOPY, 0, 5, 5, 1, 1, 0, 0, 1, 1, &dib);
    let file = wmf_valid(Some((0, 0, 2, 2)), &[clipped_by_placeable]);
    let frame = decode_wmf(&file).expect("placeable clips raster");
    assert_eq!(frame.rgba(), blank_canvas(2, 2).as_slice());

    // Empty positive extents are a decode error.
    let negative_only = wmf_stretchdib_record(SRCCOPY, 0, -5, -5, 1, 1, 0, 0, 1, 1, &dib);
    expect_decode(
        decode_wmf(&wmf_valid(None, &[negative_only])),
        "wmf raster destination extents are empty",
    );

    // Truncated and malformed placeable headers.
    expect_decode(decode_wmf(&[0u8; 17]), "truncated wmf header");
    let mut short_placeable = vec![0u8; 20];
    put_u32_at(&mut short_placeable, 0, 0x9AC6_CDD7);
    expect_decode(
        decode_wmf(&short_placeable),
        "truncated wmf placeable header",
    );
    for bounds in [(0, 0, 0, 1), (0, 0, -3, 1), (0, 0, 1, 0), (3, 2, 1, 8)] {
        let file = wmf_valid(Some(bounds), std::slice::from_ref(&one_pixel));
        expect_decode(
            decode_wmf(&file),
            "placeable bounding rectangle must have positive width and height",
        );
    }
    let mut bad_reserved = wmf_valid(Some((0, 0, 1, 1)), std::slice::from_ref(&one_pixel));
    put_u32_at(&mut bad_reserved, 16, 7);
    expect_decode(
        decode_wmf(&bad_reserved),
        "placeable reserved field must be 0, got 7",
    );
    let mut bad_checksum = wmf_valid(Some((0, 0, 1, 1)), std::slice::from_ref(&one_pixel));
    let stored_checksum = get_u16_at(&bad_checksum, 20);
    put_u16_at(&mut bad_checksum, 20, stored_checksum ^ 1);
    expect_decode(decode_wmf(&bad_checksum), "placeable checksum");
    let mut truncated_standard = wmf_placeable(0, 0, 1, 1);
    truncated_standard.extend_from_slice(&[0u8; 10]);
    expect_decode(
        decode_wmf(&truncated_standard),
        "truncated wmf standard header",
    );

    // Type 2 records are accepted; invalid standard headers are rejected.
    let dib1 = wmf_one_pixel_dib(YELLOW);
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 1, 1, &dib1);
    let region = wmf_region(std::slice::from_ref(&record), true);
    let type2 = wmf_raw(None, 2, 0x0300, &region, None, 0);
    let frame = decode_wmf(&type2).expect("type 2 WMF");
    assert_rgb_pixel(&frame, 0, 0, YELLOW);
    assert_wmf_probe(&type2, 1, 1);
    for bad_type in [0u16, 3, 0xFFFF] {
        let file = wmf_raw(None, bad_type, 0x0300, &region, None, 0);
        expect_decode(
            decode_wmf(&file),
            &format!("standard header type must be 1 or 2, got {bad_type}"),
        );
    }

    let mut bad_words = wmf_simple(RED);
    put_u16_at(&mut bad_words, 22 + 2, 8);
    expect_decode(
        decode_wmf(&bad_words),
        "standard header size must be 9 words, got 8",
    );
    let aldus = wmf_raw(None, 1, 0x0100, &region, None, 0);
    expect_unsupported(
        decode_wmf(&aldus),
        "WMF version 0x0100 (Aldus DIB) is not supported",
    );
    let bad_version = wmf_raw(None, 1, 0x0200, &region, None, 0);
    expect_decode(
        decode_wmf(&bad_version),
        "invalid WMF standard header version 0x0200",
    );

    let region_words = (region.len() / 2) as i64;
    let undersized = wmf_raw(None, 1, 0x0300, &region, None, -(region_words + 1));
    expect_decode(
        decode_wmf(&undersized),
        "WMF declared size 8 words is smaller than the 9-word header",
    );
    let extra_word = wmf_raw(None, 1, 0x0300, &region, None, 1);
    expect_decode(
        decode_wmf(&extra_word),
        "does not match file length",
    );
    let placeable_extra_word = wmf_raw(
        Some(wmf_placeable(0, 0, 1, 1)),
        1,
        0x0300,
        &region,
        None,
        1,
    );
    expect_decode(
        decode_wmf(&placeable_extra_word),
        "does not match file length",
    );

    let eof_only = wmf_region(&[], true);
    let small_max = wmf_raw(None, 1, 0x0300, &eof_only, Some(2), 0);
    expect_decode(
        decode_wmf(&small_max),
        "MaxRecord must be at least 3 words, got 2",
    );
    let big_max = wmf_raw(None, 1, 0x0300, &eof_only, Some(4), 0);
    expect_decode(
        decode_wmf(&big_max),
        "MaxRecord 4 words exceeds the 6-byte record area",
    );

    // Objects and Members header fields are ignored.
    let mut ignored_fields = wmf_simple(BLUE);
    put_u16_at(&mut ignored_fields, 22 + 10, 99);
    put_u16_at(&mut ignored_fields, 22 + 16, 5);
    let frame = decode_wmf(&ignored_fields).expect("ignored header members");
    assert_rgb_pixel(&frame, 0, 0, BLUE);
    assert_wmf_probe(&ignored_fields, 1, 1);

    // Extent-derived pixel limit (the side limit and placeable limits are
    // covered by the roundtrip/limits test above).
    let huge_extent = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 16_384, 4_097, 0, 0, 1, 1, &dib1);
    let file = wmf_valid(None, &[huge_extent]);
    expect_unsupported(decode_wmf(&file), "pixel limit");
}

#[test]
fn wmf_record_scan_validation_noops_and_unsupported() {
    let dib = wmf_one_pixel_dib([1, 2, 3]);
    let raster = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 1, 1, &dib);

    // Record sizes below 3 words or above MaxRecord.
    let mut tiny = vec![0u8; 4];
    put_u32_at(&mut tiny, 0, 2);
    let region = wmf_region(&[tiny], true);
    let file = wmf_raw(None, 1, 0x0300, &region, None, 0);
    expect_decode(
        decode_wmf(&file),
        "wmf record size must be at least 3 words, got 2",
    );

    let oversized = wmf_function_record(0x0001, 4);
    let region = wmf_region(&[oversized], true);
    let file = wmf_raw(None, 1, 0x0300, &region, Some(3), 0);
    expect_decode(
        decode_wmf(&file),
        "wmf record size 4 words exceeds maxrecord 3",
    );

    // A record that declares more bytes than remain in the file.
    let mut region = wmf_function_record(0x0001, 3);
    let mut partial = vec![0u8; 6];
    put_u32_at(&mut partial, 0, 6);
    region.extend_from_slice(&partial);
    let file = wmf_raw(None, 1, 0x0300, &region, Some(6), 0);
    expect_decode(
        decode_wmf(&file),
        "truncated wmf record (declared 12 bytes)",
    );

    // Missing, malformed, and trailing-data EOF records.
    let region = wmf_region(std::slice::from_ref(&raster), false);
    let file = wmf_raw(None, 1, 0x0300, &region, None, 0);
    expect_decode(decode_wmf(&file), "wmf is missing its meta_eof record");

    let mut region = wmf_region(std::slice::from_ref(&raster), true);
    region.extend_from_slice(&wmf_eof_bytes());
    let file = wmf_raw(None, 1, 0x0300, &region, None, 0);
    expect_decode(
        decode_wmf(&file),
        "wmf contains data after the meta_eof record",
    );

    let file = wmf_valid(
        Some((0, 0, 1, 1)),
        &[wmf_function_record(0x0000, 4), raster.clone()],
    );
    expect_decode(
        decode_wmf(&file),
        "meta_eof recordsize must be 3 words, got 4",
    );
    let file = wmf_valid(Some((0, 0, 1, 1)), &[wmf_function_record(0x0100, 3)]);
    expect_unsupported(
        decode_wmf(&file),
        "WMF record function 0x0100 (META_EOF) is not supported",
    );

    // Unsupported non-raster records report the function name; the dispatch
    // uses the low byte, so high-byte bits on no-op functions are ignored.
    for (function, name) in [
        (0x0022u16, "META_BITBLT"),
        (0x001Bu16, "META_RECTANGLE"),
        (0x0023, "META_STRETCHBLT"),
        (0x0018, "META_ELLIPSE"),
        (0x0055, "unrecognized function"),
    ] {
        let file = wmf_valid(Some((0, 0, 1, 1)), &[wmf_function_record(function, 3)]);
        expect_unsupported(
            decode_wmf(&file),
            &format!("WMF record function 0x{function:04X} ({name}) is not supported"),
        );
    }

    let noop_functions = [
        0x01u8, 0x02, 0x04, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x2D, 0x2E, 0x31, 0x34, 0x35, 0x36,
        0x37, 0x39, 0x42, 0x49, 0xF0, 0xF7, 0xF9, 0xFA, 0xFB, 0xFC, 0xFF,
    ];
    let mut records: Vec<Vec<u8>> = noop_functions
        .iter()
        .map(|&low| wmf_function_record(u16::from(low), 3))
        .collect();
    records.push(wmf_function_record(0xF101, 3));
    records.push(raster.clone());
    let file = wmf_valid(Some((0, 0, 1, 1)), &records);
    let frame = decode_wmf(&file).expect("no-op records decode");
    assert_rgb_pixel(&frame, 0, 0, [1, 2, 3]);
    assert_wmf_probe(&file, 1, 1);

    let no_raster = wmf_valid(
        Some((0, 0, 2, 2)),
        &[wmf_function_record(0x01, 3), wmf_function_record(0x49, 3)],
    );
    expect_unsupported(decode_wmf(&no_raster), "WMF contains no raster records");
    assert!(matches!(
        probe_media(&no_raster),
        Err(CodecError::Unsupported(_))
    ));
}

#[test]
fn wmf_dibbitblt_and_dibstretchblt_compositing() {
    let dib = emf_three_color_dib();

    // DIBBITBLT copies a source sub-rectangle without scaling.
    let record = wmf_dibbitblt_record(SRCCOPY, 1, 1, 2, 2, 1, 0, &dib);
    let file = wmf_valid(Some((0, 0, 3, 3)), &[record]);
    let frame = decode_wmf(&file).expect("wmf dibbitblt");
    for y in 0..3u32 {
        for x in 0..3u32 {
            let expected = match (x, y) {
                (1, 1) => GREEN,
                (2, 1) => BLUE,
                (1, 2) => CYAN,
                (2, 2) => MAGENTA,
                _ => [255, 255, 255],
            };
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }

    // Negative destination coordinates are clipped, preserving source mapping.
    let record = wmf_dibbitblt_record(SRCCOPY, -1, 0, 2, 2, 0, 0, &dib);
    let file = wmf_valid(Some((0, 0, 2, 2)), &[record]);
    let frame = decode_wmf(&file).expect("clipped wmf dibbitblt");
    assert_rgb_pixel(&frame, 0, 0, GREEN);
    assert_rgb_pixel(&frame, 0, 1, CYAN);
    assert_rgb_pixel(&frame, 1, 0, [255, 255, 255]);
    assert_rgb_pixel(&frame, 1, 1, [255, 255, 255]);

    // DIBSTRETCHBLT scales nearest-neighbor.
    let record = wmf_dibstretchblt_record(SRCCOPY, 0, 0, 2, 3, 0, 0, 3, 2, &dib);
    let file = wmf_valid(Some((0, 0, 2, 3)), &[record]);
    let frame = decode_wmf(&file).expect("wmf dibstretchblt");
    let expected = [[RED, GREEN], [RED, GREEN], [YELLOW, CYAN]];
    for y in 0..3u32 {
        for x in 0..2u32 {
            assert_rgb_pixel(&frame, x, y, expected[y as usize][x as usize]);
        }
    }

    // DIBSTRETCHBLT source sub-rectangle and destination clipping.
    let record = wmf_dibstretchblt_record(SRCCOPY, 0, 0, 2, 1, 1, 1, 2, 1, &dib);
    let file = wmf_valid(Some((0, 0, 3, 1)), &[record]);
    let frame = decode_wmf(&file).expect("wmf dibstretchblt subrect");
    assert_rgb_pixel(&frame, 0, 0, CYAN);
    assert_rgb_pixel(&frame, 1, 0, MAGENTA);
    assert_rgb_pixel(&frame, 2, 0, [255, 255, 255]);

    let record = wmf_dibstretchblt_record(SRCCOPY, 2, 1, 3, 2, 0, 0, 3, 2, &dib);
    let file = wmf_valid(Some((0, 0, 3, 2)), &[record]);
    let frame = decode_wmf(&file).expect("clipped wmf dibstretchblt");
    for y in 0..2u32 {
        for x in 0..3u32 {
            let expected = if (x, y) == (2, 1) { RED } else { [255, 255, 255] };
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }
}

#[test]
fn wmf_setdibtodev_and_stretchdib_compositing() {
    let dib = emf_three_color_dib();
    let row2 = [[10, 20, 30], [40, 50, 60], [70, 80, 90]];
    let tall = dib_24_bgr(
        3,
        3,
        &[
            RED, GREEN, BLUE, YELLOW, CYAN, MAGENTA, row2[0], row2[1], row2[2],
        ],
    );

    // SETDIBTODEV maps the signed lower-left source rectangle and the scan
    // band into top-down coordinates and copies the visible source rectangle.
    let record = wmf_setdibtodev_record(0, 3, 0, 0, 0, 3, 3, 0, 0, &tall);
    let file = wmf_valid(None, &[record]);
    let frame = decode_wmf(&file).expect("wmf setdibtodev full");
    assert_eq!((frame.width(), frame.height()), (3, 3));
    for y in 0..3u32 {
        for x in 0..3u32 {
            let expected = match y {
                0 => [RED, GREEN, BLUE][x as usize],
                1 => [YELLOW, CYAN, MAGENTA][x as usize],
                _ => row2[x as usize],
            };
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }
    assert_wmf_probe(&file, 3, 3);

    // The lower-left source rectangle is clipped to the effective band and
    // the visible row is translated down by the clipped row count.
    let record = wmf_setdibtodev_record(0, 2, 0, 1, 1, 2, 2, 1, 1, &tall);
    let file = wmf_valid(None, &[record]);
    let frame = decode_wmf(&file).expect("wmf setdibtodev lower-left clip");
    assert_eq!((frame.width(), frame.height()), (3, 3));
    for y in 0..3u32 {
        for x in 0..3u32 {
            let expected = match (x, y) {
                (1, 2) => CYAN,
                (2, 2) => MAGENTA,
                _ => [255, 255, 255],
            };
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }
    assert_wmf_probe(&file, 3, 3);

    // A negative source x clips the left columns and shifts the destination.
    let record = wmf_setdibtodev_record(0, 3, 0, 0, -1, 3, 3, 0, 0, &tall);
    let file = wmf_valid(None, &[record]);
    let frame = decode_wmf(&file).expect("wmf setdibtodev negative source x");
    assert_eq!((frame.width(), frame.height()), (3, 3));
    for y in 0..3u32 {
        for x in 0..3u32 {
            let expected = match (x, y) {
                (0, _) => [255, 255, 255],
                (1, 0) => RED,
                (2, 0) => GREEN,
                (1, 1) => YELLOW,
                (2, 1) => CYAN,
                (1, 2) => row2[0],
                (2, 2) => row2[1],
                _ => unreachable!(),
            };
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }
    assert_wmf_probe(&file, 3, 3);

    // A partial band supplies only the effective rows from the start of the
    // pixel data; the full bitmap payload is also accepted for the same band.
    let band_dib = Dib {
        header: tall.header.clone(),
        bits: tall.bits[..12].to_vec(),
    };
    let record = wmf_setdibtodev_record(0, 1, 0, 0, 0, 1, 3, 0, 0, &band_dib);
    let file = wmf_valid(None, &[record]);
    let frame = decode_wmf(&file).expect("wmf setdibtodev band");
    assert_eq!((frame.width(), frame.height()), (3, 1));
    for x in 0..3u32 {
        assert_rgb_pixel(&frame, x, 0, row2[x as usize]);
    }
    assert_wmf_probe(&file, 3, 1);
    let record = wmf_setdibtodev_record(0, 1, 0, 0, 0, 1, 3, 0, 0, &tall);
    let full_file = wmf_valid(None, &[record]);
    let full_frame = decode_wmf(&full_file).expect("wmf setdibtodev full band payload");
    assert_eq!(frame.rgba(), full_frame.rgba());
    assert_wmf_probe(&full_file, 3, 1);

    // A top-down DIB keeps its orientation for the effective band and reads
    // the band from the start of the supplied pixel data.
    let mut top_down_header = tall.header.clone();
    put_i32_at(&mut top_down_header, 8, -3);
    let top_down_band = Dib {
        header: top_down_header,
        bits: tall.bits[..24].to_vec(),
    };
    let record = wmf_setdibtodev_record(0, 2, 0, -1, 1, 2, 2, 0, 0, &top_down_band);
    let file = wmf_valid(None, &[record]);
    let frame = decode_wmf(&file).expect("wmf setdibtodev top-down band");
    assert_eq!((frame.width(), frame.height()), (2, 2));
    assert_rgb_pixel(&frame, 0, 0, CYAN);
    assert_rgb_pixel(&frame, 1, 0, MAGENTA);
    assert_rgb_pixel(&frame, 0, 1, [255, 255, 255]);
    assert_rgb_pixel(&frame, 1, 1, [255, 255, 255]);
    assert_wmf_probe(&file, 2, 2);

    // A top-down source whose mapped scan start is at or past the requested
    // lines is a valid no-draw record.
    let mut top_down_header = tall.header.clone();
    put_i32_at(&mut top_down_header, 8, -3);
    let top_down = Dib {
        header: top_down_header,
        bits: tall.bits.clone(),
    };
    let record = wmf_setdibtodev_record(0, 1, 2, 0, 0, 1, 1, 0, 0, &top_down);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    let frame = decode_wmf(&file).expect("wmf setdibtodev top-down no draw");
    assert_eq!(frame.rgba(), blank_canvas(1, 1).as_slice());
    assert_wmf_probe(&file, 1, 1);

    // Zero ScanCount, StartScan at or past the bitmap height, source x outside
    // or fully left of the bitmap, and a destination clipped by the placeable
    // rectangle are valid no-draw records that still validate their bits.
    let no_draw_cases = [
        wmf_setdibtodev_record(0, 0, 0, 0, 0, 1, 1, 0, 0, &tall),
        wmf_setdibtodev_record(0, 1, 3, 0, 0, 1, 1, 0, 0, &tall),
        wmf_setdibtodev_record(0, 1, 0, 0, 3, 1, 1, 0, 0, &tall),
        wmf_setdibtodev_record(0, 1, 0, 0, -2, 1, 1, 0, 0, &tall),
        wmf_setdibtodev_record(0, 1, 0, 0, 0, 1, 1, 5, 5, &tall),
    ];
    for record in no_draw_cases {
        let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
        let frame = decode_wmf(&file).expect("wmf setdibtodev no draw");
        assert_eq!(frame.rgba(), blank_canvas(1, 1).as_slice());
        assert_wmf_probe(&file, 1, 1);
    }

    // SETDIBTODEV dispatch ignores the function high byte.
    let dib1 = wmf_one_pixel_dib(RED);
    let mut high_ignored = wmf_setdibtodev_record(0, 1, 0, 0, 0, 1, 1, 0, 2, &dib1);
    put_u16_at(&mut high_ignored, 4, 0x1233);
    let file = wmf_valid(Some((0, 0, 4, 1)), &[high_ignored]);
    let frame = decode_wmf(&file).expect("wmf setdibtodev high byte");
    for x in 0..4u32 {
        let expected = if x == 2 { RED } else { [255, 255, 255] };
        assert_rgb_pixel(&frame, x, 0, expected);
    }
    assert_wmf_probe(&file, 4, 1);

    // STRETCHDIB scales nearest-neighbor.
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 2, 3, 0, 0, 3, 2, &dib);
    let file = wmf_valid(Some((0, 0, 2, 3)), &[record]);
    let frame = decode_wmf(&file).expect("wmf stretchdib");
    let expected = [[RED, GREEN], [RED, GREEN], [YELLOW, CYAN]];
    for y in 0..3u32 {
        for x in 0..2u32 {
            assert_rgb_pixel(&frame, x, y, expected[y as usize][x as usize]);
        }
    }

    // Signed source and destination dimensions mirror when their signs differ.
    let cases: [(i16, i16, i16, i16, [[u8; 3]; 6]); 6] = [
        (-3, 2, 3, 2, [BLUE, GREEN, RED, MAGENTA, CYAN, YELLOW]),
        (3, -2, 3, 2, [YELLOW, CYAN, MAGENTA, RED, GREEN, BLUE]),
        (-3, -2, 3, 2, [MAGENTA, CYAN, YELLOW, BLUE, GREEN, RED]),
        (3, 2, -3, 2, [BLUE, GREEN, RED, MAGENTA, CYAN, YELLOW]),
        (3, 2, 3, -2, [YELLOW, CYAN, MAGENTA, RED, GREEN, BLUE]),
        (-3, 2, -3, 2, [RED, GREEN, BLUE, YELLOW, CYAN, MAGENTA]),
    ];
    for (src_w, src_h, dest_w, dest_h, expected_row) in cases {
        let record =
            wmf_stretchdib_record(SRCCOPY, 0, 0, 0, dest_w, dest_h, 0, 0, src_w, src_h, &dib);
        let file = wmf_valid(Some((0, 0, 3, 2)), &[record]);
        let frame = decode_wmf(&file).expect("mirrored wmf stretchdib");
        for y in 0..2u32 {
            for x in 0..3u32 {
                assert_rgb_pixel(&frame, x, y, expected_row[(y * 3 + x) as usize]);
            }
        }
    }

    // Source sub-rectangle and destination clipping.
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 2, 1, 1, 1, 2, 1, &dib);
    let file = wmf_valid(Some((0, 0, 3, 1)), &[record]);
    let frame = decode_wmf(&file).expect("wmf stretchdib subrect");
    assert_rgb_pixel(&frame, 0, 0, CYAN);
    assert_rgb_pixel(&frame, 1, 0, MAGENTA);
    assert_rgb_pixel(&frame, 2, 0, [255, 255, 255]);

    let record = wmf_stretchdib_record(SRCCOPY, 0, 2, 1, 2, 2, 0, 0, 3, 2, &dib);
    let file = wmf_valid(Some((0, 0, 3, 2)), &[record]);
    let frame = decode_wmf(&file).expect("clipped wmf stretchdib");
    for y in 0..2u32 {
        for x in 0..3u32 {
            let expected = if (x, y) == (2, 1) { RED } else { [255, 255, 255] };
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }

    // Raster records composite in file order.
    let under = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 2, 2, 0, 0, 2, 2, &dib);
    let over = wmf_dibbitblt_record(SRCCOPY, 1, 1, 1, 1, 2, 1, &dib);
    let file = wmf_valid(Some((0, 0, 2, 2)), &[under, over]);
    let frame = decode_wmf(&file).expect("ordered wmf compositing");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
    assert_rgb_pixel(&frame, 0, 1, YELLOW);
    assert_rgb_pixel(&frame, 1, 1, MAGENTA);
}

#[test]
fn wmf_packed_dib_layouts_and_errors() {
    let one_bpp = dib_1bpp(2, 1, &[RED, BLUE], &[0, 1]);
    let frame = decode_wmf_stretch(&one_bpp, 2, 1).expect("wmf 1bpp DIB");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, BLUE);

    let mut palette16 = vec![[0u8; 3]; 16];
    palette16[0] = RED;
    palette16[1] = GREEN;
    palette16[2] = BLUE;
    palette16[3] = YELLOW;
    palette16[4] = CYAN;
    let core = dib_core_4bpp(4, 1, &palette16, &[0, 1, 2, 3]);
    let frame = decode_wmf_stretch(&core, 4, 1).expect("wmf 4bpp core DIB");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
    assert_rgb_pixel(&frame, 2, 0, BLUE);
    assert_rgb_pixel(&frame, 3, 0, YELLOW);

    let indexed = dib_8_indexed(2, 2, &[RED, GREEN, BLUE], &[0, 1, 2, 1]);
    let frame = decode_wmf_stretch(&indexed, 2, 2).expect("wmf 8bpp indexed DIB");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
    assert_rgb_pixel(&frame, 0, 1, BLUE);
    assert_rgb_pixel(&frame, 1, 1, GREEN);

    let pixels_555 = [0x7C00u16, 0x03E0, 0x001F, 0x7FFF, 0x0000, 0x4210];
    let bpp16 = dib_16_555(3, 2, &pixels_555);
    let frame = decode_wmf_stretch(&bpp16, 3, 2).expect("wmf 16bpp 555 DIB");
    for y in 0..2u32 {
        for x in 0..3u32 {
            let raw = u32::from(pixels_555[(y * 3 + x) as usize]);
            let expected = [
                scale_mask(raw, 0x7C00),
                scale_mask(raw, 0x03E0),
                scale_mask(raw, 0x001F),
            ];
            assert_rgb_pixel(&frame, x, y, expected);
        }
    }

    let bpp565 = dib_bitfields_16_565(2, 2, &[0xF800, 0x07E0, 0x001F, 0xFFFF]);
    let frame = decode_wmf_stretch(&bpp565, 2, 2).expect("wmf 16bpp 565");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
    assert_rgb_pixel(&frame, 0, 1, BLUE);
    assert_rgb_pixel(&frame, 1, 1, [255, 255, 255]);

    let top_down = dib_32_bgra(
        2,
        2,
        true,
        &[
            [255, 0, 0, 255],
            [0, 255, 0, 10],
            [0, 0, 255, 128],
            [255, 255, 0, 0],
        ],
    );
    let frame = decode_wmf_stretch(&top_down, 2, 2).expect("wmf 32bpp top-down DIB");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);
    assert_rgb_pixel(&frame, 0, 1, BLUE);
    assert_rgb_pixel(&frame, 1, 1, YELLOW);

    let v3 = dib_bitfields_32_v3(2, 1, &[0x80FF_0000, 0x4000_FF00]);
    let frame = decode_wmf_stretch(&v3, 2, 1).expect("wmf 32bpp V3 bitfields");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, GREEN);

    let out_of_range = dib_8_indexed(1, 1, &[RED], &[1]);
    expect_decode(
        decode_wmf_stretch(&out_of_range, 1, 1),
        "wmf bitmap palette index 1 is out of range",
    );
    let compressed = Dib {
        header: info_header_40(1, 1, 8, 2, 4, 0),
        bits: vec![0u8; 4],
    };
    expect_unsupported(
        decode_wmf_stretch(&compressed, 1, 1),
        "wmf bitmap compression 2 is not supported (only bi_rgb and bi_bitfields)",
    );
}

#[test]
fn wmf_raster_record_errors_unsupported_and_validation() {
    let dib1 = wmf_one_pixel_dib(RED);
    let tall = dib_24_bgr(
        3,
        3,
        &[
            RED, GREEN, BLUE, YELLOW, CYAN, MAGENTA, [10, 20, 30], [40, 50, 60], [70, 80, 90],
        ],
    );

    // Fixed-size truncation for each raster record.
    let file = wmf_valid(Some((0, 0, 1, 1)), &[wmf_function_record(0x0040, 10)]);
    expect_decode(
        decode_wmf(&file),
        "meta_dibbitblt record is truncated (need at least 22 bytes / 11 words)",
    );
    let file = wmf_valid(Some((0, 0, 1, 1)), &[wmf_function_record(0x0B41, 12)]);
    expect_decode(
        decode_wmf(&file),
        "meta_dibstretchblt record is truncated (need at least 26 bytes / 13 words)",
    );
    let file = wmf_valid(Some((0, 0, 1, 1)), &[wmf_function_record(0x0033, 11)]);
    expect_decode(
        decode_wmf(&file),
        "meta_setdibtodev record is truncated (need at least 24 bytes)",
    );
    let file = wmf_valid(Some((0, 0, 1, 1)), &[wmf_function_record(0x0F43, 13)]);
    expect_decode(
        decode_wmf(&file),
        "meta_stretchdib record is truncated (need at least 28 bytes)",
    );

    // Without-bitmap playback-DC blits carry no DIB and are unsupported.
    let file = wmf_valid(Some((0, 0, 1, 1)), &[wmf_function_record(0x0940, 12)]);
    expect_unsupported(
        decode_wmf(&file),
        "META_DIBBITBLT without bitmap (playback DC source) is not supported",
    );
    let file = wmf_valid(Some((0, 0, 1, 1)), &[wmf_function_record(0x0B41, 14)]);
    expect_unsupported(
        decode_wmf(&file),
        "META_DIBSTRETCHBLT without bitmap (playback DC source) is not supported",
    );

    // RecordFunction high-byte consistency checks.
    let mut record = wmf_dibbitblt_record(SRCCOPY, 0, 0, 1, 1, 0, 0, &dib1);
    put_u16_at(&mut record, 4, 0x0840);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "meta_dibbitblt recordfunction high byte 8 must be 9",
    );
    let mut record = wmf_dibstretchblt_record(SRCCOPY, 0, 0, 1, 1, 0, 0, 1, 1, &dib1);
    put_u16_at(&mut record, 4, 0x0A41);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "meta_dibstretchblt recordfunction high byte 10 must be 11",
    );

    // DIBBITBLT dimension, ROP, source-rectangle, and packed-DIB checks.
    for (width, height) in [(0i16, 1i16), (1, 0), (1, -1), (-1, 1)] {
        let record = wmf_dibbitblt_record(SRCCOPY, 0, 0, width, height, 0, 0, &dib1);
        let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
        expect_decode(
            decode_wmf(&file),
            "meta_dibbitblt width and height must be positive",
        );
    }
    let record = wmf_dibbitblt_record(0x00F0_0021, 0, 0, 1, 1, 0, 0, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_unsupported(
        decode_wmf(&file),
        "META_DIBBITBLT ROP 0x00F00021 is not supported (only SRCCOPY 0x00CC0020)",
    );
    let record = wmf_dibbitblt_record(SRCCOPY, 0, 0, 2, 1, 0, 0, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "source rectangle exceeds bitmap dimensions",
    );

    let truncated_dib = Dib {
        header: info_header_40(1, 1, 24, 0, 4, 0),
        bits: vec![0, 0],
    };
    let record = wmf_dibbitblt_record(SRCCOPY, 0, 0, 1, 1, 0, 0, &truncated_dib);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "meta_dibbitblt packed dib pixel data is truncated (need 4 bytes, got 2)",
    );
    let trailing_dib = Dib {
        header: info_header_40(1, 1, 24, 0, 4, 0),
        bits: vec![0; 6],
    };
    let record = wmf_dibbitblt_record(SRCCOPY, 0, 0, 1, 1, 0, 0, &trailing_dib);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "meta_dibbitblt packed dib has 2 trailing bytes after pixel data",
    );

    // DIBSTRETCHBLT dimension, ROP, and source-rectangle checks.
    for (dest_w, dest_h, src_w, src_h) in [
        (0i16, 1i16, 1i16, 1i16),
        (1, -1, 1, 1),
        (1, 1, 0, 1),
        (1, 1, 1, -2),
    ] {
        let record =
            wmf_dibstretchblt_record(SRCCOPY, 0, 0, dest_w, dest_h, 0, 0, src_w, src_h, &dib1);
        let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
        expect_decode(
            decode_wmf(&file),
            "meta_dibstretchblt source and destination dimensions must be positive",
        );
    }
    let record = wmf_dibstretchblt_record(0x00F0_0021, 0, 0, 1, 1, 0, 0, 1, 1, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_unsupported(
        decode_wmf(&file),
        "META_DIBSTRETCHBLT ROP 0x00F00021 is not supported (only SRCCOPY 0x00CC0020)",
    );
    let record = wmf_dibstretchblt_record(SRCCOPY, 0, 0, 1, 1, 1, 0, 1, 1, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "source rectangle exceeds bitmap dimensions",
    );

    // SETDIBTODEV geometry, color-usage, and packed-DIB checks.
    let record = wmf_setdibtodev_record(1, 1, 0, 0, 0, 1, 1, 0, 0, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_unsupported(
        decode_wmf(&file),
        "META_SETDIBTODEV color usage 1 is not supported (only DIB_RGB_COLORS 0)",
    );
    for (height, width) in [(1i16, 0i16), (0, 1), (-1, 1), (1, -1)] {
        let record = wmf_setdibtodev_record(0, 1, 0, 0, 0, height, width, 0, 0, &dib1);
        let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
        expect_decode(
            decode_wmf(&file),
            "meta_setdibtodev width and height must be positive",
        );
    }
    let short_band = Dib {
        header: tall.header.clone(),
        bits: tall.bits[..8].to_vec(),
    };
    let record = wmf_setdibtodev_record(0, 1, 0, 0, 0, 1, 3, 0, 0, &short_band);
    let file = wmf_valid(Some((0, 0, 3, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "meta_setdibtodev packed dib pixel data is truncated (need 12 bytes, got 8)",
    );
    let mismatched_band = Dib {
        header: tall.header.clone(),
        bits: tall.bits[..20].to_vec(),
    };
    let record = wmf_setdibtodev_record(0, 1, 0, 0, 0, 1, 3, 0, 0, &mismatched_band);
    let file = wmf_valid(Some((0, 0, 3, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "meta_setdibtodev packed dib pixel data size 20 does not match the expected 12 band bytes (1 scanline(s)) or full bitmap 36 bytes",
    );
    let mut trailing_bits = tall.bits.clone();
    trailing_bits.extend_from_slice(&[0, 0]);
    let trailing_dib = Dib {
        header: tall.header.clone(),
        bits: trailing_bits,
    };
    let record = wmf_setdibtodev_record(0, 1, 0, 0, 0, 1, 3, 0, 0, &trailing_dib);
    let file = wmf_valid(Some((0, 0, 3, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "meta_setdibtodev packed dib has 2 trailing bytes after pixel data",
    );
    let truncated_one = Dib {
        header: dib1.header.clone(),
        bits: dib1.bits[..2].to_vec(),
    };
    let record = wmf_setdibtodev_record(0, 0, 0, 0, 0, 1, 1, 0, 0, &truncated_one);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "meta_setdibtodev packed dib pixel data is truncated (need 4 bytes, got 2)",
    );
    let file = wmf_valid(Some((0, 0, 1, 1)), &[wmf_function_record(0x0033, 11)]);
    expect_decode(
        decode_wmf(&file),
        "meta_setdibtodev record is truncated (need at least 24 bytes)",
    );

    // STRETCHDIB ROP, color-usage, dimension, source, and packed-DIB checks.
    let record = wmf_stretchdib_record(0x00F0_0021, 0, 0, 0, 1, 1, 0, 0, 1, 1, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_unsupported(
        decode_wmf(&file),
        "META_STRETCHDIB ROP 0x00F00021 is not supported (only SRCCOPY 0x00CC0020)",
    );
    let record = wmf_stretchdib_record(SRCCOPY, 1, 0, 0, 1, 1, 0, 0, 1, 1, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_unsupported(
        decode_wmf(&file),
        "META_STRETCHDIB color usage 1 is not supported (only DIB_RGB_COLORS 0)",
    );
    for (dest_w, dest_h, src_w, src_h) in [
        (0i16, 1i16, 1i16, 1i16),
        (1, 0, 1, 1),
        (1, 1, 0, 1),
        (1, 1, 1, 0),
    ] {
        let record =
            wmf_stretchdib_record(SRCCOPY, 0, 0, 0, dest_w, dest_h, 0, 0, src_w, src_h, &dib1);
        let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
        expect_decode(
            decode_wmf(&file),
            "meta_stretchdib source and destination dimensions must be nonzero",
        );
    }
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, -1, 0, 1, 1, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "source rectangle starts outside the bitmap",
    );
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 2, 1, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "source rectangle exceeds bitmap dimensions",
    );

    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 1, 1, &truncated_dib);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "meta_stretchdib packed dib pixel data is truncated (need 4 bytes, got 2)",
    );
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 1, 1, &trailing_dib);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    expect_decode(
        decode_wmf(&file),
        "meta_stretchdib packed dib has 2 trailing bytes after pixel data",
    );
}

#[test]
fn emf_cumulative_raster_work_budget_rejects_many_stretched_records() {
    let dib = wmf_one_pixel_dib(RED);
    let record = emf_stretchdibits_record(0, 0, 1024, 1024, 0, 0, 1, 1, &dib, 0, SRCCOPY);
    let per_record = 1024u64 * 1024;
    let count = usize::try_from(MAX_EMF_COMPOSITE_PIXELS / per_record).unwrap() + 1;
    let records = vec![record; count];
    let file = emf_valid((0, 0, 1024, 1024), (0, 0, 1024, 1024), &records);
    expect_unsupported(decode_emf(&file), "cumulative raster destination pixels");
}

#[test]
fn wmf_cumulative_raster_work_budget_rejects_many_stretched_records() {
    let dib = wmf_one_pixel_dib(RED);
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1024, 1024, 0, 0, 1, 1, &dib);
    let per_record = 1024u64 * 1024;
    let count = usize::try_from(MAX_WMF_COMPOSITE_PIXELS / per_record).unwrap() + 1;
    let records = vec![record; count];
    let file = wmf_valid(Some((0, 0, 1024, 1024)), &records);
    expect_unsupported(decode_wmf(&file), "cumulative raster destination pixels");
}

#[test]
fn wmf_probe_validates_raster_records_and_pixels_like_decode() {
    let dib1 = wmf_one_pixel_dib(RED);
    let tall = dib_24_bgr(
        3,
        3,
        &[
            RED, GREEN, BLUE, YELLOW, CYAN, MAGENTA, [10, 20, 30], [40, 50, 60], [70, 80, 90],
        ],
    );

    // Valid WMFs probe with the decoded canvas and metadata.
    let valid = wmf_valid(
        Some((0, 0, 3, 3)),
        &[wmf_setdibtodev_record(0, 3, 0, 0, 0, 3, 3, 0, 0, &tall)],
    );
    assert_wmf_probe(&valid, 3, 3);
    assert!(decode_wmf(&valid).is_ok());

    // Unsupported raster operations and color usage fail probing exactly as
    // decode does.
    let bad_rop = wmf_dibbitblt_record(0x00F0_0021, 0, 0, 1, 1, 0, 0, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[bad_rop]);
    let expected = "meta_dibbitblt ROP 0x00F00021 is not supported (only SRCCOPY 0x00CC0020)";
    expect_unsupported(decode_wmf(&file), expected);
    expect_probe_unsupported(probe_media(&file), expected);

    let bad_usage = wmf_setdibtodev_record(1, 1, 0, 0, 0, 1, 1, 0, 0, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[bad_usage]);
    let expected = "META_SETDIBTODEV color usage 1 is not supported (only DIB_RGB_COLORS 0)";
    expect_unsupported(decode_wmf(&file), expected);
    expect_probe_unsupported(probe_media(&file), expected);

    let bad_stretch_usage = wmf_stretchdib_record(SRCCOPY, 1, 0, 0, 1, 1, 0, 0, 1, 1, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[bad_stretch_usage]);
    let expected = "META_STRETCHDIB color usage 1 is not supported (only DIB_RGB_COLORS 0)";
    expect_unsupported(decode_wmf(&file), expected);
    expect_probe_unsupported(probe_media(&file), expected);

    // Malformed geometry, headers, packed DIB payloads, and pixel indices fail
    // probing with the same typed decode error.
    let bad_dimensions = wmf_setdibtodev_record(0, 1, 0, 0, 0, 0, 1, 0, 0, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[bad_dimensions]);
    let expected = "meta_setdibtodev width and height must be positive";
    expect_decode(decode_wmf(&file), expected);
    expect_probe_decode(probe_media(&file), expected);

    let bad_source_rect = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 2, 1, &dib1);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[bad_source_rect]);
    let expected = "source rectangle exceeds bitmap dimensions";
    expect_decode(decode_wmf(&file), expected);
    expect_probe_decode(probe_media(&file), expected);

    let mut short_header = vec![0u8; 20];
    put_u32_at(&mut short_header, 0, 40);
    let bad_header = Dib {
        header: short_header,
        bits: vec![0; 4],
    };
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 1, 1, &bad_header);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    let expected = "truncated bitmap header (need 40 bytes, got 24)";
    expect_decode(decode_wmf(&file), expected);
    expect_probe_decode(probe_media(&file), expected);

    let short_band = Dib {
        header: tall.header.clone(),
        bits: tall.bits[..8].to_vec(),
    };
    let record = wmf_setdibtodev_record(0, 1, 0, 0, 0, 1, 3, 0, 0, &short_band);
    let file = wmf_valid(Some((0, 0, 3, 1)), &[record]);
    let expected = "meta_setdibtodev packed dib pixel data is truncated (need 12 bytes, got 8)";
    expect_decode(decode_wmf(&file), expected);
    expect_probe_decode(probe_media(&file), expected);

    let mismatched_band = Dib {
        header: tall.header.clone(),
        bits: tall.bits[..20].to_vec(),
    };
    let record = wmf_setdibtodev_record(0, 1, 0, 0, 0, 1, 3, 0, 0, &mismatched_band);
    let file = wmf_valid(Some((0, 0, 3, 1)), &[record]);
    let expected = "meta_setdibtodev packed dib pixel data size 20 does not match the expected 12 band bytes (1 scanline(s)) or full bitmap 36 bytes";
    expect_decode(decode_wmf(&file), expected);
    expect_probe_decode(probe_media(&file), expected);

    let mut trailing_bits = dib1.bits.clone();
    trailing_bits.extend_from_slice(&[0, 0]);
    let trailing_dib = Dib {
        header: dib1.header.clone(),
        bits: trailing_bits,
    };
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 1, 1, &trailing_dib);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    let expected = "meta_stretchdib packed dib has 2 trailing bytes after pixel data";
    expect_decode(decode_wmf(&file), expected);
    expect_probe_decode(probe_media(&file), expected);

    let out_of_range = dib_8_indexed(1, 1, &[RED], &[1]);
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 1, 1, &out_of_range);
    let file = wmf_valid(Some((0, 0, 1, 1)), &[record]);
    let expected = "wmf bitmap palette index 1 is out of range";
    expect_decode(decode_wmf(&file), expected);
    expect_probe_decode(probe_media(&file), expected);

    // A palette index excluded by the source rectangle is not read by either
    // decode or probe.
    let clipped_palette = dib_8_indexed(2, 1, &[RED], &[0, 5]);
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1, 1, 0, 0, 1, 1, &clipped_palette);
    let file = wmf_valid(Some((0, 0, 2, 1)), &[record]);
    let frame = decode_wmf(&file).expect("clipped palette index");
    assert_rgb_pixel(&frame, 0, 0, RED);
    assert_rgb_pixel(&frame, 1, 0, [255, 255, 255]);
    assert_wmf_probe(&file, 2, 1);
}

#[test]
fn wmf_probe_enforces_cumulative_raster_work_budget() {
    let dib = wmf_one_pixel_dib(RED);
    let record = wmf_stretchdib_record(SRCCOPY, 0, 0, 0, 1024, 1024, 0, 0, 1, 1, &dib);
    let per_record = 1024u64 * 1024;
    let count = usize::try_from(MAX_WMF_COMPOSITE_PIXELS / per_record).unwrap() + 1;
    let records = vec![record; count];
    let file = wmf_valid(Some((0, 0, 1024, 1024)), &records);
    expect_probe_unsupported(probe_media(&file), "cumulative raster destination pixels");
}
