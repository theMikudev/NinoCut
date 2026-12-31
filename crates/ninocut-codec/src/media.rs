use std::io::Read;
use std::path::Path;

use crate::{CodecError, ContainerFormat, probe_path};

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const PROBE_PREFIX_BYTES: usize = crate::mxf::MXF_SNIFF_PREFIX_BYTES;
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
    /// `raw` or `rle`; DDS/KTX2 `raw`, `bc1`..`bc5`, `bc6h`, or `bc7`, plus
    /// KTX2 `etc2`/`etc2a`).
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
    probe_classified(container, bytes)
}

fn probe_classified(container: ContainerFormat, bytes: &[u8]) -> Result<MediaInfo, CodecError> {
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
        ContainerFormat::Dnx => crate::dnx::probe_dnx_mov(bytes),
        ContainerFormat::Mxf => crate::mxf::probe_mxf(bytes),
        ContainerFormat::Apv => crate::apv::probe_apv(bytes),
        ContainerFormat::Mpeg1Video | ContainerFormat::Mpeg2Video => {
            crate::mpeg2v::probe_mpeg_video(bytes)
        }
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
        ContainerFormat::Jpeg2000 => crate::jpeg2000::probe_jpeg2000(bytes),
        ContainerFormat::Jxl => crate::jxl::probe_jxl(bytes),
        ContainerFormat::Netpbm => crate::netpbm::probe_netpbm(bytes),
        ContainerFormat::Pcx => crate::pcx::probe_pcx(bytes),
        ContainerFormat::Pict => crate::pict::probe_pict(bytes),
        ContainerFormat::SunRaster => crate::sunraster::probe_sunraster(bytes),
        ContainerFormat::SgiRgb => crate::sgi::probe_sgi(bytes),
        ContainerFormat::Xwd => crate::xwd::probe_xwd(bytes),
        ContainerFormat::Dpx => crate::dpx::probe_dpx(bytes),
        ContainerFormat::Cineon => crate::cineon::probe_cineon(bytes),
        ContainerFormat::Emf => crate::emf::probe_emf(bytes),
        ContainerFormat::Wmf => crate::wmf::probe_wmf(bytes),
        ContainerFormat::Xbm => crate::xbm::probe_xbm(bytes),
        ContainerFormat::Xpm => crate::xpm::probe_xpm(bytes),
        ContainerFormat::Psd => crate::psd::probe_psd(bytes),
        ContainerFormat::Avi => crate::avi::probe_avi(bytes),
        ContainerFormat::Mp4 => crate::mp4::probe_mp4(bytes),
        ContainerFormat::MpegTs => crate::mpegts::probe_mpegts(bytes),
        ContainerFormat::Flv => crate::flv::probe_flv(bytes),
        ContainerFormat::Mp3 => crate::mp3::probe_mp3(bytes),
        ContainerFormat::AacAdts => crate::aac::probe_heaac_adts(bytes),
        ContainerFormat::Ac3 => crate::ac3::probe_ac3(bytes),
        ContainerFormat::Eac3 => crate::ac3::probe_eac3(bytes),
        ContainerFormat::WavPack => crate::wavpack::probe_wavpack(bytes),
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

const PROBE_LIMIT_256_MIB: usize = 256 * 1024 * 1024;
const PROBE_LIMIT_512_MIB: usize = 512 * 1024 * 1024;
const PROBE_LIMIT_1_GIB: usize = 1024 * 1024 * 1024;

/// Existing per-container input budgets enforced by the probe parsers.
fn probe_input_limit(container: ContainerFormat) -> Option<(usize, String)> {
    use ContainerFormat::*;
    let (limit, message) = match container {
        Gif => (PROBE_LIMIT_256_MIB, format!("GIF input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Webp => (PROBE_LIMIT_256_MIB, format!("WebP input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Jpeg => (PROBE_LIMIT_256_MIB, format!("JPEG input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Ogg => (PROBE_LIMIT_256_MIB, format!("Ogg input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        OggTheora => (PROBE_LIMIT_1_GIB, "Ogg Theora stream exceeds the native size budget".to_string()),
        H264 => (PROBE_LIMIT_1_GIB, "H.264 bitstream exceeds the native size budget".to_string()),
        Hevc => (PROBE_LIMIT_1_GIB, "HEVC bitstream exceeds the native size budget".to_string()),
        ProRes => (PROBE_LIMIT_1_GIB, "QuickTime movie exceeds the native size budget".to_string()),
        Dnx => (PROBE_LIMIT_1_GIB, "QuickTime movie exceeds the native size budget".to_string()),
        Mxf => (PROBE_LIMIT_1_GIB, "MXF file exceeds the native 1 GiB size budget".to_string()),
        Apv => (PROBE_LIMIT_1_GIB, "APV file exceeds the native 1 GiB size budget".to_string()),
        Mpeg1Video | Mpeg2Video => (PROBE_LIMIT_1_GIB, "MPEG video file exceeds the native 1 GiB size budget".to_string()),
        Wav => (PROBE_LIMIT_256_MIB, format!("WAV input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Aiff | Aifc => (PROBE_LIMIT_256_MIB, format!("AIFF input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Caf => (PROBE_LIMIT_256_MIB, format!("CAF input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Bmp => (PROBE_LIMIT_256_MIB, format!("BMP input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Dds => (PROBE_LIMIT_256_MIB, format!("DDS input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Ktx2 => (PROBE_LIMIT_256_MIB, format!("KTX2 input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Tga => (PROBE_LIMIT_256_MIB, format!("TGA input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Ico | Cur => (PROBE_LIMIT_256_MIB, format!("ICO input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Tiff => (PROBE_LIMIT_256_MIB, format!("TIFF input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Exr => (PROBE_LIMIT_256_MIB, format!("EXR input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Hdr => (PROBE_LIMIT_256_MIB, format!("HDR input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Icns => (PROBE_LIMIT_256_MIB, format!("ICNS input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Avif => (PROBE_LIMIT_256_MIB, format!("AVIF input exceeds the {PROBE_LIMIT_256_MIB}-byte input limit")),
        Heif => (PROBE_LIMIT_256_MIB, format!("HEIF input exceeds the {PROBE_LIMIT_256_MIB}-byte input limit")),
        Qoi => (PROBE_LIMIT_256_MIB, format!("QOI input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Jpeg2000 => (PROBE_LIMIT_256_MIB, format!("JPEG 2000 input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Jxl => (PROBE_LIMIT_256_MIB, format!("JPEG XL input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Netpbm => (PROBE_LIMIT_256_MIB, format!("Netpbm input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Pcx => (PROBE_LIMIT_256_MIB, format!("PCX input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Pict => (PROBE_LIMIT_256_MIB, format!("PICT input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        SunRaster => (PROBE_LIMIT_256_MIB, format!("Sun Raster input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        SgiRgb => (PROBE_LIMIT_256_MIB, format!("SGI RGB input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Xwd => (PROBE_LIMIT_256_MIB, format!("XWD input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Dpx => (PROBE_LIMIT_256_MIB, format!("DPX input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Cineon => (PROBE_LIMIT_256_MIB, format!("Cineon input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Emf => (PROBE_LIMIT_256_MIB, format!("EMF input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Wmf => (PROBE_LIMIT_256_MIB, format!("WMF input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Xbm => (PROBE_LIMIT_256_MIB, format!("XBM input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Xpm => (PROBE_LIMIT_256_MIB, format!("XPM input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Psd => (PROBE_LIMIT_256_MIB, format!("PSD input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        MpegTs => (PROBE_LIMIT_256_MIB, format!("MPEG-TS input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Mp3 => (PROBE_LIMIT_256_MIB, format!("MP3 input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        AacAdts => (PROBE_LIMIT_256_MIB, format!("HE-AAC ADTS input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Ac3 => (PROBE_LIMIT_256_MIB, format!("AC-3 input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Eac3 => (PROBE_LIMIT_256_MIB, format!("E-AC-3 input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        WavPack => (PROBE_LIMIT_256_MIB, format!("WavPack input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Flac => (PROBE_LIMIT_256_MIB, format!("FLAC input exceeds the {PROBE_LIMIT_256_MIB}-byte limit")),
        Flv => (PROBE_LIMIT_512_MIB, format!("FLV input exceeds the {PROBE_LIMIT_512_MIB}-byte limit")),
        IvfVp8 | IvfAv1 => (PROBE_LIMIT_512_MIB, "IVF input exceeds the native 512 MiB size budget".to_string()),
        Matroska => (PROBE_LIMIT_512_MIB, format!("Matroska input exceeds the {PROBE_LIMIT_512_MIB} byte native size budget")),
        Webm => (PROBE_LIMIT_512_MIB, format!("WebM input exceeds the {PROBE_LIMIT_512_MIB} byte native size budget")),
        Avi | Mp4 => (PROBE_LIMIT_1_GIB, format!("media file exceeds the {PROBE_LIMIT_1_GIB}-byte probe limit")),
        _ => return None,
    };
    Some((limit, message))
}

fn read_file_to_len(
    file: &mut std::fs::File,
    mut bytes: Vec<u8>,
    target_len: usize,
    path: &Path,
) -> Result<Vec<u8>, CodecError> {
    let remaining = target_len.saturating_sub(bytes.len());
    bytes.try_reserve_exact(remaining).map_err(|_| {
        CodecError::Io(format!(
            "read {}: unable to allocate {remaining} byte(s)",
            path.display()
        ))
    })?;
    let mut limited = (&mut *file).take(remaining as u64);
    limited
        .read_to_end(&mut bytes)
        .map_err(|error| CodecError::Io(format!("read {}: {error}", path.display())))?;
    Ok(bytes)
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
    let mut file = std::fs::File::open(path)
        .map_err(|error| CodecError::Io(format!("read {}: {error}", path.display())))?;
    let metadata = file
        .metadata()
        .map_err(|error| CodecError::Io(format!("read {}: {error}", path.display())))?;
    let mut total_len = usize::try_from(metadata.len()).map_err(|_| {
        CodecError::Io(format!(
            "read {}: media file is too large to probe",
            path.display()
        ))
    })?;
    let prefix_len = total_len.min(PROBE_PREFIX_BYTES);
    let mut prefix = vec![0u8; prefix_len];
    let mut read = 0usize;
    while read < prefix_len {
        match file.read(&mut prefix[read..]) {
            Ok(0) => break,
            Ok(count) => read += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(CodecError::Io(format!(
                    "read {}: {error}",
                    path.display()
                )));
            }
        }
    }
    if read < prefix_len {
        total_len = read;
    }
    prefix.truncate(read);
    let container = crate::probe::classify_prefix(&prefix);
    if container == ContainerFormat::Unknown {
        return Err(CodecError::Unsupported(
            "media container is not supported natively".to_string(),
        ));
    }
    if prefix.len() == total_len {
        return probe_classified(container, &prefix);
    }
    if let Some((limit, message)) = probe_input_limit(container) {
        if total_len > limit {
            return Err(CodecError::Unsupported(message));
        }
    }
    match container {
        ContainerFormat::Png
        | ContainerFormat::Pcx
        | ContainerFormat::Pict
        | ContainerFormat::Qoi => return probe_classified(container, &prefix),
        ContainerFormat::Dds => {
            return crate::dds::probe_dds_with_len(&prefix, total_len);
        }
        ContainerFormat::SunRaster => {
            return crate::sunraster::probe_sunraster_with_len(&prefix, total_len);
        }
        ContainerFormat::Tga => {
            return crate::tga::probe_tga_with_len(&prefix, total_len);
        }
        ContainerFormat::Bmp => {
            return crate::bmp::probe_bmp_with_len(&prefix, total_len);
        }
        ContainerFormat::Ktx2 => {
            let mut target = prefix.len();
            if prefix.len() >= 80 {
                let level_count =
                    u32::from_le_bytes([prefix[40], prefix[41], prefix[42], prefix[43]]);
                let mip_levels = level_count.max(1);
                if mip_levels <= 32 {
                    let level_index_end = 80usize.saturating_add(mip_levels as usize * 24);
                    target = target.max(level_index_end);
                    let dfd_offset =
                        u32::from_le_bytes([prefix[48], prefix[49], prefix[50], prefix[51]])
                            as usize;
                    let dfd_length =
                        u32::from_le_bytes([prefix[52], prefix[53], prefix[54], prefix[55]])
                            as usize;
                    let kvd_offset =
                        u32::from_le_bytes([prefix[56], prefix[57], prefix[58], prefix[59]])
                            as usize;
                    let kvd_length =
                        u32::from_le_bytes([prefix[60], prefix[61], prefix[62], prefix[63]])
                            as usize;
                    if dfd_offset == level_index_end && dfd_length >= 4 {
                        if let Some(dfd_end) = level_index_end.checked_add(dfd_length) {
                            if dfd_end <= total_len {
                                target = target.max(dfd_end);
                                if kvd_length != 0 && kvd_offset == dfd_end {
                                    if let Some(kvd_end) = dfd_end.checked_add(kvd_length) {
                                        if kvd_end <= total_len {
                                            target = target.max(kvd_end);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let bytes = if target > prefix.len() {
                read_file_to_len(&mut file, prefix, target, path)?
            } else {
                prefix
            };
            return crate::ktx2::probe_ktx2_with_len(&bytes, total_len);
        }
        ContainerFormat::Hdr
        | ContainerFormat::Netpbm
        | ContainerFormat::Jpeg
        | ContainerFormat::Jpeg2000
        | ContainerFormat::Jxl => {
            if let Ok(info) = probe_classified(container, &prefix) {
                return Ok(info);
            }
        }
        _ => {}
    }
    let bytes = read_file_to_len(&mut file, prefix, total_len, path)?;
    probe_classified(container, &bytes)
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
    use super::{bounded_rate, probe_input_limit, probe_media_path, reduce_rate};
    use crate::{ContainerFormat, probe_media};
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn probe_temp_root(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after 1970")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-codec-probe-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).expect("create probe temp root");
        root
    }

    fn write_probe_file(root: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join(name);
        std::fs::write(&path, bytes).expect("write probe fixture");
        path
    }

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

    #[test]
    fn probe_media_path_matches_bytes_probe_for_large_header_formats() {
        let root = probe_temp_root("large-headers");
        let small_frame = crate::Frame::black(2, 2).expect("small frame");
        let padded_len = super::PROBE_PREFIX_BYTES + 4096;
        let padded = |mut bytes: Vec<u8>| {
            assert!(bytes.len() < padded_len);
            bytes.resize(padded_len, 0);
            bytes
        };
        let cases = [
            (
                "image.png",
                padded(crate::encode_png(&small_frame).expect("encode PNG")),
                ContainerFormat::Png,
            ),
            (
                "image.qoi",
                padded(crate::encode_qoi(&small_frame).expect("encode QOI")),
                ContainerFormat::Qoi,
            ),
            (
                "image.pcx",
                padded(crate::encode_pcx(&small_frame).expect("encode PCX")),
                ContainerFormat::Pcx,
            ),
            (
                "image.bmp",
                padded(crate::encode_bmp(&small_frame).expect("encode BMP")),
                ContainerFormat::Bmp,
            ),
            (
                "image.tga",
                padded(crate::encode_tga(&small_frame).expect("encode TGA")),
                ContainerFormat::Tga,
            ),
            (
                "image.dds",
                padded(crate::encode_dds(&small_frame).expect("encode DDS")),
                ContainerFormat::Dds,
            ),
            (
                "image.ras",
                crate::encode_sunraster(&crate::Frame::black(192, 128).expect("sun frame"))
                    .expect("encode Sun Raster"),
                ContainerFormat::SunRaster,
            ),
            (
                "image.ktx2",
                crate::encode_ktx2(&crate::Frame::black(160, 128).expect("ktx2 frame"))
                    .expect("encode KTX2"),
                ContainerFormat::Ktx2,
            ),
        ];
        for (name, bytes, expected_container) in cases {
            assert!(bytes.len() > super::PROBE_PREFIX_BYTES, "{name} must exceed prefix");
            let path = write_probe_file(&root, name, &bytes);
            let from_bytes = probe_media(&bytes).expect("probe bytes");
            assert_eq!(from_bytes.container, expected_container, "{name}");
            let from_path = probe_media_path(&path).expect("probe path");
            assert_eq!(from_path, from_bytes, "{name} path probe mismatch");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn probe_media_path_rejects_large_unknown_and_skips_prefix_only_errors() {
        let root = probe_temp_root("unknown-large");
        let mut unknown = vec![0u8; 16 * 1024];
        unknown[..21].copy_from_slice(b"not a media container");
        let path = write_probe_file(&root, "unknown.bin", &unknown);
        let error = probe_media_path(&path).unwrap_err();
        assert_eq!(error.code(), "unsupported");
        assert_eq!(error.to_string(), "unsupported: media container is not supported natively");
        let bytes_error = probe_media(&unknown).unwrap_err();
        assert_eq!(error.to_string(), bytes_error.to_string());

        let mut bad_png = crate::encode_png(&crate::Frame::black(2, 2).expect("frame"))
            .expect("encode PNG");
        bad_png[25] = 9;
        bad_png.resize(8192, 0);
        let path = write_probe_file(&root, "bad.png", &bad_png);
        let error = probe_media_path(&path).unwrap_err();
        let bytes_error = probe_media(&bad_png).unwrap_err();
        assert_eq!(error.to_string(), bytes_error.to_string());
        assert_eq!(error.code(), "decode");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn probe_input_limits_match_existing_parser_budgets() {
        assert!(probe_input_limit(ContainerFormat::Png).is_none());
        assert!(probe_input_limit(ContainerFormat::Unknown).is_none());
        assert_eq!(
            probe_input_limit(ContainerFormat::Pcx),
            Some((
                crate::MAX_PCX_INPUT_BYTES,
                "PCX input exceeds the 268435456-byte limit".to_string()
            ))
        );
        assert_eq!(
            probe_input_limit(ContainerFormat::Ogg),
            Some((
                super::PROBE_LIMIT_256_MIB,
                "Ogg input exceeds the 268435456-byte limit".to_string()
            ))
        );
        assert_eq!(
            probe_input_limit(ContainerFormat::Dds),
            Some((
                crate::MAX_DDS_INPUT_BYTES,
                "DDS input exceeds the 268435456-byte limit".to_string()
            ))
        );
        assert_eq!(
            probe_input_limit(ContainerFormat::Jpeg2000),
            Some((
                super::PROBE_LIMIT_256_MIB,
                "JPEG 2000 input exceeds the 268435456-byte limit".to_string()
            ))
        );
        assert_eq!(
            probe_input_limit(ContainerFormat::Avi).map(|(limit, _)| limit),
            Some(super::PROBE_LIMIT_1_GIB)
        );
    }
}
