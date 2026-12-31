//! Native codec primitives for NinoCut.
//!
//! This crate is the foundation of ADR 0010: NinoCut-owned, pure-Rust codec
//! I/O. It currently covers PNG/APNG stills and sequences (RGBA8 plus bounded
//! 16-bit grayscale/GA/RGB/RGBA PNG to raw RGBA16 or linear HdrFrame with
//! sRGB transfer), JPEG stills
//! (including CMYK/YCCK and 12/16-bit lossless grayscale), animated GIF,
//! lossless/lossy WebP stills and animated WebP, MJPEG AVI/MP4, H.264 MP4 with
//! AAC-LC, HE-AAC v1, or PCM16 audio, audio-only HE-AAC v1 M4A, native
//! VP9/Opus WebM, AV1/Opus WebM, Matroska MKV (H.264/HEVC/AV1/VP9 video with
//! optional AAC-LC/HE-AAC v1/Opus/FLAC audio), native VP8 and AV1 IVF, raw
//! H.264 Annex-B, HEVC Annex-B,
//! HEVC-in-MP4 ('hvc1'/'hev1' + 'hvcC'), AV1-in-MP4 ('av01' + 'av1C' + optional
//! 'colr' nclx), H.264/HEVC MPEG-TS with optional
//! AAC-LC or HE-AAC v1 ADTS audio, H.264/AAC-LC/HE-AAC v1 FLV
//! (with optional deterministic onMetaData metadata), ProRes MOV (optional
//! PCM16 audio), MXF (SMPTE ST 377-1 OP1a/OP-Atom with VC-3/DNxHD/DNxHR video and
//! optional Broadcast Wave PCM16 audio), raw APV (RFC 9924 `.apv` Access Units,
//! profiles `422-10`/`422-12`/`444-10`/`444-12`/`4444-10`/`4444-12`/`400-10`),
//! Ogg Theora,
//! PCM WAV, Ogg Opus mono/stereo and mapping-family-1 multichannel
//! encode/decode, Ogg Vorbis mono/stereo encode and 1-8 channel decode, Ogg
//! multi-logical-stream decode, Ogg FLAC mapping version 1.0 mux/demux
//! (8/16/24/32-bit, 1-8 channel, 8-192 kHz via extended APIs), FLAC-in-MP4/M4A
//! ISO BMFF mux/demux (`fLaC` sample entry + `dfLa` STREAMINFO, audio-only
//! mux, 8/16/24/32-bit, 1-8 channel, 8-192 kHz via extended APIs), ALAC in
//! M4A/MP4 ISO BMFF (`alac` sample entry + `alac` magic cookie, mono/stereo
//! 16/24-bit, 8-192 kHz), HE-AAC v1
//! ADTS/M4A/MP4 encode/decode, raw AC-3/E-AC-3 decode-only (Dolby Digital /
//! Dolby Digital Plus), raw WavPack (.wv) lossless decode-only v1, MP3
//! CBR/VBR encode with gapless LAME-tag trimming, 8/16/24/32-bit 1-8 channel
//! FLAC, 8/16/24/32-bit AIFF/AIFC PCM (big-endian and AIFC `sowt`), CAF lpcm
//! (integer 8/16/24/32-bit and IEEE float32/float64, big/little endian),
//! WAV float32/64, WAVE_FORMAT_EXTENSIBLE, and RF64/ds64 decode,
//! uncompressed BMP (8-bit palette, 16-bit 555/565, 24-bit BGR, 32-bit BGRA),
//! TGA (uncompressed/RLE true-color, grayscale, and color-mapped), DDS
//! (uncompressed bitmask RGBA/BGRA/RGB/L8/A8, R5G6B5, DXT1/DXT3/DXT5,
//! ATI1/BC4U/BC4_UNORM, ATI2/BC5U, and DX10 formats including BC6H_UF16/SF16
//! and BC7_UNORM/SRGB), KTX2 (uncompressed 2D 8-bit R8/R8G8/RGB/BGR/RGBA/BGRA
//! UNORM/SRGB plus BC1_RGB/BC1_RGBA/BC3/BC4/BC5/BC6H/BC7 and ETC2_R8G8B8/
//! ETC2_R8G8B8A8 block-compressed 2D top-level mip with partial-block crop),
//! ICO/CUR
//! (embedded PNG or BMP DIB entries; CUR hotspots validated and ignored for
//! selection), XBM (bit 1 opaque black / bit 0 transparent, deterministic
//! alpha-threshold encode), XPM (XPM3 palette subset with #RGB/#RRGGBB/#RRGGBBAA,
//! None/background, 1-4 character symbols, deterministic lossless encode),
//! baseline TIFF stills (8-bit
//! grayscale/RGB/RGBA, uncompressed/Deflate/LZW), OpenEXR HDR stills
//! (half/float RGB/RGBA/grayscale to linear f32 RGBA and RGBA8, deterministic
//! uncompressed f32 RGBA encode), AVIF still images (own bounded ISO BMFF
//! parser/muxer, pure-Rust rav1d/rav1e AV1 8-bit 4:2:0 plus optional
//! monochrome alpha), HEIF/HEIC still images (own bounded ISO BMFF parser/muxer,
//! pure-Rust HEVC Main 8-bit 4:2:0 primary item, opaque encode), PCX
//! (ZSoft PCX versions 0/2/3/4/5, raw/RLE scanlines, 1/2/4-bit 1..=4-plane
//! 16-color indexed, 8-bit 1-plane VGA-palette indexed, 8-bit 3-plane RGB,
//! 8-bit 4-plane straight RGBA decode, deterministic 24-bit RGB RLE encode),
//! Sun Raster (big-endian 32-byte header, raw types 0/1/3 and byte-run RLE
//! type 2, 1/8/24/32-bit depths, equal-RGB colormaps, deterministic 24-bit
//! BGR standard encode), SGI RGB (.sgi/.rgb/.bw/.rgba big-endian 512-byte
//! header, verbatim/RLE bpc=1, 1..=4 channels to straight RGBA8, deterministic
//! 24-bit RGB verbatim encode), XWD (X Window Dump v7 big-endian header,
//! ZPixmap/XYBitmap/XYPixmap with Xlib XY packing, TrueColor masks/indexed
//! tables/grayscale, deterministic 32-bit TrueColor encode), DPX (big/little-endian header, 8/10/16-bit
//! single-element Luma/RGB/RGBA/ABGR raw data with packed and filled 10-bit
//! packings, deterministic 10-bit RGB filled Method A big-endian encode),
//! Cineon (.cin big-endian 1024-byte header, 10-bit RGB three-samples-per-word
//! 32-bit big-endian packing to opaque RGBA8, deterministic 10-bit RGB encode),
//! EMF/WMF (Windows Enhanced/Metafile little-endian record streams with a
//! bounded raster-record subset composited onto opaque white RGBA8, typed
//! Unsupported errors for vector/text/other records, deterministic
//! STRETCHDIBITS/STRETCHDIB encode), QOI
//! (lossless RGB/RGBA straight-alpha decode/encode), JPEG XL still images
//! (decode-only raw codestream and container, straight-alpha RGBA8 frame 0), JPEG 2000 still images (JP2/JPH boxes and raw J2K codestreams decode frame 0 to straight-alpha RGBA8, deterministic lossless JP2/J2K encode),
//! Netpbm (P1-P7
//! PBM/PGM/PPM/PAM decode, deterministic P6 PPM encode), PSD (v1 composite
//! RGB/Grayscale/CMYK 8/16-bit Raw/RLE decode, deterministic minimal RGB8/RGBA8
//! encode), Radiance HDR (RGBE/XYZE RGBE RLE and raw to
//! linear f32 RGBA and RGBA8, deterministic RGBE encode), ICNS (PNG-bearing
//! modern entries plus legacy ARGB/RGB RLE and masks, deterministic PNG-bearing
//! encode), and an optional deterministic hardware
//! codec dispatch framework with
//! honest software fallback. Containers and codecs outside that native subset
//! expose typed unsupported errors and are never accepted silently.

#![deny(unsafe_code)]

/// Maximum total decoded RGBA8 pixel bytes retained by a native video decode
/// (8 GiB). This is a bounded denial-of-service limit, not an input file limit:
/// for example, 356 full-HD frames at 1920x1080 RGBA8 are 2,952,806,400 bytes
/// (~2.75 GiB), while 8 GiB caps a single decode at roughly 1024 full-HD
/// frames or 258 4K UHD frames. Encoded bitstream/input limits stay smaller
/// and are checked separately.
pub const MAX_NATIVE_DECODED_BYTES: u64 = 8 * 1024 * 1024 * 1024;

mod aac;
mod ac3;
mod alac;
mod aiff;
mod apng;
mod apv;
mod av1;
mod avif;
#[allow(unsafe_code)]
mod av1_ffi;
mod avi;
mod bc67;
mod bmp;
mod cineon;
mod dpx;
mod caf;
mod dds;
mod dib;
mod emf;
mod flac;
mod flv;
mod frame;
mod gif_codec;
mod h264;
mod hardware;
mod hdr;
mod icns;
mod ico;
#[allow(unsafe_code)]
#[cfg(windows)]
mod hardware_windows;
mod heif;
mod hevc;
mod ivf;
mod jpeg;
mod jpeg2000;
mod jxl;
mod ktx2;
mod matroska;
mod dnx;
mod media;
mod mp3;
mod mp4;
mod mxf;
mod mpegts;
mod netpbm;
mod ogg;
mod ogg_flac;
mod openexr;
mod opus;
mod mpeg2v;
mod pcx;
mod pict;
mod png_codec;
mod probe;
mod psd;
mod qoi;
mod prores;
mod sgi;
mod sunraster;
mod tga;
mod theora;
mod tiff;
mod vp8;
mod vp9;
mod wav;
mod wavpack;
mod webm;
mod webp;
mod wmf;
mod xbm;
mod xpm;
mod xwd;
mod yuv;

pub use aiff::{
    AiffCompression, MAX_AIFF_CHANNELS, MAX_AIFF_INPUT_BYTES, MAX_AIFF_OUTPUT_BYTES,
    MAX_AIFF_SAMPLE_RATE, MAX_AIFF_SAMPLES, MIN_AIFF_SAMPLE_RATE, decode_aiff_pcm16,
    decode_aiff_pcm_extended, encode_aifc_pcm_extended, encode_aiff_pcm16,
    encode_aiff_pcm_extended,
};
pub use caf::{
    MAX_CAF_CHANNELS, MAX_CAF_INPUT_BYTES, MAX_CAF_OUTPUT_BYTES, MAX_CAF_SAMPLES,
    decode_caf_float, decode_caf_pcm16, decode_caf_pcm_extended, encode_caf_float,
    encode_caf_float32, encode_caf_float64, encode_caf_pcm16, encode_caf_pcm_extended,
};
pub use alac::{
    AlacAudio, AlacConfig, DEFAULT_ALAC_FRAME_LENGTH, MAX_ALAC_CODED_BYTES, MAX_ALAC_FRAME_LENGTH,
    MAX_ALAC_PCM_SAMPLES, MAX_ALAC_SAMPLE_RATE, MIN_ALAC_SAMPLE_RATE, decode_alac_frame_channels,
    decode_alac_frames, encode_alac_frames,
};
pub use apng::encode_apng;
pub use apv::{
    ApvProfile, MAX_APV_BYTES, MAX_APV_DIMENSION, MAX_APV_FRAMES, MAX_APV_PBUS_PER_AU,
    MAX_APV_PIXELS, decode_apv, encode_apv, probe_apv,
};
pub use mpeg2v::{
    MAX_MPEG2_BYTES, MAX_MPEG2_DIMENSION, MAX_MPEG2_FRAMES, MAX_MPEG2_PIXELS, decode_mpeg_video,
    probe_mpeg_video,
};
pub use av1::{decode_av1_ivf, encode_av1_ivf};
pub use avif::{
    MAX_AVIF_DIMENSION, MAX_AVIF_INPUT_BYTES, MAX_AVIF_OUTPUT_BYTES, MAX_AVIF_PIXELS, decode_avif,
    encode_avif,
};
pub use bmp::{
    MAX_BMP_DIMENSION, MAX_BMP_INPUT_BYTES, MAX_BMP_OUTPUT_BYTES, MAX_BMP_PIXELS, decode_bmp,
    encode_bmp,
};
pub use dds::{
    MAX_DDS_DIMENSION, MAX_DDS_INPUT_BYTES, MAX_DDS_OUTPUT_BYTES, MAX_DDS_PIXELS, decode_dds,
    encode_dds,
};
pub use ico::{
    MAX_ICO_DIMENSION, MAX_ICO_ENTRIES, MAX_ICO_INPUT_BYTES, MAX_ICO_OUTPUT_BYTES, decode_cur,
    decode_ico, encode_cur, encode_ico,
};
pub use avi::{
    decode_mjpeg_avi, decode_mjpeg_avi_audio, encode_mjpeg_avi, encode_mjpeg_avi_with_audio,
};
pub use aac::{decode_heaac_adts, encode_heaac_adts};
pub use ac3::{
    MAX_AC3_CODED_BYTES, MAX_AC3_FRAMES, MAX_AC3_PCM_SAMPLES, decode_ac3, decode_eac3,
};
pub use wavpack::{
    MAX_WAVPACK_BLOCKS, MAX_WAVPACK_CODED_BYTES, MAX_WAVPACK_PCM_SAMPLES, decode_wavpack,
};
pub use flac::{
    FlacAudio, decode_flac, decode_flac_extended, encode_flac, encode_flac_extended,
};
pub use flv::{
    FlvAudio, FlvAudioCodec, FlvAudioFrame, FlvAudioTrack, FlvDemux, FlvLimits, FlvMetadata,
    FlvMuxOptions, FlvVideoSample, FlvVideoTrack, MAX_FLV_AUDIO_FRAMES, MAX_FLV_INPUT_BYTES,
    MAX_FLV_OUTPUT_BYTES, MAX_FLV_SCRIPT_BYTES, MAX_FLV_TAG_BYTES, MAX_FLV_TAGS,
    MAX_FLV_TIMESTAMP_MS, MAX_FLV_VIDEO_FRAMES, decode_flv, decode_flv_audio, demux_flv,
    demux_flv_with_limits, encode_flv, encode_h264_flv,
};
pub use frame::Frame;
pub use gif_codec::{decode_gif, decode_gif_animation, encode_gif, GifAnimation};
pub use hardware::{
    probe_hardware, try_hardware_decode, try_hardware_encode, HardwareBackend,
    HardwareBackendInfo, HardwareCapabilities, HardwareCodec, HardwareDecodeRequest,
    HardwareDispatchError, HardwareEncodeRequest,
};
pub use h264::{decode_h264_annexb, encode_h264_annexb};
pub use hdr::{
    MAX_HDR_DIMENSION, MAX_HDR_INPUT_BYTES, MAX_HDR_OUTPUT_BYTES, MAX_HDR_PIXELS,
    MAX_HDR_WORKING_BYTES, decode_hdr, decode_hdr_rgba8, encode_hdr, encode_hdr_rgba8,
};
pub use heif::{
    MAX_HEIF_DIMENSION, MAX_HEIF_INPUT_BYTES, MAX_HEIF_OUTPUT_BYTES, MAX_HEIF_PIXELS, decode_heif,
    encode_heif,
};
pub use hevc::{decode_hevc_annexb, encode_hevc_annexb};
pub use icns::{
    MAX_ICNS_DIMENSION, MAX_ICNS_ENTRIES, MAX_ICNS_INPUT_BYTES, MAX_ICNS_OUTPUT_BYTES,
    MAX_ICNS_PIXELS, decode_icns, encode_icns,
};
pub use jpeg::{decode_jpeg, encode_jpeg};
pub use ktx2::{
    MAX_KTX2_DIMENSION, MAX_KTX2_INPUT_BYTES, MAX_KTX2_OUTPUT_BYTES, MAX_KTX2_PIXELS, decode_ktx2,
    encode_ktx2,
};
pub use jpeg2000::{
    MAX_JPEG2000_DIMENSION, MAX_JPEG2000_INPUT_BYTES, MAX_JPEG2000_OUTPUT_BYTES,
    MAX_JPEG2000_PIXELS, MAX_JPEG2000_WORKING_BYTES, decode_jpeg2000, encode_jpeg2000,
    encode_jpeg2000_j2k,
};
pub use jxl::{
    MAX_JXL_DIMENSION, MAX_JXL_INPUT_BYTES, MAX_JXL_OUTPUT_BYTES, MAX_JXL_PIXELS,
    MAX_JXL_WORKING_BYTES, decode_jxl,
};
pub use matroska::{
    MkvAudioCodec, MkvAudioConfig, MkvVideoCodec, decode_native_mkv, encode_mkv,
};
pub use media::{MediaInfo, probe_media, probe_media_path};
pub use mp3::{decode_mp3, encode_mp3, encode_mp3_vbr};
pub use mp4::{
    Av1Mp4Colr, Av1Mp4Config, HevcMp4Config, decode_alac_m4a, decode_alac_m4a_extended,
    decode_alac_mp4, decode_alac_mp4_extended, decode_flac_m4a, decode_flac_m4a_extended,
    decode_flac_mp4, decode_flac_mp4_extended, decode_m4a, decode_mjpeg_mp4,
    decode_native_mp4, decode_opus_m4a, decode_opus_mp4, encode_alac_m4a,
    encode_alac_m4a_extended, encode_alac_mp4, encode_alac_mp4_extended, encode_av1_aac_mp4,
    encode_av1_aac_mp4_with_bitrate, encode_av1_heaac_mp4, encode_av1_mp4, encode_flac_m4a,
    encode_flac_m4a_extended, encode_flac_mp4, encode_flac_mp4_extended, encode_h264_aac_mp4,
    encode_h264_aac_mp4_with_bitrate, encode_h264_heaac_mp4, encode_h264_mp4,
    encode_heaac_m4a, encode_hevc_aac_mp4, encode_hevc_aac_mp4_with_bitrate,
    encode_hevc_heaac_mp4, encode_hevc_mp4, encode_mjpeg_mp4, encode_opus_m4a,
    encode_opus_mp4, extract_av1_mp4_config, extract_hevc_mp4_config,
};
pub use mpegts::{
    MAX_MPEGTS_AUDIO_FRAMES, MAX_MPEGTS_INPUT_BYTES, MAX_MPEGTS_OUTPUT_BYTES,
    MAX_MPEGTS_PACKETS, MAX_MPEGTS_PAYLOAD_BYTES, MAX_MPEGTS_PES_BYTES, MpegTsAudio,
    MpegTsAudioCodec, MpegTsAudioTrack, MpegTsDemux, MpegTsLimits, MpegTsVideoCodec,
    MpegTsVideoTrack, decode_mpegts, decode_mpegts_audio, demux_mpegts,
    demux_mpegts_with_limits, encode_h264_mpegts, encode_hevc_mpegts, encode_mpegts,
};
pub use netpbm::{
    MAX_NETPBM_DIMENSION, MAX_NETPBM_INPUT_BYTES, MAX_NETPBM_OUTPUT_BYTES, MAX_NETPBM_PIXELS,
    decode_netpbm, encode_netpbm,
};
pub use ogg::{
    decode_ogg, decode_ogg_opus, decode_ogg_stream, decode_ogg_streams, decode_ogg_vorbis,
    encode_ogg_opus, encode_ogg_vorbis, ogg_stream_serials,
};
pub use ogg_flac::{
    decode_ogg_flac, decode_ogg_flac_extended, decode_ogg_flac_stream_extended,
    encode_ogg_flac, encode_ogg_flac_extended, probe_ogg_flac,
};
pub use openexr::{
    HdrFrame, MAX_EXR_DIMENSION, MAX_EXR_INPUT_BYTES, MAX_EXR_OUTPUT_BYTES, MAX_EXR_PIXELS,
    decode_exr, decode_exr_rgba8, encode_exr, encode_exr_rgba8, hdr_to_frame,
};
pub use pcx::{
    MAX_PCX_DIMENSION, MAX_PCX_INPUT_BYTES, MAX_PCX_OUTPUT_BYTES, MAX_PCX_PIXELS,
    MAX_PCX_WORKING_BYTES, decode_pcx, encode_pcx,
};
pub use pict::{
    MAX_PICT_DIMENSION, MAX_PICT_INPUT_BYTES, MAX_PICT_OUTPUT_BYTES, MAX_PICT_PIXELS,
    MAX_PICT_WORKING_BYTES, decode_pict, encode_pict,
};
pub use png_codec::{
    MAX_PNG_DIMENSION, MAX_PNG_INPUT_BYTES, MAX_PNG_INTERMEDIATE_BYTES, MAX_PNG_OUTPUT_BYTES,
    MAX_PNG_PIXELS, Png16Frame, decode_apng, decode_png, decode_png16, decode_png_hdr,
    encode_png, encode_png16, encode_png_hdr, read_png_sequence, write_png_sequence,
};
pub use dnx::{
    DnxProfile, decode_dnx_mov, decode_dnx_mov_with_audio, encode_dnx_mov,
    encode_dnx_mov_with_audio,
};
pub use mxf::{
    MAX_MXF_AUDIO_BYTES, MAX_MXF_AUDIO_CHANNELS, MAX_MXF_AUDIO_FRAMES, MAX_MXF_BYTES,
    MAX_MXF_DIMENSION, MAX_MXF_FRAMES, MxfPattern, decode_mxf, decode_mxf_with_audio, encode_mxf,
    encode_mxf_with_audio, encode_mxf_with_pattern,
};
pub use probe::{probe_path, ContainerFormat};
pub use prores::{
    decode_prores_mov, decode_prores_mov_with_audio, encode_prores_mov,
    encode_prores_mov_with_audio, ProResProfile,
};
pub use psd::{
    MAX_PSD_DIMENSION, MAX_PSD_INPUT_BYTES, MAX_PSD_OUTPUT_BYTES, MAX_PSD_PIXELS, decode_psd,
    encode_psd,
};
pub use qoi::{
    MAX_QOI_DIMENSION, MAX_QOI_INPUT_BYTES, MAX_QOI_OUTPUT_BYTES, MAX_QOI_PIXELS, decode_qoi,
    encode_qoi,
};
pub use sgi::{
    MAX_SGI_DIMENSION, MAX_SGI_INPUT_BYTES, MAX_SGI_OUTPUT_BYTES, MAX_SGI_PIXELS,
    MAX_SGI_WORKING_BYTES, decode_sgi_rgb, encode_sgi_rgb,
};
pub use sunraster::{
    MAX_SUNRASTER_COLORS, MAX_SUNRASTER_DIMENSION, MAX_SUNRASTER_INPUT_BYTES,
    MAX_SUNRASTER_OUTPUT_BYTES, MAX_SUNRASTER_PIXELS, MAX_SUNRASTER_WORKING_BYTES,
    decode_sunraster, encode_sunraster,
};
pub use tga::{
    MAX_TGA_DIMENSION, MAX_TGA_INPUT_BYTES, MAX_TGA_OUTPUT_BYTES, MAX_TGA_PIXELS, decode_tga,
    encode_tga, encode_tga_rle,
};
pub use xbm::{
    MAX_XBM_DIMENSION, MAX_XBM_INPUT_BYTES, MAX_XBM_OUTPUT_BYTES, MAX_XBM_PIXELS, decode_xbm,
    encode_xbm,
};
pub use xpm::{
    MAX_XPM_COLORS, MAX_XPM_DIMENSION, MAX_XPM_INPUT_BYTES, MAX_XPM_OUTPUT_BYTES, MAX_XPM_PIXELS,
    decode_xpm, encode_xpm,
};
pub use cineon::{
    MAX_CINEON_DIMENSION, MAX_CINEON_INPUT_BYTES, MAX_CINEON_OUTPUT_BYTES, MAX_CINEON_PIXELS,
    MAX_CINEON_WORKING_BYTES, decode_cineon, encode_cineon,
};
pub use emf::{
    MAX_EMF_COMPOSITE_PIXELS, MAX_EMF_DIMENSION, MAX_EMF_INPUT_BYTES, MAX_EMF_OUTPUT_BYTES,
    MAX_EMF_PIXELS, MAX_EMF_WORKING_BYTES, decode_emf, encode_emf,
};
pub use wmf::{
    MAX_WMF_COMPOSITE_PIXELS, MAX_WMF_DIMENSION, MAX_WMF_INPUT_BYTES, MAX_WMF_OUTPUT_BYTES,
    MAX_WMF_PIXELS, MAX_WMF_WORKING_BYTES, decode_wmf, encode_wmf,
};
pub use dpx::{
    MAX_DPX_DIMENSION, MAX_DPX_INPUT_BYTES, MAX_DPX_OUTPUT_BYTES, MAX_DPX_PIXELS,
    MAX_DPX_WORKING_BYTES, decode_dpx, encode_dpx,
};
pub use xwd::{
    MAX_XWD_COLORS, MAX_XWD_DIMENSION, MAX_XWD_INPUT_BYTES, MAX_XWD_OUTPUT_BYTES,
    MAX_XWD_PIXELS, MAX_XWD_TRUECOLOR_COLORS, MAX_XWD_WORKING_BYTES, decode_xwd, encode_xwd,
};
pub use theora::{decode_theora_ogv, encode_theora_ogv};
pub use tiff::{
    MAX_TIFF_DIMENSION, MAX_TIFF_INPUT_BYTES, MAX_TIFF_OUTPUT_BYTES, MAX_TIFF_PIXELS, decode_tiff,
    encode_tiff,
};
pub use vp8::{decode_vp8_ivf, encode_vp8_ivf};
pub use wav::{
    decode_wav_float, decode_wav_pcm16, decode_wav_pcm_extended, encode_wav_float,
    encode_wav_float32, encode_wav_float64, encode_wav_pcm16, encode_wav_pcm_extended,
    AudioBuffer, FloatAudio, MAX_WAV_INPUT_BYTES, MAX_WAV_OUTPUT_BYTES, MAX_WAV_SAMPLES,
};
pub use webm::{
    decode_native_webm, encode_av1_opus_webm, encode_av1_webm, encode_vp9_opus_webm,
    encode_vp9_webm,
};
pub use webp::{
    WebpAnimation, decode_webp, decode_webp_animation, decode_webp_animation_with_timing,
    decode_webp_frames, encode_webp, encode_webp_animation, encode_webp_lossy,
};


/// Typed failure from a native codec operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    /// Frame dimensions and pixel buffer length disagree.
    InvalidFrame(String),
    /// Input could not be decoded.
    Decode(String),
    /// Output could not be encoded.
    Encode(String),
    /// The format or feature is not implemented natively yet.
    Unsupported(String),
    /// Filesystem or stream I/O failed.
    Io(String),
}

impl CodecError {
    /// Stable machine-readable error code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidFrame(_) => "invalid_frame",
            Self::Decode(_) => "decode",
            Self::Encode(_) => "encode",
            Self::Unsupported(_) => "unsupported",
            Self::Io(_) => "io",
        }
    }
}

impl std::fmt::Display for CodecError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidFrame(message) => write!(formatter, "invalid frame: {message}"),
            Self::Decode(message) => write!(formatter, "decode failed: {message}"),
            Self::Encode(message) => write!(formatter, "encode failed: {message}"),
            Self::Unsupported(message) => write!(formatter, "unsupported: {message}"),
            Self::Io(message) => write!(formatter, "I/O failed: {message}"),
        }
    }
}

impl std::error::Error for CodecError {}

#[cfg(test)]
mod tests {
    use super::MAX_NATIVE_DECODED_BYTES;

    #[test]
    fn native_decoded_budget_covers_full_hd_self_verification() {
        assert_eq!(MAX_NATIVE_DECODED_BYTES, 8 * 1024 * 1024 * 1024);
        let full_hd_frame = 1920u64 * 1080 * 4;
        let frames_356 = full_hd_frame.checked_mul(356).expect("no overflow");
        assert_eq!(frames_356, 2_952_806_400);
        assert!(frames_356 > 1024 * 1024 * 1024);
        assert!(frames_356 <= MAX_NATIVE_DECODED_BYTES);
        let uhd_frame = 3840u64 * 2160 * 4;
        assert!(uhd_frame.checked_mul(60).expect("no overflow") <= MAX_NATIVE_DECODED_BYTES);
        // The budget stays bounded: 100001 full-HD RGBA frames exceed it.
        assert!(
            full_hd_frame
                .checked_mul(100_001)
                .expect("no overflow")
                > MAX_NATIVE_DECODED_BYTES
        );
    }
}
