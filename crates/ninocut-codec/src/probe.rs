use std::io::Read;
use std::path::Path;

use crate::CodecError;

/// Container formats the native foundation can identify.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerFormat {
    Png,
    PngSequence,
    Gif,
    Webp,
    Jpeg,
    Jpeg2000,
    Jxl,
    Wav,
    Aiff,
    Aifc,
    Caf,
    Bmp,
    Dds,
    Ktx2,
    Tga,
    Ico,
    Cur,
    Xbm,
    Xpm,
    Tiff,
    Exr,
    Hdr,
    Icns,
    Avif,
    Heif,
    Qoi,
    Netpbm,
    Pcx,
    Pict,
    SunRaster,
    SgiRgb,
    Xwd,
    Dpx,
    Cineon,
    Emf,
    Wmf,
    Psd,
    Avi,
    Mp4,
    MpegTs,
    Flv,
    Mp3,
    AacAdts,
    Ac3,
    Eac3,
    WavPack,
    Flac,
    Webm,
    Matroska,
    Ogg,
    IvfVp8,
    IvfAv1,
    H264,
    Hevc,
    ProRes,
    Dnx,
    Mxf,
    Apv,
    Mpeg1Video,
    Mpeg2Video,
    OggTheora,
    Unknown,
}

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
const JPEG_MAGIC: [u8; 3] = [0xff, 0xd8, 0xff];
const EBML_MAGIC: [u8; 4] = [0x1a, 0x45, 0xdf, 0xa3];
const PROBE_PREFIX_BYTES: usize = crate::mxf::MXF_SNIFF_PREFIX_BYTES;

pub(crate) fn classify_prefix(prefix: &[u8]) -> ContainerFormat {
    if prefix.starts_with(&crate::ktx2::KTX2_IDENTIFIER) {
        ContainerFormat::Ktx2
    } else if crate::jxl::is_jxl_signature_prefix(prefix) {
        ContainerFormat::Jxl
    } else if crate::jpeg2000::is_jpeg2000_signature_prefix(prefix) {
        ContainerFormat::Jpeg2000
    } else if crate::mxf::is_mxf_prefix(prefix) {
        ContainerFormat::Mxf
    } else if crate::apv::is_apv_prefix(prefix) {
        ContainerFormat::Apv
    } else if prefix.starts_with(crate::qoi::QOI_MAGIC) {
        ContainerFormat::Qoi
    } else if prefix.starts_with(crate::psd::PSD_SIGNATURE) {
        ContainerFormat::Psd
    } else if prefix.starts_with(&PNG_MAGIC) {
        ContainerFormat::Png
    } else if prefix.len() >= 12
        && (&prefix[0..4] == b"RIFF" || &prefix[0..4] == b"RF64")
        && &prefix[8..12] == b"WAVE"
    {
        ContainerFormat::Wav
    } else if prefix.len() >= 12 && &prefix[0..4] == b"RIFF" && &prefix[8..12] == b"AVI " {
        ContainerFormat::Avi
    } else if prefix.len() >= 12 && &prefix[0..4] == b"RIFF" && &prefix[8..12] == b"WEBP" {
        ContainerFormat::Webp
    } else if prefix.starts_with(&JPEG_MAGIC) {
        ContainerFormat::Jpeg
    } else if prefix.len() >= 12 && &prefix[0..4] == b"FORM" && &prefix[8..12] == b"AIFF" {
        ContainerFormat::Aiff
    } else if prefix.len() >= 12 && &prefix[0..4] == b"FORM" && &prefix[8..12] == b"AIFC" {
        ContainerFormat::Aifc
    } else if prefix.starts_with(b"caff") {
        ContainerFormat::Caf
    } else if prefix.starts_with(b"OggS") {
        if crate::theora::looks_like_ogg_theora(prefix) {
            ContainerFormat::OggTheora
        } else {
            ContainerFormat::Ogg
        }
    } else if prefix.starts_with(b"fLaC") {
        ContainerFormat::Flac
    } else if prefix.starts_with(b"GIF87a") || prefix.starts_with(b"GIF89a") {
        ContainerFormat::Gif
    } else if prefix.len() >= 12 && &prefix[0..4] == b"DKIF" {
        match &prefix[8..12] {
            b"VP80" => ContainerFormat::IvfVp8,
            b"AV01" => ContainerFormat::IvfAv1,
            _ => ContainerFormat::Unknown,
        }
    } else if crate::aac::looks_like_adts(prefix) {
        ContainerFormat::AacAdts
    } else if crate::ac3::looks_like_eac3(prefix) {
        ContainerFormat::Eac3
    } else if crate::ac3::looks_like_ac3(prefix) {
        ContainerFormat::Ac3
    } else if crate::wavpack::looks_like_wavpack(prefix) {
        ContainerFormat::WavPack
    } else if crate::mp3::looks_like_mp3(prefix) {
        ContainerFormat::Mp3
    } else if prefix.len() >= 8 && &prefix[4..8] == b"ftyp" {
        if crate::avif::looks_like_avif_prefix(prefix) {
            ContainerFormat::Avif
        } else if crate::avif::looks_like_heif_prefix(prefix) {
            ContainerFormat::Heif
        } else if crate::prores::is_prores_mov_prefix(prefix) {
            ContainerFormat::ProRes
        } else if crate::dnx::is_dnx_mov_prefix(prefix) {
            ContainerFormat::Dnx
        } else {
            ContainerFormat::Mp4
        }
    } else if crate::mpegts::looks_like_mpegts(prefix) {
        ContainerFormat::MpegTs
    } else if crate::flv::looks_like_flv(prefix) {
        ContainerFormat::Flv
    } else if crate::pict::looks_like_pict(prefix) {
        ContainerFormat::Pict
    } else if crate::hevc::looks_like_hevc_annexb(prefix) {
        ContainerFormat::Hevc
    } else if crate::h264::looks_like_h264_annexb(prefix) {
        ContainerFormat::H264
    } else if let Some(mpeg2) = crate::mpeg2v::detect_mpeg_video_prefix(prefix) {
        if mpeg2 {
            ContainerFormat::Mpeg2Video
        } else {
            ContainerFormat::Mpeg1Video
        }
    } else if prefix.starts_with(&EBML_MAGIC) {
        match crate::webm::probe_ebml_doctype(prefix) {
            crate::webm::DocTypeProbe::Webm | crate::webm::DocTypeProbe::Incomplete => {
                ContainerFormat::Webm
            }
            crate::webm::DocTypeProbe::Matroska => ContainerFormat::Matroska,
            crate::webm::DocTypeProbe::Other => ContainerFormat::Unknown,
        }
    } else if prefix.len() >= 2 && &prefix[0..2] == b"BM" {
        ContainerFormat::Bmp
    } else if prefix.starts_with(b"DDS ") {
        ContainerFormat::Dds
    } else if prefix.len() >= 4
        && prefix[0] == 0
        && prefix[1] == 0
        && prefix[2] == 1
        && prefix[3] == 0
    {
        ContainerFormat::Ico
    } else if prefix.len() >= 6
        && prefix[0] == 0
        && prefix[1] == 0
        && prefix[2] == 2
        && prefix[3] == 0
        && {
            let count = u16::from_le_bytes([prefix[4], prefix[5]]);
            (1..=256).contains(&count)
        }
    {
        // CUR (type 2) magic plus a valid 1..=256 entry count. An uncompressed
        // true-color TGA starts with [0, 0, 2, 0] as well, but its bytes 4..6
        // are the zero color-map first-entry high byte and color-map length,
        // so a valid CUR entry count cannot collide with a valid type-2 TGA.
        ContainerFormat::Cur
    } else if crate::tga::looks_like_tga(prefix) {
        ContainerFormat::Tga
    } else if prefix.len() >= 4
        && (prefix.starts_with(&[0x49, 0x49, 0x2A, 0x00])
            || prefix.starts_with(&[0x4D, 0x4D, 0x00, 0x2A])
            || prefix.starts_with(&[0x49, 0x49, 0x2B, 0x00])
            || prefix.starts_with(&[0x4D, 0x4D, 0x00, 0x2B]))
    {
        ContainerFormat::Tiff
    } else if prefix.starts_with(&[0x76, 0x2F, 0x31, 0x01]) {
        ContainerFormat::Exr
    } else if prefix.starts_with(b"#?RADIANCE") || prefix.starts_with(b"#?RGBE") {
        ContainerFormat::Hdr
    } else if prefix.starts_with(b"icns") {
        ContainerFormat::Icns
    } else if crate::netpbm::looks_like_netpbm(prefix) {
        ContainerFormat::Netpbm
    } else if crate::xpm::looks_like_xpm(prefix) {
        ContainerFormat::Xpm
    } else if crate::xbm::looks_like_xbm(prefix) {
        ContainerFormat::Xbm
    } else if crate::pcx::looks_like_pcx(prefix) {
        ContainerFormat::Pcx
    } else if crate::sunraster::looks_like_sunraster(prefix) {
        ContainerFormat::SunRaster
    } else if crate::sgi::looks_like_sgi(prefix) {
        ContainerFormat::SgiRgb
    } else if crate::xwd::looks_like_xwd(prefix) {
        ContainerFormat::Xwd
    } else if crate::dpx::looks_like_dpx(prefix) {
        ContainerFormat::Dpx
    } else if crate::cineon::looks_like_cineon(prefix) {
        ContainerFormat::Cineon
    } else if crate::emf::looks_like_emf(prefix) {
        ContainerFormat::Emf
    } else if crate::wmf::looks_like_wmf(prefix) {
        ContainerFormat::Wmf
    } else {
        ContainerFormat::Unknown
    }
}

/// Identify a file or numbered PNG sequence by magic bytes.
pub fn probe_path(path: &Path) -> Result<ContainerFormat, CodecError> {
    if path.is_dir() {
        let has_png = std::fs::read_dir(path)
            .map_err(|error| CodecError::Io(format!("read {}: {error}", path.display())))?
            .filter_map(Result::ok)
            .any(|entry| {
                entry.path().extension().and_then(|value| value.to_str()) == Some("png")
            });
        return Ok(if has_png {
            ContainerFormat::PngSequence
        } else {
            ContainerFormat::Unknown
        });
    }
    let mut file = std::fs::File::open(path)
        .map_err(|error| CodecError::Io(format!("open {}: {error}", path.display())))?;
    let mut prefix = [0u8; PROBE_PREFIX_BYTES];
    let mut read = 0usize;
    while read < prefix.len() {
        match file.read(&mut prefix[read..]) {
            Ok(0) => break,
            Ok(count) => read += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(CodecError::Io(format!("read {}: {error}", path.display())));
            }
        }
    }
    let prefix = &prefix[..read];
    Ok(classify_prefix(prefix))
}

#[cfg(test)]
mod tests {
    use super::{ContainerFormat, classify_prefix};

    fn ebml_prefix_with_doctype(doc_type: &[u8]) -> Vec<u8> {
        let mut payload = Vec::new();
        payload.extend_from_slice(&[0x42, 0x82, 0x80 | (doc_type.len() as u8)]);
        payload.extend_from_slice(doc_type);
        let mut out = vec![0x1a, 0x45, 0xdf, 0xa3, 0x80 | (payload.len() as u8)];
        out.extend_from_slice(&payload);
        out
    }

    #[test]
    fn classifies_container_prefixes() {
        assert_eq!(classify_prefix(&[]), ContainerFormat::Unknown);
        assert_eq!(
            classify_prefix(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]),
            ContainerFormat::Png
        );
        let mut riff = vec![0u8; 12];
        riff[0..4].copy_from_slice(b"RIFF");
        riff[8..12].copy_from_slice(b"WAVE");
        assert_eq!(classify_prefix(&riff), ContainerFormat::Wav);
        riff[8..12].copy_from_slice(b"AVI ");
        assert_eq!(classify_prefix(&riff), ContainerFormat::Avi);
        let mut mp4 = vec![0u8; 12];
        mp4[4..8].copy_from_slice(b"ftyp");
        assert_eq!(classify_prefix(&mp4), ContainerFormat::Mp4);
        assert_eq!(classify_prefix(b"not a container"), ContainerFormat::Unknown);
    }

    #[test]
    fn classifies_gif_webp_mp3_and_flac_prefixes() {
        assert_eq!(classify_prefix(&[0xff, 0xd8, 0xff, 0xe0]), ContainerFormat::Jpeg);
        assert_eq!(classify_prefix(b"OggS"), ContainerFormat::Ogg);
        assert_eq!(classify_prefix(b"GIF87a"), ContainerFormat::Gif);
        assert_eq!(classify_prefix(b"GIF89a"), ContainerFormat::Gif);
        let mut webp = vec![0u8; 12];
        webp[0..4].copy_from_slice(b"RIFF");
        webp[8..12].copy_from_slice(b"WEBP");
        assert_eq!(classify_prefix(&webp), ContainerFormat::Webp);
        assert_eq!(classify_prefix(b"fLaC"), ContainerFormat::Flac);
        assert_eq!(
            classify_prefix(&[0xff, 0xfb, 0x90, 0x00]),
            ContainerFormat::Mp3
        );
        let mut id3 = vec![0u8; 10];
        id3[0..3].copy_from_slice(b"ID3");
        id3[3] = 4;
        id3[6..10].copy_from_slice(&[0, 0, 0, 16]);
        assert_eq!(classify_prefix(&id3), ContainerFormat::Mp3);
        assert_eq!(
            classify_prefix(&[0xff, 0xfb, 0x00, 0x00]),
            ContainerFormat::Unknown
        );
    }

    #[test]
    fn classifies_webm_matroska_and_rejects_other_ebml_doctypes() {
        assert_eq!(
            classify_prefix(&ebml_prefix_with_doctype(b"webm")),
            ContainerFormat::Webm
        );
        assert_eq!(
            classify_prefix(&ebml_prefix_with_doctype(b"WEBM")),
            ContainerFormat::Webm
        );
        assert_eq!(
            classify_prefix(&ebml_prefix_with_doctype(b"matroska")),
            ContainerFormat::Matroska
        );
        assert_eq!(
            classify_prefix(&ebml_prefix_with_doctype(b"other")),
            ContainerFormat::Unknown
        );
        // Truncated EBML header after the magic falls back to Webm by magic.
        assert_eq!(
            classify_prefix(&[0x1a, 0x45, 0xdf, 0xa3, 0x84]),
            ContainerFormat::Webm
        );
    }
}
