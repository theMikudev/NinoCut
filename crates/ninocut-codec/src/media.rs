use std::path::Path;

use crate::{CodecError, ContainerFormat, probe_path};

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const PROBE_PREFIX_BYTES: usize = 4096;
const WEBM_RATE_MAX_DENOMINATOR: u128 = 10_000;

/// Native media metadata reported without decoding video frames.
///
/// Frame rates are reduced numerator/denominator pairs. Container-level
/// durations are in milliseconds when the container or stream reports them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaInfo {
    pub container: ContainerFormat,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<(u32, u32)>,
    pub frame_count: Option<u64>,
    pub duration_ms: Option<u64>,
    pub has_video: bool,
    pub has_audio: bool,
    pub audio_sample_rate: Option<u32>,
    pub audio_channels: Option<u16>,
    /// Image bits per channel when the container/image metadata declares it
    /// (for example PNG IHDR bit depth: 1, 2, 4, 8, or 16).
    pub image_bits_per_channel: Option<u8>,
    /// Image color type when declared by image metadata (for example PNG:
    /// `grayscale`, `rgb`, `indexed`, `grayscale_alpha`, or `rgba`; PSD:
    /// `grayscale`, `grayscale_alpha`, `rgb`, `rgba`, `cmyk`, or `cmyk_alpha`).
    pub image_color_type: Option<String>,
    /// Image color mode when declared by metadata (for example PSD `rgb`,
    /// `grayscale`, or `cmyk`).
    pub image_color_mode: Option<String>,
    /// Image data compression when declared by metadata (for example PSD
    /// `raw` or `rle`; DDS/KTX2 `raw` or `bc1`..`bc5`).
    pub image_compression: Option<String>,
    /// Image channel/component count when declared by metadata (for example
    /// QOI 3 or 4, or Netpbm PBM/PGM 1, PPM 3, and PAM depth).
    pub image_channels: Option<u8>,
    /// Image colorspace tag when declared by metadata (for example QOI
    /// `srgb` or `linear`).
    pub image_colorspace: Option<String>,
    /// KTX2 `vkFormat` Vulkan enum value when reported (for example 37 for
    /// `VK_FORMAT_R8G8B8A8_UNORM` or 139 for `VK_FORMAT_BC4_UNORM_BLOCK`).
    pub image_vk_format: Option<u32>,
    /// KTX2 `typeSize` header field when reported (always 1 for the
    /// supported unpacked 8-bit and block-compressed formats).
    pub image_type_size: Option<u32>,
    /// KTX2 effective mip level count when reported (`max(1, levelCount)`).
    pub image_mip_levels: Option<u32>,
    /// Audio sample bit depth when the container/codec metadata declares it
    /// (for example FLAC-in-MP4 STREAMINFO bits per sample).
    pub audio_bits_per_sample: Option<u8>,
    /// Audio presentation length in sample frames when it can be derived from
    /// container metadata.
    pub audio_sample_frames: Option<u64>,
    pub audio_duration_ms: Option<u64>,
    /// Native video codec label when a video track is present (for example
    /// `png`, `gif`, `webp`, `jpeg`, `mjpeg`, `h264`, `vp9`, or `dds`).
    pub video_codec: Option<String>,
    /// Video/image bits per pixel when reported (for example DDS
    /// uncompressed bit depth or BC block bits per pixel).
    pub video_bits_per_pixel: Option<u16>,
    /// Video/image pixel format label when reported (for example
    /// `A8R8G8B8`, `DXT5`, or `BC4_UNORM` for DDS, or `R8G8B8A8_UNORM`/
    /// `BC1_RGB_UNORM` for KTX2).
    pub video_pixel_format: Option<String>,
    /// Native audio codec label when an audio track is present (for example
    /// `pcm`, `float`, `mp3`, `flac`, `aac`, `opus`, or `vorbis`).
    pub audio_codec: Option<String>,
    /// Native audio codec profile label when reported (for example `aac_lc`,
    /// `heaac_v1`, or `heaac_v2` for AAC-family MP4 audio).
    pub audio_profile: Option<String>,
    /// Number of logical Ogg streams in BOS order when reported by the
    /// container; `None` for containers without logical-stream multiplexing.
    pub stream_count: Option<u32>,
}

impl MediaInfo {
    pub(crate) fn empty(container: ContainerFormat) -> Self {
        Self {
            container,
            width: None,
            height: None,
            frame_rate: None,
            frame_count: None,
            duration_ms: None,
            has_video: false,
            has_audio: false,
            image_bits_per_channel: None,
            image_color_type: None,
            image_color_mode: None,
            image_compression: None,
            image_channels: None,
            image_colorspace: None,
            image_vk_format: None,
            image_type_size: None,
            image_mip_levels: None,
            audio_sample_rate: None,
            audio_channels: None,
            audio_bits_per_sample: None,
            audio_sample_frames: None,
            audio_duration_ms: None,
            video_codec: None,
            video_bits_per_pixel: None,
            video_pixel_format: None,
            audio_codec: None,
            audio_profile: None,
            stream_count: None,
        }
    }
}

/// Probe a media byte stream by container magic bytes.
pub fn probe_media(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    let prefix_len = bytes.len().min(PROBE_PREFIX_BYTES);
    let container = crate::probe::classify_prefix(&bytes[..prefix_len]);
    match container {
        ContainerFormat::Png => probe_png(bytes),
        ContainerFormat::Gif => crate::gif_codec::probe_gif(bytes),
        ContainerFormat::Webp => crate::webp::probe_webp(bytes),
        ContainerFormat::Jpeg => crate::jpeg::probe_jpeg(bytes),
        ContainerFormat::Ogg => crate::ogg::probe_ogg(bytes),
        ContainerFormat::OggTheora => crate::theora::probe_theora_ogv(bytes),
        ContainerFormat::H264 => crate::h264::probe_h264(bytes),
        ContainerFormat::Hevc => crate::hevc::probe_hevc(bytes),
        ContainerFormat::ProRes => crate::prores::probe_prores_mov(bytes),
        ContainerFormat::Wav => crate::wav::probe_wav(bytes),
        ContainerFormat::Aiff | ContainerFormat::Aifc => crate::aiff::probe_aiff(bytes),
        ContainerFormat::Caf => crate::caf::probe_caf(bytes),
        ContainerFormat::Bmp => crate::bmp::probe_bmp(bytes),
        ContainerFormat::Dds => crate::dds::probe_dds(bytes),
        ContainerFormat::Ktx2 => crate::ktx2::probe_ktx2(bytes),
        ContainerFormat::Tga => crate::tga::probe_tga(bytes),
        ContainerFormat::Ico | ContainerFormat::Cur => crate::ico::probe_ico(bytes),
        ContainerFormat::Tiff => crate::tiff::probe_tiff(bytes),
        ContainerFormat::Exr => crate::openexr::probe_exr(bytes),
        ContainerFormat::Hdr => crate::hdr::probe_hdr(bytes),
        ContainerFormat::Icns => crate::icns::probe_icns(bytes),
        ContainerFormat::Avif => crate::avif::probe_avif(bytes),
        ContainerFormat::Heif => crate::heif::probe_heif(bytes),
        ContainerFormat::Qoi => crate::qoi::probe_qoi(bytes),
        ContainerFormat::Netpbm => crate::netpbm::probe_netpbm(bytes),
        ContainerFormat::Pcx => crate::pcx::probe_pcx(bytes),
        ContainerFormat::SunRaster => crate::sunraster::probe_sunraster(bytes),
        ContainerFormat::SgiRgb => crate::sgi::probe_sgi(bytes),
        ContainerFormat::Xwd => crate::xwd::probe_xwd(bytes),
        ContainerFormat::Xbm => crate::xbm::probe_xbm(bytes),
        ContainerFormat::Xpm => crate::xpm::probe_xpm(bytes),
        ContainerFormat::Psd => crate::psd::probe_psd(bytes),
        ContainerFormat::Avi => crate::avi::probe_avi(bytes),
        ContainerFormat::Mp4 => crate::mp4::probe_mp4(bytes),
        ContainerFormat::MpegTs => crate::mpegts::probe_mpegts(bytes),
        ContainerFormat::Flv => crate::flv::probe_flv(bytes),
        ContainerFormat::Mp3 => crate::mp3::probe_mp3(bytes),
        ContainerFormat::AacAdts => crate::aac::probe_heaac_adts(bytes),
        ContainerFormat::Flac => crate::flac::probe_flac(bytes),
        ContainerFormat::Webm => crate::webm::probe_webm(bytes),
        ContainerFormat::IvfVp8 => crate::ivf::probe_ivf(
            bytes,
            crate::ivf::IVF_FOURCC_VP8,
            ContainerFormat::IvfVp8,
            "vp8",
        ),
        ContainerFormat::IvfAv1 => crate::ivf::probe_ivf(
            bytes,
            crate::ivf::IVF_FOURCC_AV1,
            ContainerFormat::IvfAv1,
            "av1",
        ),
        ContainerFormat::Matroska => crate::matroska::probe_mkv(bytes),
        ContainerFormat::PngSequence => Err(CodecError::Unsupported(
            "PNG sequences are directories, not byte streams".to_string(),
        )),
        ContainerFormat::Unknown => Err(CodecError::Unsupported(
            "media container is not supported natively".to_string(),
        )),
    }
}

/// Probe a media file by container magic bytes.
pub fn probe_media_path(path: &Path) -> Result<MediaInfo, CodecError> {
    if path.is_dir() {
        let container = probe_path(path)?;
        if container == ContainerFormat::PngSequence {
            return Ok(MediaInfo::empty(container));
        }
        return Err(CodecError::Unsupported(format!(
            "{} is a directory without a PNG sequence",
            path.display()
        )));
    }
    let bytes = std::fs::read(path)
        .map_err(|error| CodecError::Io(format!("read {}: {error}", path.display())))?;
    probe_media(&bytes)
}

fn probe_png(bytes: &[u8]) -> Result<MediaInfo, CodecError> {
    if bytes.len() < 24 || !bytes.starts_with(&PNG_MAGIC) {
        return Err(CodecError::Decode("not a PNG stream".to_string()));
    }
    if &bytes[12..16] != b"IHDR" {
        return Err(CodecError::Decode(
            "PNG is missing its IHDR chunk".to_string(),
        ));
    }
    let ihdr_length = u32::from_be_bytes(
        bytes[8..12]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated PNG IHDR length".to_string()))?,
    );
    if ihdr_length != 13 {
        return Err(CodecError::Decode(format!(
            "PNG IHDR chunk length must be 13, got {ihdr_length}"
        )));
    }
    if bytes.len() < 29 {
        return Err(CodecError::Decode("truncated PNG IHDR".to_string()));
    }
    let width = u32::from_be_bytes(
        bytes[16..20]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated PNG width".to_string()))?,
    );
    let height = u32::from_be_bytes(
        bytes[20..24]
            .try_into()
            .map_err(|_| CodecError::Decode("truncated PNG height".to_string()))?,
    );
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "PNG dimensions must be positive".to_string(),
        ));
    }
    let bit_depth = bytes[24];
    let color_type = bytes[25];
    let compression = bytes[26];
    let filter = bytes[27];
    let interlace = bytes[28];
    let color_name = match color_type {
        0 => "grayscale",
        2 => "rgb",
        3 => "indexed",
        4 => "grayscale_alpha",
        6 => "rgba",
        other => {
            return Err(CodecError::Decode(format!(
                "invalid PNG color type {other}"
            )));
        }
    };
    let valid_depth = match color_type {
        0 => matches!(bit_depth, 1 | 2 | 4 | 8 | 16),
        2 | 4 | 6 => matches!(bit_depth, 8 | 16),
        3 => matches!(bit_depth, 1 | 2 | 4 | 8),
        _ => false,
    };
    if !valid_depth {
        return Err(CodecError::Decode(format!(
            "invalid PNG bit depth {bit_depth} for color type {color_name}"
        )));
    }
    if compression != 0 || filter != 0 || interlace > 1 {
        return Err(CodecError::Decode(
            "unsupported PNG IHDR compression/filter/interlace method".to_string(),
        ));
    }
    let mut info = MediaInfo::empty(ContainerFormat::Png);
    info.width = Some(width);
    info.height = Some(height);
    info.has_video = true;
    info.video_codec = Some("png".to_string());
    info.image_bits_per_channel = Some(bit_depth);
    info.image_color_type = Some(color_name.to_string());
    Ok(info)
}

fn gcd_u128(mut left: u128, mut right: u128) -> u128 {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left
}

/// Reduce an exact rational frame rate into `u32` numerator/denominator fields.
pub(crate) fn reduce_rate(numerator: u128, denominator: u128) -> Option<(u32, u32)> {
    if numerator == 0 || denominator == 0 {
        return None;
    }
    let divisor = gcd_u128(numerator, denominator);
    let numerator = u32::try_from(numerator / divisor).ok()?;
    let denominator = u32::try_from(denominator / divisor).ok()?;
    Some((numerator, denominator))
}

/// Approximate a rational frame rate with a bounded denominator.
///
/// WebM stores frame durations in rounded nanoseconds, so recovering the
/// intended frame rate requires continued-fraction approximation instead of
/// reporting the rounded nanosecond ratio verbatim.
pub(crate) fn bounded_rate(
    numerator: u128,
    denominator: u128,
    max_denominator: u128,
) -> Option<(u32, u32)> {
    if numerator == 0 || denominator == 0 || max_denominator == 0 {
        return None;
    }
    let divisor = gcd_u128(numerator, denominator);
    let numerator = numerator / divisor;
    let denominator = denominator / divisor;
    if denominator <= max_denominator {
        return reduce_rate(numerator, denominator);
    }
    let mut a = numerator;
    let mut b = denominator;
    let mut h_prev: u128 = 0;
    let mut h_curr: u128 = 1;
    let mut k_prev: u128 = 1;
    let mut k_curr: u128 = 0;
    loop {
        let quotient = a / b;
        let h_next = quotient.checked_mul(h_curr)?.checked_add(h_prev)?;
        let k_next = quotient.checked_mul(k_curr)?.checked_add(k_prev)?;
        if k_next > max_denominator {
            break;
        }
        h_prev = h_curr;
        h_curr = h_next;
        k_prev = k_curr;
        k_curr = k_next;
        let remainder = a % b;
        if remainder == 0 {
            break;
        }
        a = b;
        b = remainder;
    }
    if k_curr == 0 || h_curr == 0 {
        return None;
    }
    let numerator = u32::try_from(h_curr).ok()?;
    let denominator = u32::try_from(k_curr).ok()?;
    Some((numerator, denominator))
}

/// Approximate a WebM frame rate with bounded-denominator recovery.
pub(crate) fn webm_rate(numerator: u128, denominator: u128) -> Option<(u32, u32)> {
    bounded_rate(numerator, denominator, WEBM_RATE_MAX_DENOMINATOR)
}

/// Convert media ticks at `timescale` into whole milliseconds.
pub(crate) fn ticks_to_ms(ticks: u128, timescale: u64) -> Option<u64> {
    if timescale == 0 {
        return None;
    }
    let milliseconds = ticks
        .checked_mul(1_000)?
        .checked_div(u128::from(timescale))?;
    u64::try_from(milliseconds).ok()
}

/// Scale media ticks into audio sample frames at `sample_rate`, rounding to the
/// nearest sample frame.
pub(crate) fn ticks_to_audio_frames(
    ticks: u128,
    timescale: u64,
    sample_rate: u32,
) -> Option<u64> {
    if timescale == 0 || sample_rate == 0 {
        return None;
    }
    let timescale = u128::from(timescale);
    let scaled = ticks
        .checked_mul(u128::from(sample_rate))?
        .checked_add(timescale / 2)?
        / timescale;
    u64::try_from(scaled).ok()
}

#[cfg(test)]
mod tests {
    use super::{bounded_rate, reduce_rate};
    use crate::{ContainerFormat, probe_media};

    #[test]
    fn rates_reduce_and_approximate_rounded_nanoseconds() {
        assert_eq!(reduce_rate(60, 2), Some((30, 1)));
        assert_eq!(reduce_rate(30_000, 1_001), Some((30_000, 1_001)));
        assert_eq!(reduce_rate(0, 1), None);
        // 30 fps stored as rounded DefaultDuration nanoseconds.
        assert_eq!(bounded_rate(1_000_000_000, 33_333_333, 10_000), Some((30, 1)));
        // Unsupported random bytes are rejected with a typed error.
        let error = probe_media(b"not a media container").unwrap_err();
        assert_eq!(error.code(), "unsupported");
    }

    #[test]
    fn probes_png_dimensions_from_magic_bytes() {
        let frame = crate::Frame::black(3, 2).unwrap();
        let bytes = crate::encode_png(&frame).unwrap();
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Png);
        assert_eq!((info.width, info.height), (Some(3), Some(2)));
        assert!(info.has_video);
    }

    #[test]
    fn probes_wav_audio_metadata_without_decoding() {
        let audio = crate::AudioBuffer::new(8_000, 2, vec![1; 1_600]).unwrap();
        let bytes = crate::encode_wav_pcm16(&audio).unwrap();
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Wav);
        assert!(!info.has_video);
        assert!(info.has_audio);
        assert_eq!(info.audio_sample_rate, Some(8_000));
        assert_eq!(info.audio_channels, Some(2));
        assert_eq!(info.audio_sample_frames, Some(800));
        assert_eq!(info.audio_duration_ms, Some(100));
    }

    #[test]
    fn probes_mp4_video_and_audio_metadata() {
        let frames = vec![
            crate::Frame::black(16, 16).unwrap(),
            crate::Frame::black(16, 16).unwrap(),
        ];
        let audio = crate::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
        let bytes = crate::encode_h264_mp4(&frames, 30, 1, 80, Some(&audio)).unwrap();
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Mp4);
        assert_eq!((info.width, info.height), (Some(16), Some(16)));
        assert!(info.has_video);
        assert_eq!(info.frame_rate, Some((30, 1)));
        assert_eq!(info.frame_count, Some(2));
        assert_eq!(info.duration_ms, Some(100));
        assert!(info.has_audio);
        assert_eq!(info.audio_sample_rate, Some(8_000));
        assert_eq!(info.audio_channels, Some(1));
        assert_eq!(info.audio_sample_frames, Some(800));
        assert_eq!(info.audio_duration_ms, Some(100));
    }

    #[test]
    fn probes_avi_video_and_audio_metadata() {
        let frames = vec![
            crate::Frame::black(8, 8).unwrap(),
            crate::Frame::black(8, 8).unwrap(),
        ];
        let audio = crate::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
        let bytes =
            crate::encode_mjpeg_avi_with_audio(&frames, 30, 1, 80, &audio).unwrap();
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Avi);
        assert_eq!((info.width, info.height), (Some(8), Some(8)));
        assert!(info.has_video);
        assert_eq!(info.frame_rate, Some((30, 1)));
        assert_eq!(info.frame_count, Some(2));
        assert!(info.has_audio);
        assert_eq!(info.audio_sample_rate, Some(8_000));
        assert_eq!(info.audio_channels, Some(1));
        assert_eq!(info.audio_sample_frames, Some(800));
        assert_eq!(info.audio_duration_ms, Some(100));
    }

    #[test]
    fn probes_webm_video_and_audio_metadata() {
        let frames = vec![
            crate::Frame::black(32, 32).unwrap(),
            crate::Frame::black(32, 32).unwrap(),
        ];
        let mut samples = Vec::with_capacity(9_600);
        for index in 0..9_600usize {
            let phase = (index as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU).sin();
            samples.push((phase * 8_000.0).round() as i16);
        }
        let audio = crate::AudioBuffer::new(48_000, 1, samples).unwrap();
        let bytes =
            crate::encode_vp9_opus_webm(&frames, 30, 1, 80, &audio, 80).unwrap();
        let info = probe_media(&bytes).unwrap();
        assert_eq!(info.container, ContainerFormat::Webm);
        assert_eq!((info.width, info.height), (Some(32), Some(32)));
        assert!(info.has_video);
        assert_eq!(info.frame_rate, Some((30, 1)));
        assert_eq!(info.frame_count, Some(2));
        assert_eq!(info.duration_ms, Some(200));
        assert!(info.has_audio);
        assert_eq!(info.audio_sample_rate, Some(48_000));
        assert_eq!(info.audio_channels, Some(1));
        assert_eq!(info.audio_duration_ms, Some(200));
    }
}
