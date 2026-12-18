//! Maintainable hardware codec framework.
//!
//! Hardware acceleration is intentionally optional and architecture-light:
//! pure-Rust software codecs remain the deterministic default, and hardware
//! backends are only consulted when a compiled backend explicitly reports
//! itself available for a codec. There are no system libraries, runtime
//! loaders, or device enumeration side effects in the default build.
//!
//! ## Extension point
//!
//! To add a hardware codec backend:
//! 1. Implement [`HardwareBackend`] in a backend module.
//! 2. Add a static instance to [`registered_backends`] at compile time.
//! 3. Report accurate availability from [`HardwareBackend::probe_info`] without
//!    touching devices or mutating global state during `probe_hardware()`.
//! 4. Return `None` from `decode`/`encode` for codecs the backend does not
//!    handle; return `Some(Err(..))` for real hardware failures so callers can
//!    safely fall back to software and surface dispatch metadata.
//!
//! The default registry contains only a platform placeholder that reports
//! `available: false` with an explicit reason. No hardware support is claimed
//! unless a backend can actually execute.

use crate::{CodecError, Frame};

/// Hardware-accelerated codec operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HardwareCodec {
    H264Decode,
    H264Encode,
    HevcDecode,
    HevcEncode,
    Av1Decode,
    Av1Encode,
    Vp9Decode,
    Vp9Encode,
    AacDecode,
    AacEncode,
    OpusDecode,
    OpusEncode,
}

impl HardwareCodec {
    /// All hardware codec operation variants in stable order.
    pub const ALL: [Self; 12] = [
        Self::H264Decode,
        Self::H264Encode,
        Self::HevcDecode,
        Self::HevcEncode,
        Self::Av1Decode,
        Self::Av1Encode,
        Self::Vp9Decode,
        Self::Vp9Encode,
        Self::AacDecode,
        Self::AacEncode,
        Self::OpusDecode,
        Self::OpusEncode,
    ];

    /// Stable machine-readable label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::H264Decode => "h264_decode",
            Self::H264Encode => "h264_encode",
            Self::HevcDecode => "hevc_decode",
            Self::HevcEncode => "hevc_encode",
            Self::Av1Decode => "av1_decode",
            Self::Av1Encode => "av1_encode",
            Self::Vp9Decode => "vp9_decode",
            Self::Vp9Encode => "vp9_encode",
            Self::AacDecode => "aac_decode",
            Self::AacEncode => "aac_encode",
            Self::OpusDecode => "opus_decode",
            Self::OpusEncode => "opus_encode",
        }
    }
}

/// Static description of a compiled hardware codec backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareBackendInfo {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub codecs: Vec<HardwareCodec>,
    pub available: bool,
    pub probe_detail: String,
}

/// Aggregate hardware codec probe result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareCapabilities {
    pub available: bool,
    pub supported: bool,
    pub reason: String,
    pub backends: Vec<HardwareBackendInfo>,
    pub software_codecs: Vec<String>,
}

/// Decode request passed to a hardware backend.
#[derive(Clone, Copy, Debug)]
pub struct HardwareDecodeRequest<'a> {
    pub codec: HardwareCodec,
    pub payload: &'a [u8],
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Encode request passed to a hardware backend.
#[derive(Clone, Copy, Debug)]
pub struct HardwareEncodeRequest<'a> {
    pub codec: HardwareCodec,
    pub frames: &'a [Frame],
    pub fps_numerator: u32,
    pub fps_denominator: u32,
    pub quality: u8,
}

/// Observable metadata for a hardware dispatch failure.
///
/// Callers fall back to the deterministic software path when dispatch returns
/// `Some(Err(..))`; the failing backend id and codec remain visible to tests
/// and diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareDispatchError {
    pub backend_id: String,
    pub codec: HardwareCodec,
    pub message: String,
}

/// Compile-time hardware backend extension point.
pub trait HardwareBackend: Send + Sync {
    /// Deterministic, side-effect-free backend description and availability.
    fn probe_info(&self) -> HardwareBackendInfo;

    /// Attempt hardware decode; `None` means the backend does not handle the
    /// request and dispatch should try another backend or fall back.
    fn decode(&self, _request: &HardwareDecodeRequest<'_>) -> Option<Result<Vec<Frame>, CodecError>> {
        None
    }

    /// Attempt hardware encode; `None` means the backend does not handle the
    /// request and dispatch should try another backend or fall back.
    fn encode(&self, _request: &HardwareEncodeRequest<'_>) -> Option<Result<Vec<u8>, CodecError>> {
        None
    }
}

struct PlatformHardwareBackend;

impl HardwareBackend for PlatformHardwareBackend {
    fn probe_info(&self) -> HardwareBackendInfo {
        HardwareBackendInfo {
            id: "platform-runtime-placeholder".to_string(),
            name: "Platform hardware codec backend (not compiled)".to_string(),
            platform: std::env::consts::OS.to_string(),
            codecs: vec![
                HardwareCodec::H264Decode,
                HardwareCodec::H264Encode,
                HardwareCodec::HevcDecode,
                HardwareCodec::HevcEncode,
                HardwareCodec::Av1Decode,
                HardwareCodec::Av1Encode,
                HardwareCodec::Vp9Decode,
                HardwareCodec::Vp9Encode,
            ],
            available: false,
            probe_detail: "no platform hardware codec backend is compiled into this pure-Rust build; H.264/HEVC use deterministic software fallback and no hardware support is claimed".to_string(),
        }
    }
}

static PLATFORM_BACKEND: PlatformHardwareBackend = PlatformHardwareBackend;

/// Compile-time backend registry.
///
/// New hardware backends are added here as static entries. The default build
/// registers only the unavailable platform placeholder. Unit tests compile a
/// mock backend behind `cfg(test)` to verify the dispatch path without
/// claiming real hardware support.
#[cfg(test)]
static REGISTERED_BACKENDS: [&'static dyn HardwareBackend; 2] =
    [&PLATFORM_BACKEND, &test_support::MOCK_BACKEND];
#[cfg(not(test))]
static REGISTERED_BACKENDS: [&'static dyn HardwareBackend; 1] = [&PLATFORM_BACKEND];

fn registered_backends() -> &'static [&'static dyn HardwareBackend] {
    &REGISTERED_BACKENDS
}

/// Stable list of deterministic software codecs available without hardware.
fn software_codecs() -> Vec<String> {
    [
        "png", "apng", "gif", "webp", "jpeg", "vp8", "vp9", "av1", "h264", "hevc", "prores",
        "theora", "pcm", "mp3", "flac", "aac", "he-aac", "opus", "vorbis",
    ]
    .iter()
    .map(|codec| (*codec).to_string())
    .collect()
}

/// Probe compiled hardware codec backends deterministically without side
/// effects, device access, or runtime library loading.
#[must_use]
pub fn probe_hardware() -> HardwareCapabilities {
    let backends: Vec<HardwareBackendInfo> = registered_backends()
        .iter()
        .map(|backend| backend.probe_info())
        .collect();
    let available = backends.iter().any(|backend| backend.available);
    let supported = available
        && backends
            .iter()
            .any(|backend| backend.available && !backend.codecs.is_empty());
    let reason = if available {
        let names = backends
            .iter()
            .filter(|backend| backend.available)
            .map(|backend| backend.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!("hardware codec backend available: {names}")
    } else {
        "no usable hardware codec backend is available; software codecs remain deterministic and are used as fallback".to_string()
    };
    HardwareCapabilities {
        available,
        supported,
        reason,
        backends,
        software_codecs: software_codecs(),
    }
}

/// Optional hardware decode dispatch seam.
///
/// Returns `None` when no available backend handles `codec`; callers must then
/// use the existing software path unchanged. `Some(Err(..))` reports a hardware
/// failure with backend metadata and callers must fall back safely without
/// corrupting output.
pub fn try_hardware_decode(
    codec: HardwareCodec,
    payload: &[u8],
    width: Option<u32>,
    height: Option<u32>,
) -> Option<Result<Vec<Frame>, HardwareDispatchError>> {
    let request = HardwareDecodeRequest {
        codec,
        payload,
        width,
        height,
    };
    for backend in registered_backends() {
        let info = backend.probe_info();
        if !info.available || !info.codecs.contains(&codec) {
            continue;
        }
        let Some(result) = backend.decode(&request) else {
            continue;
        };
        return Some(match result {
            Ok(frames) if !frames.is_empty() => Ok(frames),
            Ok(_) => Err(HardwareDispatchError {
                backend_id: info.id,
                codec,
                message: "hardware decoder returned no frames".to_string(),
            }),
            Err(error) => Err(HardwareDispatchError {
                backend_id: info.id,
                codec,
                message: error.to_string(),
            }),
        });
    }
    None
}

/// Optional hardware encode dispatch seam.
///
/// Returns `None` when no available backend handles `codec`; callers must then
/// use the existing software path unchanged. `Some(Err(..))` reports a hardware
/// failure with backend metadata and callers must fall back safely without
/// corrupting output.
pub fn try_hardware_encode(
    codec: HardwareCodec,
    frames: &[Frame],
    fps_numerator: u32,
    fps_denominator: u32,
    quality: u8,
) -> Option<Result<Vec<u8>, HardwareDispatchError>> {
    let request = HardwareEncodeRequest {
        codec,
        frames,
        fps_numerator,
        fps_denominator,
        quality,
    };
    for backend in registered_backends() {
        let info = backend.probe_info();
        if !info.available || !info.codecs.contains(&codec) {
            continue;
        }
        let Some(result) = backend.encode(&request) else {
            continue;
        };
        return Some(match result {
            Ok(bytes) if !bytes.is_empty() => Ok(bytes),
            Ok(_) => Err(HardwareDispatchError {
                backend_id: info.id,
                codec,
                message: "hardware encoder returned no bytes".to_string(),
            }),
            Err(error) => Err(HardwareDispatchError {
                backend_id: info.id,
                codec,
                message: error.to_string(),
            }),
        });
    }
    None
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::cell::{Cell, RefCell};
    use std::thread_local;

    use super::{
        HardwareBackend, HardwareBackendInfo, HardwareCodec, HardwareDecodeRequest,
        HardwareEncodeRequest,
    };
    use crate::{CodecError, Frame};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum MockMode {
        Disabled,
        Success,
        Failure,
    }

    thread_local! {
        static MOCK_MODE: Cell<MockMode> = Cell::new(MockMode::Disabled);
        static MOCK_FRAMES: RefCell<Option<Vec<Frame>>> = RefCell::new(None);
        static MOCK_ENCODE_BYTES: RefCell<Option<Vec<u8>>> = RefCell::new(None);
    }

    pub(crate) fn set_mock_mode(mode: MockMode) {
        MOCK_MODE.with(|cell| cell.set(mode));
    }

    pub(crate) fn set_mock_frames(frames: Option<Vec<Frame>>) {
        MOCK_FRAMES.with(|cell| *cell.borrow_mut() = frames);
    }

    pub(crate) fn set_mock_encode_bytes(bytes: Option<Vec<u8>>) {
        MOCK_ENCODE_BYTES.with(|cell| *cell.borrow_mut() = bytes);
    }

    pub(crate) fn reset_mock() {
        set_mock_mode(MockMode::Disabled);
        set_mock_frames(None);
        set_mock_encode_bytes(None);
    }

    fn mock_mode() -> MockMode {
        MOCK_MODE.with(Cell::get)
    }

    fn default_mock_frames() -> Vec<Frame> {
        MOCK_FRAMES.with(|cell| {
            cell.borrow().clone().unwrap_or_else(|| {
                vec![Frame::new(2, 2, [7u8, 21, 42, 255].repeat(4)).expect("mock frame")]
            })
        })
    }

    fn mock_encode_bytes() -> Vec<u8> {
        MOCK_ENCODE_BYTES.with(|cell| {
            cell.borrow()
                .clone()
                .unwrap_or_else(|| vec![0, 0, 0, 1, 0x46, 0x01, 0x50, 0x01])
        })
    }

    pub(crate) struct MockHardwareBackend;

    impl HardwareBackend for MockHardwareBackend {
        fn probe_info(&self) -> HardwareBackendInfo {
            let mode = mock_mode();
            HardwareBackendInfo {
                id: "mock".to_string(),
                name: "Test mock hardware backend".to_string(),
                platform: "test".to_string(),
                codecs: HardwareCodec::ALL.to_vec(),
                available: mode != MockMode::Disabled,
                probe_detail: match mode {
                    MockMode::Disabled => "test mock backend is disabled".to_string(),
                    MockMode::Success => "test mock backend enabled (success)".to_string(),
                    MockMode::Failure => "test mock backend enabled (failure)".to_string(),
                },
            }
        }

        fn decode(
            &self,
            _request: &HardwareDecodeRequest<'_>,
        ) -> Option<Result<Vec<Frame>, CodecError>> {
            match mock_mode() {
                MockMode::Disabled => None,
                MockMode::Success => Some(Ok(default_mock_frames())),
                MockMode::Failure => Some(Err(CodecError::Decode(
                    "mock hardware decode failure".to_string(),
                ))),
            }
        }

        fn encode(
            &self,
            _request: &HardwareEncodeRequest<'_>,
        ) -> Option<Result<Vec<u8>, CodecError>> {
            match mock_mode() {
                MockMode::Disabled => None,
                MockMode::Success => Some(Ok(mock_encode_bytes())),
                MockMode::Failure => Some(Err(CodecError::Encode(
                    "mock hardware encode failure".to_string(),
                ))),
            }
        }
    }

    pub(crate) static MOCK_BACKEND: MockHardwareBackend = MockHardwareBackend;
}

#[cfg(test)]
mod tests {
    use super::test_support::{
        reset_mock, set_mock_encode_bytes, set_mock_frames, set_mock_mode, MockMode,
    };
    use super::{
        probe_hardware, try_hardware_decode, try_hardware_encode, HardwareCodec,
    };
    use crate::Frame;

    #[test]
    fn hardware_probe_is_deterministic_and_honest_without_backends() {
        reset_mock();
        let first = probe_hardware();
        let second = probe_hardware();
        assert_eq!(first, second, "hardware probe must be deterministic");
        assert!(!first.available);
        assert!(!first.supported);
        assert!(first.reason.to_ascii_lowercase().contains("hardware"));
        assert!(
            first
                .backends
                .iter()
                .any(|backend| backend.id == "platform-runtime-placeholder"
                    && !backend.available
                    && backend.probe_detail.contains("no platform hardware")),
            "platform placeholder must document unavailability: {:?}",
            first.backends
        );
        assert!(first.software_codecs.iter().any(|codec| codec == "h264"));
        assert!(try_hardware_decode(HardwareCodec::HevcDecode, b"x", None, None).is_none());
        let frame = Frame::new(2, 2, vec![0; 16]).expect("frame");
        assert!(try_hardware_encode(
            HardwareCodec::HevcEncode,
            &[frame],
            30,
            1,
            80
        )
        .is_none());
        reset_mock();
    }

    #[test]
    fn mock_backend_exercises_probe_and_dispatch_paths() {
        reset_mock();
        set_mock_mode(MockMode::Success);
        let capabilities = probe_hardware();
        assert!(capabilities.available);
        assert!(capabilities.supported);
        assert!(capabilities.reason.contains("mock"));
        let mock = capabilities
            .backends
            .iter()
            .find(|backend| backend.id == "mock")
            .expect("mock backend registered under cfg(test)");
        assert!(mock.available);
        assert!(mock.codecs.contains(&HardwareCodec::HevcDecode));

        let frames = vec![Frame::new(2, 2, [1u8, 2, 3, 255].repeat(4)).expect("frame")];
        set_mock_frames(Some(frames.clone()));
        let decoded = try_hardware_decode(HardwareCodec::HevcDecode, b"payload", None, None)
            .expect("mock dispatch present")
            .expect("mock decode succeeds");
        assert_eq!(decoded, frames);

        set_mock_encode_bytes(Some(b"mock-encoded".to_vec()));
        let frame = Frame::new(2, 2, vec![0; 16]).expect("frame");
        let encoded = try_hardware_encode(
            HardwareCodec::HevcEncode,
            &[frame.clone()],
            30,
            1,
            80,
        )
        .expect("mock dispatch present")
        .expect("mock encode succeeds");
        assert_eq!(encoded, b"mock-encoded".to_vec());

        set_mock_mode(MockMode::Failure);
        let decode_error =
            try_hardware_decode(HardwareCodec::HevcDecode, b"payload", None, None)
                .expect("mock dispatch present")
                .expect_err("mock decode fails");
        assert_eq!(decode_error.backend_id, "mock");
        assert_eq!(decode_error.codec, HardwareCodec::HevcDecode);
        assert!(decode_error.message.contains("mock hardware decode failure"));
        let encode_error = try_hardware_encode(
            HardwareCodec::HevcEncode,
            &[frame],
            30,
            1,
            80,
        )
        .expect("mock dispatch present")
        .expect_err("mock encode fails");
        assert_eq!(encode_error.backend_id, "mock");
        assert_eq!(encode_error.codec, HardwareCodec::HevcEncode);
        assert!(encode_error.message.contains("mock hardware encode failure"));
        reset_mock();
    }
}
