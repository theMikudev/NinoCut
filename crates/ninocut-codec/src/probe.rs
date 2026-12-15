use std::io::Read;
use std::path::Path;

use crate::CodecError;

/// Container formats the native foundation can identify.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerFormat {
    Png,
    PngSequence,
    Wav,
    Avi,
    Mp4,
    Unknown,
}

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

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
    let mut prefix = [0u8; 12];
    let read = file
        .read(&mut prefix)
        .map_err(|error| CodecError::Io(format!("read {}: {error}", path.display())))?;
    let prefix = &prefix[..read];
    Ok(if prefix.starts_with(&PNG_MAGIC) {
        ContainerFormat::Png
    } else if prefix.len() >= 12 && &prefix[0..4] == b"RIFF" && &prefix[8..12] == b"WAVE" {
        ContainerFormat::Wav
    } else if prefix.len() >= 12 && &prefix[0..4] == b"RIFF" && &prefix[8..12] == b"AVI " {
        ContainerFormat::Avi
    } else if prefix.len() >= 8 && &prefix[4..8] == b"ftyp" {
        ContainerFormat::Mp4
    } else {
        ContainerFormat::Unknown
    })
}
