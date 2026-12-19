//! Optional Windows Media Foundation hardware codec backend (ADR 0038).
//!
//! This module is compiled only on Windows and uses Microsoft Media Foundation
//! through the windows crate's target-specific dependency. It wires hardware
//! H.264 and HEVC decode and encode and reports availability only from hardware
//! MFTs enumerated with MFT_ENUM_FLAG_HARDWARE; AV1, VP9, and audio hardware
//! codecs remain unwired. Any Media Foundation failure is returned as a typed
//! CodecError so callers fall back to the deterministic software codec without
//! corrupting output.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::{Mutex, OnceLock};

use windows::core::{Error as WindowsError, GUID, HRESULT};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::MediaFoundation::{
    eAVEncH264VProfile_Main, eAVEncH265VProfile_Main_420_8, IMFActivate, IMFMediaType, IMFSample,
    IMFTransform, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFShutdown, MFStartup,
    MFTEnumEx, MFT_CATEGORY_VIDEO_DECODER, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_TYPE, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MFMediaType_Video,
    MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_NV12, MFVideoFormat_RGB32,
    MFVideoInterlace_Progressive,
    MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_MPEG_SEQUENCE_HEADER,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_LOW_LATENCY, MF_TRANSFORM_ASYNC,
    MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MFSTARTUP_FULL,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
};

use crate::hardware::{
    bgrx_to_rgba8, insert_hevc_prefix_sei, nv12_to_rgba8, prepare_annex_b_h264,
    prepare_annex_b_hevc, rgba_frame_to_bgrx, rgba_frame_to_nv12_labeled,
    split_h264_access_units, split_hevc_access_units, HardwareBackend, HardwareBackendInfo,
    HardwareCodec, HardwareDecodeRequest, HardwareEncodeRequest,
};
use crate::{CodecError, Frame};

const BACKEND_ID: &str = "windows-media-foundation";
const MAX_DIMENSION: u32 = 8192;
const MAX_FRAMES: usize = 100_000;
const MAX_DECODED_BYTES: u64 = crate::MAX_NATIVE_DECODED_BYTES;
const MAX_ENCODED_BYTES: usize = 512 * 1024 * 1024;
const MAX_SAMPLE_BYTES: u32 = 320 * 1024 * 1024;
const MAX_PARAMETER_SET_BYTES: usize = 1024 * 1024;
const MAX_ACTIVATES: usize = 256;
const MAX_OUTPUT_TYPES: u32 = 64;
const MAX_STREAM_CHANGES: u32 = 8;
const MAX_DRAIN_ITERATIONS: usize = 200_000;
const DECODE_FRAME_DURATION_HNS: i64 = 333_333;
const FALLBACK_ENCODER_OUTPUT_BYTES: u32 = 4 * 1024 * 1024;
const TICKS_PER_SECOND: i64 = 10_000_000;

#[derive(Clone, Copy)]
enum Op {
    Decode,
    Encode,
}

impl Op {
    fn error(self, message: impl Into<String>) -> CodecError {
        match self {
            Self::Decode => CodecError::Decode(message.into()),
            Self::Encode => CodecError::Encode(message.into()),
        }
    }

    fn hresult(self, context: &str, code: HRESULT) -> CodecError {
        self.error(format!("{context}: {}", hr_string(code)))
    }
}

fn hr_string(code: HRESULT) -> String {
    format!("0x{:08X}", code.0 as u32)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VideoCodec {
    H264,
    Hevc,
}

impl VideoCodec {
    fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
        }
    }

    fn subtype(self) -> GUID {
        match self {
            Self::H264 => MFVideoFormat_H264,
            Self::Hevc => MFVideoFormat_HEVC,
        }
    }

    fn profile(self) -> u32 {
        match self {
            Self::H264 => eAVEncH264VProfile_Main.0 as u32,
            Self::Hevc => eAVEncH265VProfile_Main_420_8.0 as u32,
        }
    }
}

static MF_SESSION_COUNT: Mutex<usize> = Mutex::new(0);

struct ComGuard {
    initialized: bool,
}

impl ComGuard {
    fn init() -> Result<Self, String> {
        // SAFETY: CoInitializeEx is called with a null reserved pointer on the current thread; the reservation argument is documented as reserved and must be null.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        match result {
            Ok(()) => Ok(Self { initialized: true }),
            Err(error) if error.code().0 == RPC_E_CHANGED_MODE.0 => {
                Ok(Self { initialized: false })
            }
            Err(error) => Err(format!("CoInitializeEx failed: {}", hr_string(error.code()))),
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: balances the successful CoInitializeEx call on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

struct MfGuard {
    active: bool,
}

impl MfGuard {
    fn start() -> Result<Self, String> {
        let mut count = MF_SESSION_COUNT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *count == 0 {
            // SAFETY: MFStartup is called once when the reference count transitions from zero; matched by MFShutdown below.
            if let Err(error) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
                return Err(format!("MFStartup failed: {}", hr_string(error.code())));
            }
        }
        *count = count.saturating_add(1);
        Ok(Self { active: true })
    }
}

impl Drop for MfGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let mut count = MF_SESSION_COUNT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *count > 0 {
            *count -= 1;
            if *count == 0 {
                // SAFETY: balances the MFStartup call made when the reference count transitioned from zero while holding the same mutex.
                let _ = unsafe { MFShutdown() };
            }
        }
    }
}

struct RuntimeGuard {
    _mf: MfGuard,
    _com: ComGuard,
}

impl RuntimeGuard {
    fn acquire() -> Result<Self, String> {
        let com = ComGuard::init()?;
        let mf = MfGuard::start()?;
        Ok(Self { _mf: mf, _com: com })
    }
}

#[derive(Clone, Copy)]
enum MftKind {
    Decoder,
    Encoder,
}

fn enumerate_hardware_mfts(
    kind: MftKind,
    subtype: &GUID,
) -> Result<Vec<IMFActivate>, WindowsError> {
    let type_info = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: *subtype,
    };
    // Hardware MFTs always process asynchronously and form their own enumeration
    // category. Adding MFT_ENUM_FLAG_SYNCMFT/ASYNCMFT would OR in software MFTs.
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
    let category: GUID = match kind {
        MftKind::Decoder => MFT_CATEGORY_VIDEO_DECODER,
        MftKind::Encoder => MFT_CATEGORY_VIDEO_ENCODER,
    };
    let input_type: Option<*const MFT_REGISTER_TYPE_INFO> = match kind {
        MftKind::Decoder => Some(&type_info as *const _),
        MftKind::Encoder => None,
    };
    let output_type: Option<*const MFT_REGISTER_TYPE_INFO> = match kind {
        MftKind::Decoder => None,
        MftKind::Encoder => Some(&type_info as *const _),
    };
    let mut activates: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: MFTEnumEx receives a valid category GUID, flags, optional type-info pointers that live for the call, and writable out pointers.
    let result = unsafe {
        MFTEnumEx(
            category,
            flags,
            input_type,
            output_type,
            &mut activates,
            &mut count,
        )
    };
    if let Err(error) = result {
        if !activates.is_null() {
            // SAFETY: CoTaskMemFree releases any CoTaskMem allocation returned by MFTEnumEx before an error is returned.
            unsafe { CoTaskMemFree(Some(activates as *const c_void)) };
        }
        return Err(error);
    }
    let mut result = Vec::new();
    if !activates.is_null() && count > 0 {
        // SAFETY: MFTEnumEx succeeded and returned an array of count initialized Option<IMFActivate> entries allocated with CoTaskMemAlloc; the slice lives until the array is freed below.
        let raw_slice = unsafe { std::slice::from_raw_parts_mut(activates, count as usize) };
        for item in raw_slice.iter_mut() {
            if result.len() < MAX_ACTIVATES {
                if let Some(activate) = item.as_ref() {
                    result.push(activate.clone());
                }
            }
            // SAFETY: each entry is an initialized Option<IMFActivate>; dropping it in place releases the COM reference before the raw array memory is freed.
            unsafe { std::ptr::drop_in_place(std::ptr::from_mut(item)) };
        }
    }
    if !activates.is_null() {
        // SAFETY: frees the CoTaskMem array returned by MFTEnumEx after every COM reference was dropped.
        unsafe { CoTaskMemFree(Some(activates as *const c_void)) };
    }
    Ok(result)
}

static PROBE_INFO: OnceLock<HardwareBackendInfo> = OnceLock::new();

fn count_activatable(activates: &[IMFActivate]) -> u32 {
    let mut count = 0u32;
    for activate in activates {
        // SAFETY: ActivateObject instantiates an MFT COM object from a valid activation object; the temporary transform is released immediately.
        if unsafe { activate.ActivateObject::<IMFTransform>() }.is_ok() {
            count = count.saturating_add(1);
        }
    }
    count
}

#[derive(Clone, Copy, Default)]
struct ProbeCount {
    enumerated: u32,
    activatable: u32,
}

fn probe_mfts(
    kind: MftKind,
    codec: VideoCodec,
    kind_label: &str,
    count: &mut ProbeCount,
    failures: &mut Vec<String>,
) {
    match enumerate_hardware_mfts(kind, &codec.subtype()) {
        Ok(activates) => {
            count.enumerated = activates.len() as u32;
            count.activatable = count_activatable(&activates);
        }
        Err(error) => failures.push(format!(
            "hardware {} {kind_label} enumeration failed ({})",
            codec.label(),
            hr_string(error.code())
        )),
    }
}

fn probe_backend() -> HardwareBackendInfo {
    let mut info = HardwareBackendInfo {
        id: BACKEND_ID.to_string(),
        name: "Windows Media Foundation hardware codec backend".to_string(),
        platform: "windows".to_string(),
        codecs: vec![
            HardwareCodec::H264Decode,
            HardwareCodec::H264Encode,
            HardwareCodec::HevcDecode,
            HardwareCodec::HevcEncode,
        ],
        available: false,
        probe_detail: String::new(),
    };
    let _runtime = match RuntimeGuard::acquire() {
        Ok(guard) => guard,
        Err(reason) => {
            info.probe_detail = format!(
                "Media Foundation runtime initialization failed ({reason}); no hardware H.264 or HEVC MFT can be used and software fallback remains active"
            );
            return info;
        }
    };
    let mut h264_decoder = ProbeCount::default();
    let mut h264_encoder = ProbeCount::default();
    let mut hevc_decoder = ProbeCount::default();
    let mut hevc_encoder = ProbeCount::default();
    let mut failures: Vec<String> = Vec::new();
    probe_mfts(
        MftKind::Decoder,
        VideoCodec::H264,
        "decoder",
        &mut h264_decoder,
        &mut failures,
    );
    probe_mfts(
        MftKind::Encoder,
        VideoCodec::H264,
        "encoder",
        &mut h264_encoder,
        &mut failures,
    );
    probe_mfts(
        MftKind::Decoder,
        VideoCodec::Hevc,
        "decoder",
        &mut hevc_decoder,
        &mut failures,
    );
    probe_mfts(
        MftKind::Encoder,
        VideoCodec::Hevc,
        "encoder",
        &mut hevc_encoder,
        &mut failures,
    );
    let activatable_total = u64::from(h264_decoder.activatable)
        .saturating_add(u64::from(h264_encoder.activatable))
        .saturating_add(u64::from(hevc_decoder.activatable))
        .saturating_add(u64::from(hevc_encoder.activatable));
    let enumerated_total = u64::from(h264_decoder.enumerated)
        .saturating_add(u64::from(h264_encoder.enumerated))
        .saturating_add(u64::from(hevc_decoder.enumerated))
        .saturating_add(u64::from(hevc_encoder.enumerated));
    info.available = activatable_total > 0;
    let failures_text = if failures.is_empty() {
        String::new()
    } else {
        format!("; {}", failures.join("; "))
    };
    let state = if info.available {
        "at least one activatable hardware H.264/HEVC MFT is available for wired H.264/HEVC decode/encode"
    } else if enumerated_total > 0 {
        "hardware H.264/HEVC MFTs were enumerated but none could be activated; software MFTs are not counted as hardware"
    } else {
        "no hardware H.264 or HEVC MFT was enumerated; software MFTs are not counted as hardware"
    };
    info.probe_detail = format!(
        "MFTEnumEx(MFT_ENUM_FLAG_HARDWARE|MFT_ENUM_FLAG_SORTANDFILTER) enumerated {} hardware H.264 decoder MFT(s) ({} activatable), {} hardware H.264 encoder MFT(s) ({} activatable), {} hardware HEVC decoder MFT(s) ({} activatable) and {} hardware HEVC encoder MFT(s) ({} activatable){failures_text}; {state}",
        h264_decoder.enumerated,
        h264_decoder.activatable,
        h264_encoder.enumerated,
        h264_encoder.activatable,
        hevc_decoder.enumerated,
        hevc_decoder.activatable,
        hevc_encoder.enumerated,
        hevc_encoder.activatable,
    );
    info
}

pub(crate) struct WindowsMediaFoundationBackend;

impl HardwareBackend for WindowsMediaFoundationBackend {
    fn probe_info(&self) -> HardwareBackendInfo {
        PROBE_INFO.get_or_init(probe_backend).clone()
    }

    fn decode(
        &self,
        request: &HardwareDecodeRequest<'_>,
    ) -> Option<Result<Vec<Frame>, CodecError>> {
        if !self.probe_info().available {
            return None;
        }
        match request.codec {
            HardwareCodec::H264Decode => Some(decode_h264(request)),
            HardwareCodec::HevcDecode => Some(decode_hevc(request)),
            _ => None,
        }
    }

    fn encode(
        &self,
        request: &HardwareEncodeRequest<'_>,
    ) -> Option<Result<Vec<u8>, CodecError>> {
        if !self.probe_info().available {
            return None;
        }
        match request.codec {
            HardwareCodec::H264Encode => Some(encode_h264(request)),
            HardwareCodec::HevcEncode => Some(encode_hevc(request)),
            _ => None,
        }
    }
}

pub(crate) static WINDOWS_MEDIA_FOUNDATION_BACKEND: WindowsMediaFoundationBackend =
    WindowsMediaFoundationBackend;

fn activate_transform(op: Op, activates: &[IMFActivate]) -> Result<IMFTransform, CodecError> {
    let mut last_error = "no hardware MFT activation object was enumerated".to_string();
    for activate in activates {
        // SAFETY: ActivateObject instantiates an MFT COM object from a valid activation object using the IMFTransform interface.
        match unsafe { activate.ActivateObject::<IMFTransform>() } {
            Ok(transform) => return Ok(transform),
            Err(error) => last_error = hr_string(error.code()),
        }
    }
    Err(op.error(format!("hardware MFT activation failed ({last_error})")))
}

fn prepare_transform(op: Op, transform: &IMFTransform) -> Result<(), CodecError> {
    // SAFETY: GetAttributes returns the MFT's valid attribute store for the lifetime of transform.
    let attributes = unsafe { transform.GetAttributes() }
        .map_err(|error| op.hresult("IMFTransform::GetAttributes failed", error.code()))?;
    // SAFETY: GetUINT32 reads a known attribute GUID; absent attributes are returned as errors.
    let is_async = unsafe { attributes.GetUINT32(&MF_TRANSFORM_ASYNC) }.unwrap_or(0);
    if is_async != 0 {
        // SAFETY: SetUINT32 writes the documented unlock attribute on the valid MFT attribute store before type negotiation.
        unsafe { attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }
            .map_err(|error| op.hresult("failed to unlock asynchronous hardware MFT", error.code()))?;
    }
    // SAFETY: MF_LOW_LATENCY is an optional best-effort hint on the valid attribute store; unsupported attributes return an error that is ignored.
    let _ = unsafe { attributes.SetUINT32(&MF_LOW_LATENCY, 1) };
    Ok(())
}

fn create_media_type(op: Op) -> Result<IMFMediaType, CodecError> {
    // SAFETY: MFCreateMediaType has no pointer preconditions and returns a new COM media type or an error.
    unsafe { MFCreateMediaType() }.map_err(|error| op.hresult("MFCreateMediaType failed", error.code()))
}

fn set_guid(
    op: Op,
    media_type: &IMFMediaType,
    key: &GUID,
    value: &GUID,
) -> Result<(), CodecError> {
    // SAFETY: key and value reference valid GUIDs for the duration of the COM call on a valid media type.
    unsafe { media_type.SetGUID(key as *const GUID, value as *const GUID) }
        .map_err(|error| op.hresult("IMFMediaType::SetGUID failed", error.code()))
}

fn set_u32(
    op: Op,
    media_type: &IMFMediaType,
    key: &GUID,
    value: u32,
) -> Result<(), CodecError> {
    // SAFETY: key references a valid GUID for the duration of the COM call on a valid media type.
    unsafe { media_type.SetUINT32(key as *const GUID, value) }
        .map_err(|error| op.hresult("IMFMediaType::SetUINT32 failed", error.code()))
}

fn set_u64(
    op: Op,
    media_type: &IMFMediaType,
    key: &GUID,
    value: u64,
) -> Result<(), CodecError> {
    // SAFETY: key references a valid GUID for the duration of the COM call on a valid media type.
    unsafe { media_type.SetUINT64(key as *const GUID, value) }
        .map_err(|error| op.hresult("IMFMediaType::SetUINT64 failed", error.code()))
}

fn set_blob(
    op: Op,
    media_type: &IMFMediaType,
    key: &GUID,
    value: &[u8],
) -> Result<(), CodecError> {
    // SAFETY: key references a valid GUID and value is a valid slice for the duration of the COM call on a valid media type.
    unsafe { media_type.SetBlob(key as *const GUID, value) }
        .map_err(|error| op.hresult("IMFMediaType::SetBlob failed", error.code()))
}

fn pack_pair(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

fn build_video_type(
    op: Op,
    subtype: &GUID,
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
) -> Result<IMFMediaType, CodecError> {
    let media_type = create_media_type(op)?;
    set_guid(op, &media_type, &MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    set_guid(op, &media_type, &MF_MT_SUBTYPE, subtype)?;
    set_u64(op, &media_type, &MF_MT_FRAME_SIZE, pack_pair(width, height))?;
    set_u64(op, &media_type, &MF_MT_FRAME_RATE, pack_pair(fps_num, fps_den))?;
    set_u32(
        op,
        &media_type,
        &MF_MT_INTERLACE_MODE,
        MFVideoInterlace_Progressive.0 as u32,
    )?;
    set_u64(
        op,
        &media_type,
        &MF_MT_PIXEL_ASPECT_RATIO,
        pack_pair(1, 1),
    )?;
    Ok(media_type)
}

fn process_message(
    transform: &IMFTransform,
    message: MFT_MESSAGE_TYPE,
    op: Op,
    name: &str,
) -> Result<(), CodecError> {
    // SAFETY: ProcessMessage accepts a valid MFT_MESSAGE_TYPE constant and a null parameter on a valid transform.
    unsafe { transform.ProcessMessage(message, 0) }
        .map_err(|error| op.hresult(&format!("IMFTransform::ProcessMessage({name}) failed"), error.code()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputSubtype {
    Nv12,
    Rgb32,
}

#[derive(Clone, Copy)]
struct OutputFormat {
    subtype: OutputSubtype,
    width: usize,
    height: usize,
    stride: i32,
}

fn read_output_format(
    op: Op,
    transform: &IMFTransform,
    fallback_width: u32,
    fallback_height: u32,
) -> Result<OutputFormat, CodecError> {
    // SAFETY: GetOutputCurrentType reads the negotiated output type from a valid MFT output stream.
    let media_type = unsafe { transform.GetOutputCurrentType(0) }
        .map_err(|error| op.hresult("IMFTransform::GetOutputCurrentType failed", error.code()))?;
    // SAFETY: GetGUID reports a missing attribute as an error on a valid media type.
    let subtype_guid = unsafe { media_type.GetGUID(&MF_MT_SUBTYPE) }
        .map_err(|error| op.hresult("output type is missing MF_MT_SUBTYPE", error.code()))?;
    let subtype = if subtype_guid == MFVideoFormat_NV12 {
        OutputSubtype::Nv12
    } else if subtype_guid == MFVideoFormat_RGB32 {
        OutputSubtype::Rgb32
    } else {
        return Err(op.error("hardware MFT selected an unsupported output subtype"));
    };
    // SAFETY: GetUINT64 reads a known attribute GUID; an absent frame size falls back to the requested dimensions.
    let (width, height) = match unsafe { media_type.GetUINT64(&MF_MT_FRAME_SIZE) } {
        Ok(value) => {
            let width = (value >> 32) as u32;
            let height = (value & 0xFFFF_FFFF) as u32;
            if width == 0 || height == 0 {
                (fallback_width, fallback_height)
            } else {
                (width, height)
            }
        }
        Err(_) => (fallback_width, fallback_height),
    };
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(op.error(format!(
            "hardware MFT reported invalid output dimensions {width}x{height}"
        )));
    }
    let default_stride = match subtype {
        OutputSubtype::Nv12 => i32::try_from(width)
            .map_err(|_| op.error("NV12 width overflows the output stride"))?,
        OutputSubtype::Rgb32 => {
            let row = width
                .checked_mul(4)
                .ok_or_else(|| op.error("RGB32 width overflows the output stride"))?;
            i32::try_from(row)
                .map_err(|_| op.error("RGB32 width overflows the output stride"))?
                .checked_neg()
                .ok_or_else(|| op.error("RGB32 output stride overflows"))?
        }
    };
    // SAFETY: GetUINT32 reads a known attribute GUID; an absent stride uses the Media Foundation default for the subtype.
    let stride = match unsafe { media_type.GetUINT32(&MF_MT_DEFAULT_STRIDE) } {
        Ok(value) => value as i32,
        Err(_) => default_stride,
    };
    if stride == 0 {
        return Err(op.error("hardware MFT reported a zero output stride"));
    }
    let row_bytes = match subtype {
        OutputSubtype::Nv12 => width as usize,
        OutputSubtype::Rgb32 => (width as usize)
            .checked_mul(4)
            .ok_or_else(|| op.error("RGB32 row size overflows"))?,
    };
    if (stride.unsigned_abs() as usize) < row_bytes {
        return Err(op.error("hardware MFT output stride is smaller than the row size"));
    }
    Ok(OutputFormat {
        subtype,
        width: width as usize,
        height: height as usize,
        stride,
    })
}

fn set_decoder_output_desired(
    op: Op,
    transform: &IMFTransform,
    subtype: &GUID,
    width: u32,
    height: u32,
) -> bool {
    let Ok(media_type) = build_video_type(op, subtype, width, height, 30, 1) else {
        return false;
    };
    // SAFETY: SetOutputType receives a fully initialized media type for valid MFT output stream 0.
    unsafe { transform.SetOutputType(0, &media_type, 0) }.is_ok()
}

fn set_decoder_output_available(
    op: Op,
    transform: &IMFTransform,
    subtype: &GUID,
    width: u32,
    height: u32,
) -> bool {
    for index in 0..MAX_OUTPUT_TYPES {
        // SAFETY: GetOutputAvailableType queries valid MFT output stream 0; an out-of-range index returns an error.
        let Ok(media_type) = (unsafe { transform.GetOutputAvailableType(0, index) }) else {
            break;
        };
        // SAFETY: GetGUID reports a missing attribute as an error on a valid media type.
        let Ok(candidate) = (unsafe { media_type.GetGUID(&MF_MT_SUBTYPE) }) else {
            continue;
        };
        if candidate != *subtype {
            continue;
        }
        let _ = set_u64(op, &media_type, &MF_MT_FRAME_SIZE, pack_pair(width, height));
        let _ = set_u64(op, &media_type, &MF_MT_FRAME_RATE, pack_pair(30, 1));
        let _ = set_u32(
            op,
            &media_type,
            &MF_MT_INTERLACE_MODE,
            MFVideoInterlace_Progressive.0 as u32,
        );
        let _ = set_u64(op, &media_type, &MF_MT_PIXEL_ASPECT_RATIO, pack_pair(1, 1));
        // SAFETY: SetOutputType receives a valid media type cloned from the MFT's available output types.
        if unsafe { transform.SetOutputType(0, &media_type, 0) }.is_ok() {
            return true;
        }
        // SAFETY: GetOutputAvailableType queries valid MFT output stream 0 again to obtain an unmodified candidate.
        let Ok(original) = (unsafe { transform.GetOutputAvailableType(0, index) }) else {
            continue;
        };
        // SAFETY: SetOutputType receives the unmodified available media type for output stream 0.
        if unsafe { transform.SetOutputType(0, &original, 0) }.is_ok() {
            return true;
        }
    }
    false
}

fn select_decoder_output(
    op: Op,
    codec: VideoCodec,
    transform: &IMFTransform,
    width: u32,
    height: u32,
) -> Result<OutputFormat, CodecError> {
    let selected = set_decoder_output_desired(op, transform, &MFVideoFormat_NV12, width, height)
        || set_decoder_output_available(op, transform, &MFVideoFormat_NV12, width, height)
        || set_decoder_output_desired(op, transform, &MFVideoFormat_RGB32, width, height)
        || set_decoder_output_available(op, transform, &MFVideoFormat_RGB32, width, height);
    if !selected {
        return Err(op.error(format!(
            "hardware {} decoder could not negotiate an NV12 or RGB32 output type",
            codec.label()
        )));
    }
    read_output_format(op, transform, width, height)
}

fn configure_decoder_input(
    op: Op,
    codec: VideoCodec,
    transform: &IMFTransform,
    sequence_header: &[u8],
) -> Result<(), CodecError> {
    let media_type = create_media_type(op)?;
    set_guid(op, &media_type, &MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    set_guid(op, &media_type, &MF_MT_SUBTYPE, &codec.subtype())?;
    set_blob(
        op,
        &media_type,
        &MF_MT_MPEG_SEQUENCE_HEADER,
        sequence_header,
    )?;
    // SAFETY: SetInputType receives a fully initialized H.264/HEVC media type with sequence header for valid MFT input stream 0.
    unsafe { transform.SetInputType(0, &media_type, 0) }.map_err(|error| {
        op.hresult(
            &format!(
                "hardware {} decoder rejected the {} input type",
                codec.label(),
                codec.label()
            ),
            error.code(),
        )
    })
}

fn configure_decoder(
    transform: &IMFTransform,
    codec: VideoCodec,
    sequence_header: &[u8],
    width: u32,
    height: u32,
) -> Result<OutputFormat, CodecError> {
    configure_decoder_input(Op::Decode, codec, transform, sequence_header)?;
    select_decoder_output(Op::Decode, codec, transform, width, height)
}

struct DecodeState {
    frames: Vec<Frame>,
    total_bytes: u64,
    stream_changes: u32,
}

fn padded_dimensions(
    width: u32,
    height: u32,
    op: Op,
    codec: VideoCodec,
) -> Result<(u32, u32), CodecError> {
    let label = codec.label();
    if width == 0 || height == 0 {
        return Err(op.error(format!("{label} dimensions must be positive")));
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(op.error(format!(
            "{label} dimensions {width}x{height} exceed the hardware backend limit of {MAX_DIMENSION}"
        )));
    }
    let padded_width = width + (width & 1);
    let padded_height = height + (height & 1);
    if padded_width > MAX_DIMENSION || padded_height > MAX_DIMENSION {
        return Err(op.error(format!(
            "padded {label} dimensions {padded_width}x{padded_height} exceed the hardware backend limit of {MAX_DIMENSION}"
        )));
    }
    Ok((padded_width, padded_height))
}

#[allow(clippy::too_many_arguments)]
fn decode_video(
    codec: VideoCodec,
    sequence_header: &[u8],
    access_units: &[Vec<u8>],
    width: u32,
    height: u32,
    padded_width: u32,
    padded_height: u32,
) -> Result<Vec<Frame>, CodecError> {
    let op = Op::Decode;
    let label = codec.label();
    let _runtime = RuntimeGuard::acquire()
        .map_err(|reason| op.error(format!("Media Foundation runtime unavailable: {reason}")))?;
    let activates = enumerate_hardware_mfts(MftKind::Decoder, &codec.subtype()).map_err(|error| {
        op.hresult(
            &format!("hardware {label} decoder enumeration failed"),
            error.code(),
        )
    })?;
    let transform = activate_transform(op, &activates)?;
    prepare_transform(op, &transform)?;
    let mut format = configure_decoder(
        &transform,
        codec,
        sequence_header,
        padded_width,
        padded_height,
    )?;
    // SAFETY: GetOutputStreamInfo queries a valid MFT output stream 0 after type negotiation.
    let output_info = unsafe { transform.GetOutputStreamInfo(0) }
        .map_err(|error| op.hresult("IMFTransform::GetOutputStreamInfo failed", error.code()))?;
    let provides_samples =
        (output_info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32)) != 0;
    process_message(&transform, MFT_MESSAGE_COMMAND_FLUSH, op, "flush")?;
    process_message(
        &transform,
        MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
        op,
        "begin-streaming",
    )?;
    process_message(
        &transform,
        MFT_MESSAGE_NOTIFY_START_OF_STREAM,
        op,
        "start-of-stream",
    )?;
    let mut state = DecodeState {
        frames: Vec::new(),
        total_bytes: 0,
        stream_changes: 0,
    };
    for (index, unit) in access_units.iter().enumerate() {
        let timestamp = i64::try_from(index)
            .ok()
            .and_then(|value| value.checked_mul(DECODE_FRAME_DURATION_HNS))
            .ok_or_else(|| op.error(format!("hardware {label} decode timestamp overflows")))?;
        let sample =
            create_input_sample(op, unit, timestamp, DECODE_FRAME_DURATION_HNS)?;
        let mut attempts = 0u32;
        loop {
            // SAFETY: ProcessInput submits a valid Annex-B sample to valid MFT input stream 0 after both media types were negotiated.
            match unsafe { transform.ProcessInput(0, &sample, 0) } {
                Ok(()) => break,
                Err(error) if error.code().0 == MF_E_NOTACCEPTING.0 && attempts < 2 => {
                    attempts += 1;
                    drain_decoder_outputs(
                        op,
                        codec,
                        &transform,
                        provides_samples,
                        output_info.cbSize,
                        &mut format,
                        width,
                        height,
                        padded_width,
                        padded_height,
                        &mut state,
                    )?;
                }
                Err(error) => {
                    return Err(op.hresult(
                        &format!("hardware {label} decoder ProcessInput failed"),
                        error.code(),
                    ));
                }
            }
        }
        drain_decoder_outputs(
            op,
            codec,
            &transform,
            provides_samples,
            output_info.cbSize,
            &mut format,
            width,
            height,
            padded_width,
            padded_height,
            &mut state,
        )?;
    }
    process_message(&transform, MFT_MESSAGE_COMMAND_DRAIN, op, "drain")?;
    drain_decoder_outputs(
        op,
        codec,
        &transform,
        provides_samples,
        output_info.cbSize,
        &mut format,
        width,
        height,
        padded_width,
        padded_height,
        &mut state,
    )?;
    let _ = process_message(&transform, MFT_MESSAGE_COMMAND_FLUSH, op, "flush");
    if state.frames.is_empty() {
        return Err(op.error(format!("hardware {label} decoder produced no frames")));
    }
    Ok(state.frames)
}

fn decode_h264(request: &HardwareDecodeRequest<'_>) -> Result<Vec<Frame>, CodecError> {
    let op = Op::Decode;
    let codec = VideoCodec::H264;
    let width = request
        .width
        .ok_or_else(|| op.error("hardware H.264 decode requires a target width"))?;
    let height = request
        .height
        .ok_or_else(|| op.error("hardware H.264 decode requires a target height"))?;
    let (padded_width, padded_height) = padded_dimensions(width, height, op, codec)?;
    if request.payload.is_empty() {
        return Err(op.error("hardware H.264 decode input is empty"));
    }
    if request.payload.len() > 1024 * 1024 * 1024 {
        return Err(CodecError::Unsupported(
            "H.264 bitstream exceeds the hardware backend size budget".to_string(),
        ));
    }
    let parsed = split_h264_access_units(request.payload)?;
    decode_video(
        codec,
        &parsed.sequence_header,
        &parsed.access_units,
        width,
        height,
        padded_width,
        padded_height,
    )
}

fn decode_hevc(request: &HardwareDecodeRequest<'_>) -> Result<Vec<Frame>, CodecError> {
    let op = Op::Decode;
    let codec = VideoCodec::Hevc;
    if request.payload.is_empty() {
        return Err(op.error("hardware HEVC decode input is empty"));
    }
    if request.payload.len() > 1024 * 1024 * 1024 {
        return Err(CodecError::Unsupported(
            "HEVC bitstream exceeds the hardware backend size budget".to_string(),
        ));
    }
    let parsed = split_hevc_access_units(request.payload)?;
    let (width, height) = match (request.width, request.height) {
        (Some(width), Some(height)) => (width, height),
        _ => (parsed.visible_width, parsed.visible_height),
    };
    let (padded_width, padded_height) = padded_dimensions(width, height, op, codec)?;
    decode_video(
        codec,
        &parsed.sequence_header,
        &parsed.access_units,
        width,
        height,
        padded_width,
        padded_height,
    )
}

fn decoder_output_buffer_size(
    op: Op,
    cb_size: u32,
    format: &OutputFormat,
) -> Result<u32, CodecError> {
    let needed = match format.subtype {
        OutputSubtype::Nv12 => {
            if format.width % 2 != 0 || format.height % 2 != 0 {
                return Err(op.error("NV12 output dimensions must be positive and even"));
            }
            let y = format
                .width
                .checked_mul(format.height)
                .ok_or_else(|| op.error("NV12 luma plane overflows"))?;
            let uv = format
                .width
                .checked_mul(format.height / 2)
                .ok_or_else(|| op.error("NV12 chroma plane overflows"))?;
            y.checked_add(uv)
                .ok_or_else(|| op.error("NV12 frame overflows"))?
        }
        OutputSubtype::Rgb32 => format
            .width
            .checked_mul(4)
            .and_then(|row| row.checked_mul(format.height))
            .ok_or_else(|| op.error("RGB32 frame overflows"))?,
    };
    let needed = u32::try_from(needed)
        .map_err(|_| CodecError::Unsupported("hardware MFT output frame is too large".to_string()))?;
    let chosen = cb_size.max(needed);
    if chosen == 0 || chosen > MAX_SAMPLE_BYTES {
        return Err(CodecError::Unsupported(
            "hardware MFT output buffer exceeds the hardware backend size budget".to_string(),
        ));
    }
    Ok(chosen)
}

#[allow(clippy::too_many_arguments)]
fn drain_decoder_outputs(
    op: Op,
    codec: VideoCodec,
    transform: &IMFTransform,
    provides_samples: bool,
    cb_size: u32,
    format: &mut OutputFormat,
    width: u32,
    height: u32,
    padded_width: u32,
    padded_height: u32,
    state: &mut DecodeState,
) -> Result<(), CodecError> {
    let label = codec.label();
    let mut iterations = 0usize;
    loop {
        iterations += 1;
        if iterations > MAX_DRAIN_ITERATIONS {
            return Err(op.error(format!(
                "hardware {label} decoder exceeded the output drain bound"
            )));
        }
        let requested_size = if provides_samples {
            0
        } else {
            decoder_output_buffer_size(op, cb_size, format)?
        };
        match request_output_sample(op, transform, provides_samples, requested_size)? {
            OutputOutcome::NeedMoreInput => return Ok(()),
            OutputOutcome::StreamChange => {
                state.stream_changes = state.stream_changes.saturating_add(1);
                if state.stream_changes > MAX_STREAM_CHANGES {
                    return Err(op.error(format!(
                        "hardware {label} decoder exceeded the output stream change bound"
                    )));
                }
                *format = select_decoder_output(op, codec, transform, padded_width, padded_height)?;
            }
            OutputOutcome::Sample(sample) => {
                if state.frames.len() >= MAX_FRAMES {
                    return Err(CodecError::Unsupported(format!(
                        "{label} video has more than 100000 frames"
                    )));
                }
                let frame = convert_decoder_sample(op, &sample, format, width, height)?;
                let frame_bytes = u64::from(width)
                    .checked_mul(u64::from(height))
                    .and_then(|pixels| pixels.checked_mul(4))
                    .ok_or_else(|| op.error("decoded frame size overflows"))?;
                state.total_bytes = state
                    .total_bytes
                    .checked_add(frame_bytes)
                    .ok_or_else(|| op.error("decoded size overflows"))?;
                if state.total_bytes > MAX_DECODED_BYTES {
                    return Err(CodecError::Unsupported(format!(
                        "decoded {label} output exceeds the hardware backend size budget"
                    )));
                }
                state.frames.push(frame);
            }
        }
    }
}

fn convert_decoder_sample(
    op: Op,
    sample: &IMFSample,
    format: &OutputFormat,
    width: u32,
    height: u32,
) -> Result<Frame, CodecError> {
    let yuv_width = format.width;
    let yuv_height = format.height;
    match format.subtype {
        OutputSubtype::Nv12 => {
            if yuv_width % 2 != 0 || yuv_height % 2 != 0 {
                return Err(op.error("NV12 output dimensions must be even"));
            }
            let absolute_stride = format.stride.unsigned_abs() as usize;
            let y_len = absolute_stride
                .checked_mul(yuv_height)
                .ok_or_else(|| op.error("NV12 luma plane overflows"))?;
            let uv_len = absolute_stride
                .checked_mul(yuv_height / 2)
                .ok_or_else(|| op.error("NV12 chroma plane overflows"))?;
            let total = y_len
                .checked_add(uv_len)
                .ok_or_else(|| op.error("NV12 frame size overflows"))?;
            if total > MAX_SAMPLE_BYTES as usize {
                return Err(CodecError::Unsupported(
                    "NV12 output frame exceeds the hardware backend size budget".to_string(),
                ));
            }
            with_locked_sample(op, sample, MAX_SAMPLE_BYTES as usize, |data| {
                if data.len() < total {
                    return Err(op.error("NV12 output frame buffer is truncated"));
                }
                if format.stride > 0 {
                    let y_plane = &data[..y_len];
                    let uv_plane = &data[y_len..total];
                    nv12_to_rgba8(
                        yuv_width,
                        yuv_height,
                        y_plane,
                        absolute_stride,
                        uv_plane,
                        absolute_stride,
                        width,
                        height,
                    )
                } else {
                    let y_plane_len = yuv_width
                        .checked_mul(yuv_height)
                        .ok_or_else(|| op.error("NV12 luma plane overflows"))?;
                    let mut y_plane = vec![0u8; y_plane_len];
                    for row in 0..yuv_height {
                        let source_row = yuv_height - 1 - row;
                        let source = source_row
                            .checked_mul(absolute_stride)
                            .ok_or_else(|| op.error("NV12 luma row offset overflows"))?;
                        let source_end = source
                            .checked_add(yuv_width)
                            .ok_or_else(|| op.error("NV12 luma row offset overflows"))?;
                        let source_slice = data
                            .get(source..source_end)
                            .ok_or_else(|| op.error("NV12 luma row is truncated"))?;
                        y_plane[row * yuv_width..(row + 1) * yuv_width]
                            .copy_from_slice(source_slice);
                    }
                    let chroma_height = yuv_height / 2;
                    let uv_plane_len = yuv_width
                        .checked_mul(chroma_height)
                        .ok_or_else(|| op.error("NV12 chroma plane overflows"))?;
                    let mut uv_plane = vec![0u8; uv_plane_len];
                    for row in 0..chroma_height {
                        let source_row = chroma_height - 1 - row;
                        let source = source_row
                            .checked_mul(absolute_stride)
                            .and_then(|offset| y_len.checked_add(offset))
                            .ok_or_else(|| op.error("NV12 chroma row offset overflows"))?;
                        let source_end = source
                            .checked_add(yuv_width)
                            .ok_or_else(|| op.error("NV12 chroma row offset overflows"))?;
                        let source_slice = data
                            .get(source..source_end)
                            .ok_or_else(|| op.error("NV12 chroma row is truncated"))?;
                        uv_plane[row * yuv_width..(row + 1) * yuv_width]
                            .copy_from_slice(source_slice);
                    }
                    nv12_to_rgba8(
                        yuv_width,
                        yuv_height,
                        &y_plane,
                        yuv_width,
                        &uv_plane,
                        yuv_width,
                        width,
                        height,
                    )
                }
            })
        }
        OutputSubtype::Rgb32 => {
            with_locked_sample(op, sample, MAX_SAMPLE_BYTES as usize, |data| {
                bgrx_to_rgba8(data, format.stride, yuv_width, yuv_height, width, height)
            })
        }
    }
}

fn with_locked_sample<T>(
    op: Op,
    sample: &IMFSample,
    max_len: usize,
    callback: impl FnOnce(&[u8]) -> Result<T, CodecError>,
) -> Result<T, CodecError> {
    // SAFETY: ConvertToContiguousBuffer queries a valid sample and returns a COM buffer or an error.
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }
        .map_err(|error| op.hresult("IMFSample::ConvertToContiguousBuffer failed", error.code()))?;
    // SAFETY: GetCurrentLength reads length metadata from a valid media buffer.
    let length = unsafe { buffer.GetCurrentLength() }
        .map_err(|error| op.hresult("IMFMediaBuffer::GetCurrentLength failed", error.code()))?
        as usize;
    if length > max_len {
        return Err(CodecError::Unsupported(
            "hardware MFT output sample exceeds the size budget".to_string(),
        ));
    }
    let mut pointer: *mut u8 = std::ptr::null_mut();
    let mut max_length = 0u32;
    // SAFETY: Lock receives valid out pointers; on success the returned pointer is valid for max_length bytes until Unlock.
    if let Err(error) = unsafe { buffer.Lock(&mut pointer, Some(&mut max_length as *mut u32), None) } {
        return Err(op.hresult("IMFMediaBuffer::Lock failed", error.code()));
    }
    if pointer.is_null() || (max_length as usize) < length {
        // SAFETY: balances the successful Lock before returning the error.
        let _ = unsafe { buffer.Unlock() };
        return Err(op.error("hardware MFT returned an invalid output buffer"));
    }
    // SAFETY: pointer is non-null and valid for at least length bytes while the buffer is locked; the slice does not outlive the Unlock call below.
    let data = unsafe { std::slice::from_raw_parts(pointer, length) };
    let result = callback(data);
    // SAFETY: balances the successful Lock; called before returning on every path.
    let unlock_result = unsafe { buffer.Unlock() };
    match (result, unlock_result) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(op.hresult("IMFMediaBuffer::Unlock failed", error.code())),
        (Ok(value), Ok(())) => Ok(value),
    }
}

fn sample_to_bytes(op: Op, sample: &IMFSample, max_len: usize) -> Result<Vec<u8>, CodecError> {
    with_locked_sample(op, sample, max_len, |data| Ok(data.to_vec()))
}

fn create_output_sample(op: Op, size: u32) -> Result<IMFSample, CodecError> {
    if size == 0 || size > MAX_SAMPLE_BYTES {
        return Err(op.error(format!(
            "invalid hardware MFT output buffer size {size}"
        )));
    }
    // SAFETY: MFCreateMemoryBuffer allocates a buffer of the requested bounded capacity.
    let buffer = unsafe { MFCreateMemoryBuffer(size) }
        .map_err(|error| op.hresult("MFCreateMemoryBuffer failed", error.code()))?;
    // SAFETY: MFCreateSample allocates a new empty sample.
    let sample = unsafe { MFCreateSample() }
        .map_err(|error| op.hresult("MFCreateSample failed", error.code()))?;
    // SAFETY: AddBuffer attaches a valid buffer to a valid sample.
    unsafe { sample.AddBuffer(&buffer) }
        .map_err(|error| op.hresult("IMFSample::AddBuffer failed", error.code()))?;
    Ok(sample)
}

fn create_input_sample(
    op: Op,
    data: &[u8],
    time: i64,
    duration: i64,
) -> Result<IMFSample, CodecError> {
    if data.is_empty() {
        return Err(op.error("cannot submit an empty sample to a hardware MFT"));
    }
    if data.len() > MAX_SAMPLE_BYTES as usize {
        return Err(CodecError::Unsupported(
            "hardware MFT input sample exceeds the size budget".to_string(),
        ));
    }
    let length = u32::try_from(data.len())
        .map_err(|_| CodecError::Unsupported("hardware MFT input sample is too large".to_string()))?;
    // SAFETY: MFCreateMemoryBuffer allocates a buffer with the bounded capacity.
    let buffer = unsafe { MFCreateMemoryBuffer(length) }
        .map_err(|error| op.hresult("MFCreateMemoryBuffer failed", error.code()))?;
    let mut pointer: *mut u8 = std::ptr::null_mut();
    // SAFETY: Lock writes a valid data pointer for the newly created buffer.
    unsafe { buffer.Lock(&mut pointer, None, None) }
        .map_err(|error| op.hresult("IMFMediaBuffer::Lock failed", error.code()))?;
    if pointer.is_null() {
        // SAFETY: balances the successful Lock before returning.
        let _ = unsafe { buffer.Unlock() };
        return Err(op.error("hardware MFT input buffer lock returned a null pointer"));
    }
    // SAFETY: pointer is valid for length writable bytes (buffer capacity) while locked and data is valid for data.len() bytes.
    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), pointer, data.len()) };
    // SAFETY: balances the successful Lock after the copy completed.
    unsafe { buffer.Unlock() }
        .map_err(|error| op.hresult("IMFMediaBuffer::Unlock failed", error.code()))?;
    // SAFETY: SetCurrentLength sets the used length within the allocated capacity of the valid buffer.
    unsafe { buffer.SetCurrentLength(length) }
        .map_err(|error| op.hresult("IMFMediaBuffer::SetCurrentLength failed", error.code()))?;
    // SAFETY: MFCreateSample allocates a new sample.
    let sample = unsafe { MFCreateSample() }
        .map_err(|error| op.hresult("MFCreateSample failed", error.code()))?;
    // SAFETY: AddBuffer attaches a valid buffer to a valid sample.
    unsafe { sample.AddBuffer(&buffer) }
        .map_err(|error| op.hresult("IMFSample::AddBuffer failed", error.code()))?;
    // SAFETY: SetSampleTime stores a deterministic 100ns timestamp on the valid sample.
    unsafe { sample.SetSampleTime(time) }
        .map_err(|error| op.hresult("IMFSample::SetSampleTime failed", error.code()))?;
    // SAFETY: SetSampleDuration stores the deterministic frame duration on the valid sample.
    unsafe { sample.SetSampleDuration(duration) }
        .map_err(|error| op.hresult("IMFSample::SetSampleDuration failed", error.code()))?;
    Ok(sample)
}

enum OutputOutcome {
    Sample(IMFSample),
    NeedMoreInput,
    StreamChange,
}

fn request_output_sample(
    op: Op,
    transform: &IMFTransform,
    provides_samples: bool,
    requested_size: u32,
) -> Result<OutputOutcome, CodecError> {
    let sample = if provides_samples {
        None
    } else {
        Some(create_output_sample(op, requested_size)?)
    };
    let mut data_buffer = MFT_OUTPUT_DATA_BUFFER {
        dwStreamID: 0,
        pSample: ManuallyDrop::new(sample),
        dwStatus: 0,
        pEvents: ManuallyDrop::new(None),
    };
    let mut status = 0u32;
    // SAFETY: Transform has negotiated input/output types; one valid MFT_OUTPUT_DATA_BUFFER for stream 0 and a valid status out pointer are passed.
    let result = unsafe {
        transform.ProcessOutput(0, std::slice::from_mut(&mut data_buffer), &mut status)
    };
    let sample_slot = std::mem::replace(&mut data_buffer.pSample, ManuallyDrop::new(None));
    let events_slot = std::mem::replace(&mut data_buffer.pEvents, ManuallyDrop::new(None));
    let output_sample = ManuallyDrop::into_inner(sample_slot);
    drop(ManuallyDrop::into_inner(events_slot));
    match result {
        Ok(()) => match output_sample {
            Some(sample) => Ok(OutputOutcome::Sample(sample)),
            None => Err(op.error("hardware MFT reported output without a sample")),
        },
        Err(error) if error.code().0 == MF_E_TRANSFORM_NEED_MORE_INPUT.0 => {
            drop(output_sample);
            Ok(OutputOutcome::NeedMoreInput)
        }
        Err(error) if error.code().0 == MF_E_TRANSFORM_STREAM_CHANGE.0 => {
            drop(output_sample);
            Ok(OutputOutcome::StreamChange)
        }
        Err(error) => {
            drop(output_sample);
            Err(op.hresult("IMFTransform::ProcessOutput failed", error.code()))
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EncoderInputMode {
    Nv12,
    Rgb32BottomUp,
    Rgb32TopDown,
}

fn build_encoder_output_type(
    op: Op,
    codec: VideoCodec,
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    bitrate: u32,
) -> Result<IMFMediaType, CodecError> {
    let media_type = build_video_type(
        op,
        &codec.subtype(),
        width,
        height,
        fps_num,
        fps_den,
    )?;
    set_u32(op, &media_type, &MF_MT_AVG_BITRATE, bitrate)?;
    set_u32(
        op,
        &media_type,
        &MF_MT_MPEG2_PROFILE,
        codec.profile(),
    )?;
    Ok(media_type)
}

fn select_encoder_output(
    op: Op,
    codec: VideoCodec,
    transform: &IMFTransform,
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    bitrate: u32,
) -> Result<(), CodecError> {
    let label = codec.label();
    let preferred = build_encoder_output_type(op, codec, width, height, fps_num, fps_den, bitrate)?;
    // SAFETY: SetOutputType receives a fully initialized H.264/HEVC media type for valid MFT output stream 0.
    if unsafe { transform.SetOutputType(0, &preferred, 0) }.is_ok() {
        return Ok(());
    }
    let subtype_guid = codec.subtype();
    for index in 0..MAX_OUTPUT_TYPES {
        // SAFETY: GetOutputAvailableType queries valid MFT output stream 0; an out-of-range index returns an error.
        let Ok(available) = (unsafe { transform.GetOutputAvailableType(0, index) }) else {
            break;
        };
        // SAFETY: GetGUID reports a missing attribute as an error on a valid media type.
        let Ok(subtype) = (unsafe { available.GetGUID(&MF_MT_SUBTYPE) }) else {
            continue;
        };
        if subtype != subtype_guid {
            continue;
        }
        let _ = set_u32(op, &available, &MF_MT_AVG_BITRATE, bitrate);
        let _ = set_u64(op, &available, &MF_MT_FRAME_SIZE, pack_pair(width, height));
        let _ = set_u64(op, &available, &MF_MT_FRAME_RATE, pack_pair(fps_num, fps_den));
        let _ = set_u32(
            op,
            &available,
            &MF_MT_INTERLACE_MODE,
            MFVideoInterlace_Progressive.0 as u32,
        );
        let _ = set_u64(
            op,
            &available,
            &MF_MT_PIXEL_ASPECT_RATIO,
            pack_pair(1, 1),
        );
        // SAFETY: SetOutputType receives a media type derived from the MFT's available H.264/HEVC output types.
        if unsafe { transform.SetOutputType(0, &available, 0) }.is_ok() {
            return Ok(());
        }
        // SAFETY: GetOutputAvailableType queries valid MFT output stream 0 again to obtain an unmodified candidate.
        let Ok(original) = (unsafe { transform.GetOutputAvailableType(0, index) }) else {
            continue;
        };
        // SAFETY: SetOutputType receives the unmodified available media type for output stream 0.
        if unsafe { transform.SetOutputType(0, &original, 0) }.is_ok() {
            return Ok(());
        }
    }
    Err(op.error(format!(
        "hardware {label} encoder could not negotiate an {label} output type"
    )))
}

fn configure_encoder_input(
    op: Op,
    codec: VideoCodec,
    transform: &IMFTransform,
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
) -> Result<EncoderInputMode, CodecError> {
    let nv12 = build_video_type(op, &MFVideoFormat_NV12, width, height, fps_num, fps_den)?;
    // SAFETY: SetInputType receives a fully initialized NV12 media type for valid MFT input stream 0.
    if unsafe { transform.SetInputType(0, &nv12, 0) }.is_ok() {
        return Ok(EncoderInputMode::Nv12);
    }
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| op.error("RGB32 stride overflows"))?;
    let negative_stride = -(i32::try_from(row_bytes)
        .map_err(|_| op.error("RGB32 stride overflows"))?);
    let rgb32 = build_video_type(op, &MFVideoFormat_RGB32, width, height, fps_num, fps_den)?;
    set_u32(
        op,
        &rgb32,
        &MF_MT_DEFAULT_STRIDE,
        negative_stride as u32,
    )?;
    // SAFETY: SetInputType receives a fully initialized bottom-up RGB32 media type for valid MFT input stream 0.
    if unsafe { transform.SetInputType(0, &rgb32, 0) }.is_ok() {
        return Ok(EncoderInputMode::Rgb32BottomUp);
    }
    let rgb32 = build_video_type(op, &MFVideoFormat_RGB32, width, height, fps_num, fps_den)?;
    set_u32(op, &rgb32, &MF_MT_DEFAULT_STRIDE, row_bytes)?;
    // SAFETY: SetInputType receives a fully initialized top-down RGB32 media type for valid MFT input stream 0.
    if unsafe { transform.SetInputType(0, &rgb32, 0) }.is_ok() {
        return Ok(EncoderInputMode::Rgb32TopDown);
    }
    Err(op.error(format!(
        "hardware {} encoder accepted neither NV12 nor RGB32 input types",
        codec.label()
    )))
}

fn configure_encoder(
    transform: &IMFTransform,
    codec: VideoCodec,
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    bitrate: u32,
) -> Result<EncoderInputMode, CodecError> {
    let op = Op::Encode;
    if select_encoder_output(op, codec, transform, width, height, fps_num, fps_den, bitrate).is_ok() {
        return configure_encoder_input(op, codec, transform, width, height, fps_num, fps_den);
    }
    let input_mode = configure_encoder_input(op, codec, transform, width, height, fps_num, fps_den)?;
    select_encoder_output(op, codec, transform, width, height, fps_num, fps_den, bitrate)?;
    Ok(input_mode)
}

fn frame_duration_hns(
    codec: VideoCodec,
    fps_num: u32,
    fps_den: u32,
) -> Result<i64, CodecError> {
    let label = codec.label();
    if fps_num == 0 || fps_den == 0 {
        return Err(CodecError::InvalidFrame(format!(
            "{label} frame rate must be greater than zero"
        )));
    }
    let numerator = TICKS_PER_SECOND
        .checked_mul(i64::from(fps_den))
        .ok_or_else(|| CodecError::Unsupported(format!("{label} frame rate overflows")))?;
    let duration = numerator / i64::from(fps_num);
    if duration <= 0 {
        return Err(CodecError::Unsupported(format!(
            "{label} frame rate produces a zero timestamp step"
        )));
    }
    Ok(duration)
}

fn bitrate_for(
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    quality: u8,
) -> u32 {
    // Quality 1..=100 maps linearly to about 0.054..=0.500 bits per pixel per frame.
    let bpp_x1000 = 50u64 + (u64::from(quality.clamp(1, 100)) * 450 / 100);
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    let numerator = pixels
        .saturating_mul(u64::from(fps_num))
        .saturating_mul(bpp_x1000);
    let denominator = u64::from(fps_den.max(1)).saturating_mul(1000);
    let raw = if denominator == 0 {
        0
    } else {
        numerator / denominator
    };
    raw.clamp(100_000, 50_000_000) as u32
}

fn read_sequence_header(
    op: Op,
    codec: VideoCodec,
    transform: &IMFTransform,
) -> Result<Option<Vec<u8>>, CodecError> {
    // SAFETY: GetOutputCurrentType reads the final negotiated output type from valid output stream 0.
    let media_type = unsafe { transform.GetOutputCurrentType(0) }
        .map_err(|error| op.hresult("IMFTransform::GetOutputCurrentType failed", error.code()))?;
    // SAFETY: GetBlobSize reports an absent sequence header attribute as an error.
    let size = match unsafe { media_type.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) } {
        Ok(size) => size,
        Err(_) => return Ok(None),
    };
    if size == 0 {
        return Ok(None);
    }
    if size as usize > MAX_PARAMETER_SET_BYTES {
        return Err(CodecError::Unsupported(format!(
            "{} sequence header exceeds the hardware backend size budget",
            codec.label()
        )));
    }
    let mut blob = vec![0u8; size as usize];
    let mut actual = 0u32;
    // SAFETY: GetBlob writes into the bounded mutable slice and stores the actual byte count in the valid out pointer.
    unsafe { media_type.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, Some(&mut actual as *mut u32)) }
        .map_err(|error| op.hresult("IMFMediaType::GetBlob failed", error.code()))?;
    if actual as usize > blob.len() {
        return Err(op.error(format!(
            "hardware {} encoder returned an oversized sequence header",
            codec.label()
        )));
    }
    blob.truncate(actual as usize);
    if blob.is_empty() {
        return Ok(None);
    }
    Ok(Some(blob))
}

#[allow(clippy::too_many_arguments)]
fn drain_encoder_outputs(
    op: Op,
    codec: VideoCodec,
    transform: &IMFTransform,
    provides_samples: bool,
    cb_size: u32,
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    bitrate: u32,
    chunks: &mut Vec<Vec<u8>>,
    total_bytes: &mut usize,
    stream_changes: &mut u32,
) -> Result<(), CodecError> {
    let label = codec.label();
    let mut iterations = 0usize;
    loop {
        iterations += 1;
        if iterations > MAX_DRAIN_ITERATIONS {
            return Err(op.error(format!(
                "hardware {label} encoder exceeded the output drain bound"
            )));
        }
        let requested_size = if provides_samples {
            0
        } else if cb_size > 0 {
            cb_size
        } else {
            FALLBACK_ENCODER_OUTPUT_BYTES
        };
        match request_output_sample(op, transform, provides_samples, requested_size)? {
            OutputOutcome::NeedMoreInput => return Ok(()),
            OutputOutcome::StreamChange => {
                *stream_changes = stream_changes.saturating_add(1);
                if *stream_changes > MAX_STREAM_CHANGES {
                    return Err(op.error(format!(
                        "hardware {label} encoder exceeded the output stream change bound"
                    )));
                }
                select_encoder_output(
                    op, codec, transform, width, height, fps_num, fps_den, bitrate,
                )?;
            }
            OutputOutcome::Sample(sample) => {
                let bytes = sample_to_bytes(op, &sample, MAX_SAMPLE_BYTES as usize)?;
                if bytes.is_empty() {
                    continue;
                }
                let new_total = total_bytes
                    .checked_add(bytes.len())
                    .ok_or_else(|| CodecError::Unsupported(format!("encoded {label} size overflows")))?;
                if new_total > MAX_ENCODED_BYTES {
                    return Err(CodecError::Unsupported(format!(
                        "encoded {label} stream exceeds the hardware backend size budget"
                    )));
                }
                *total_bytes = new_total;
                chunks.push(bytes);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_video_stream(
    request: &HardwareEncodeRequest<'_>,
    codec: VideoCodec,
    padded_width: u32,
    padded_height: u32,
    duration: i64,
    bitrate: u32,
) -> Result<(Vec<u8>, Option<Vec<u8>>), CodecError> {
    let op = Op::Encode;
    let label = codec.label();
    let _runtime = RuntimeGuard::acquire()
        .map_err(|reason| op.error(format!("Media Foundation runtime unavailable: {reason}")))?;
    let activates = enumerate_hardware_mfts(MftKind::Encoder, &codec.subtype()).map_err(|error| {
        op.hresult(
            &format!("hardware {label} encoder enumeration failed"),
            error.code(),
        )
    })?;
    let transform = activate_transform(op, &activates)?;
    prepare_transform(op, &transform)?;
    let input_mode = configure_encoder(
        &transform,
        codec,
        padded_width,
        padded_height,
        request.fps_numerator,
        request.fps_denominator,
        bitrate,
    )?;
    // SAFETY: GetOutputStreamInfo queries a valid MFT output stream 0 after type negotiation.
    let output_info = unsafe { transform.GetOutputStreamInfo(0) }
        .map_err(|error| op.hresult("IMFTransform::GetOutputStreamInfo failed", error.code()))?;
    let provides_samples =
        (output_info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32)) != 0;
    process_message(&transform, MFT_MESSAGE_COMMAND_FLUSH, op, "flush")?;
    process_message(
        &transform,
        MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
        op,
        "begin-streaming",
    )?;
    process_message(
        &transform,
        MFT_MESSAGE_NOTIFY_START_OF_STREAM,
        op,
        "start-of-stream",
    )?;
    let mut chunks: Vec<Vec<u8>> = Vec::new();
    let mut total_bytes = 0usize;
    let mut stream_changes = 0u32;
    for (index, frame) in request.frames.iter().enumerate() {
        let data = match input_mode {
            EncoderInputMode::Nv12 => rgba_frame_to_nv12_labeled(
                frame,
                padded_width as usize,
                padded_height as usize,
                label,
            )?,
            EncoderInputMode::Rgb32BottomUp => {
                rgba_frame_to_bgrx(frame, padded_width as usize, padded_height as usize, true)?
            }
            EncoderInputMode::Rgb32TopDown => {
                rgba_frame_to_bgrx(frame, padded_width as usize, padded_height as usize, false)?
            }
        };
        let timestamp = i64::try_from(index)
            .ok()
            .and_then(|value| value.checked_mul(duration))
            .ok_or_else(|| op.error(format!("hardware {label} encode timestamp overflows")))?;
        let sample = create_input_sample(op, &data, timestamp, duration)?;
        let mut attempts = 0u32;
        loop {
            // SAFETY: ProcessInput submits a valid converted frame sample to valid MFT input stream 0 after both media types were negotiated.
            match unsafe { transform.ProcessInput(0, &sample, 0) } {
                Ok(()) => break,
                Err(error) if error.code().0 == MF_E_NOTACCEPTING.0 && attempts < 2 => {
                    attempts += 1;
                    drain_encoder_outputs(
                        op,
                        codec,
                        &transform,
                        provides_samples,
                        output_info.cbSize,
                        padded_width,
                        padded_height,
                        request.fps_numerator,
                        request.fps_denominator,
                        bitrate,
                        &mut chunks,
                        &mut total_bytes,
                        &mut stream_changes,
                    )?;
                }
                Err(error) => {
                    return Err(op.hresult(
                        &format!("hardware {label} encoder ProcessInput failed"),
                        error.code(),
                    ));
                }
            }
        }
        drain_encoder_outputs(
            op,
            codec,
            &transform,
            provides_samples,
            output_info.cbSize,
            padded_width,
            padded_height,
            request.fps_numerator,
            request.fps_denominator,
            bitrate,
            &mut chunks,
            &mut total_bytes,
            &mut stream_changes,
        )?;
    }
    process_message(&transform, MFT_MESSAGE_COMMAND_DRAIN, op, "drain")?;
    drain_encoder_outputs(
        op,
        codec,
        &transform,
        provides_samples,
        output_info.cbSize,
        padded_width,
        padded_height,
        request.fps_numerator,
        request.fps_denominator,
        bitrate,
        &mut chunks,
        &mut total_bytes,
        &mut stream_changes,
    )?;
    let _ = process_message(&transform, MFT_MESSAGE_COMMAND_FLUSH, op, "flush");
    if total_bytes == 0 {
        return Err(op.error(format!("hardware {label} encoder produced no output bytes")));
    }
    let mut raw = Vec::with_capacity(total_bytes);
    for chunk in chunks {
        raw.extend_from_slice(&chunk);
    }
    let sequence_header = read_sequence_header(op, codec, &transform)?;
    Ok((raw, sequence_header))
}

fn encode_h264(request: &HardwareEncodeRequest<'_>) -> Result<Vec<u8>, CodecError> {
    let op = Op::Encode;
    let codec = VideoCodec::H264;
    if request.frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an H.264 MP4 needs at least one frame".to_string(),
        ));
    }
    if request.fps_numerator == 0 || request.fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "H.264 frame rate must be greater than zero".to_string(),
        ));
    }
    if !(1..=100).contains(&request.quality) {
        return Err(CodecError::Encode(
            "H.264 quality must be between 1 and 100".to_string(),
        ));
    }
    if request.frames.len() > MAX_FRAMES {
        return Err(CodecError::Unsupported(
            "H.264 video has more than 100000 frames".to_string(),
        ));
    }
    let width = request.frames[0].width();
    let height = request.frames[0].height();
    let (padded_width, padded_height) = padded_dimensions(width, height, op, codec)?;
    for (index, frame) in request.frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "H.264 frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    let duration = frame_duration_hns(codec, request.fps_numerator, request.fps_denominator)?;
    let bitrate = bitrate_for(
        padded_width,
        padded_height,
        request.fps_numerator,
        request.fps_denominator,
        request.quality,
    );
    let (raw, sequence_header) = encode_video_stream(
        request,
        codec,
        padded_width,
        padded_height,
        duration,
        bitrate,
    )?;
    let stream = prepare_annex_b_h264(&raw, sequence_header.as_deref())?;
    if stream.len() > MAX_ENCODED_BYTES {
        return Err(CodecError::Unsupported(
            "encoded H.264 stream exceeds the hardware backend size budget".to_string(),
        ));
    }
    split_h264_access_units(&stream).map_err(|error| {
        op.error(format!(
            "hardware H.264 encoder produced an invalid stream: {error}"
        ))
    })?;
    Ok(stream)
}

fn encode_hevc(request: &HardwareEncodeRequest<'_>) -> Result<Vec<u8>, CodecError> {
    let op = Op::Encode;
    let codec = VideoCodec::Hevc;
    if request.frames.is_empty() {
        return Err(CodecError::InvalidFrame(
            "an HEVC stream needs at least one frame".to_string(),
        ));
    }
    if request.fps_numerator == 0 || request.fps_denominator == 0 {
        return Err(CodecError::InvalidFrame(
            "HEVC frame rate must be greater than zero".to_string(),
        ));
    }
    if !(1..=100).contains(&request.quality) {
        return Err(CodecError::Encode(
            "HEVC quality must be between 1 and 100".to_string(),
        ));
    }
    if request.frames.len() > MAX_FRAMES {
        return Err(CodecError::Unsupported(
            "HEVC video has more than 100000 frames".to_string(),
        ));
    }
    let width = request.frames[0].width();
    let height = request.frames[0].height();
    let (padded_width, padded_height) = padded_dimensions(width, height, op, codec)?;
    for (index, frame) in request.frames.iter().enumerate() {
        if frame.width() != width || frame.height() != height {
            return Err(CodecError::InvalidFrame(format!(
                "HEVC frame {index} is {}x{}, expected {width}x{height}",
                frame.width(),
                frame.height()
            )));
        }
    }
    let duration = frame_duration_hns(codec, request.fps_numerator, request.fps_denominator)?;
    let bitrate = bitrate_for(
        padded_width,
        padded_height,
        request.fps_numerator,
        request.fps_denominator,
        request.quality,
    );
    let (raw, sequence_header) = encode_video_stream(
        request,
        codec,
        padded_width,
        padded_height,
        duration,
        bitrate,
    )?;
    let mut stream = prepare_annex_b_hevc(&raw, sequence_header.as_deref())?;
    if padded_width != width || padded_height != height {
        let sei = crate::hevc::build_dimension_sei(width, height);
        stream = insert_hevc_prefix_sei(&stream, &sei)?;
    }
    if stream.len() > MAX_ENCODED_BYTES {
        return Err(CodecError::Unsupported(
            "encoded HEVC stream exceeds the hardware backend size budget".to_string(),
        ));
    }
    let parsed = split_hevc_access_units(&stream).map_err(|error| {
        op.error(format!(
            "hardware HEVC encoder produced an invalid stream: {error}"
        ))
    })?;
    if parsed.access_units.len() != request.frames.len() {
        return Err(op.error(format!(
            "hardware HEVC encoder produced {} access unit(s) for {} frame(s)",
            parsed.access_units.len(),
            request.frames.len()
        )));
    }
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::WINDOWS_MEDIA_FOUNDATION_BACKEND;
    use crate::Frame;
    use crate::hardware::{
        try_hardware_decode, try_hardware_encode, HardwareBackend, HardwareCodec,
        HardwareDecodeRequest, HardwareEncodeRequest,
    };

    #[test]
    fn windows_mf_probe_shape_and_dispatch_are_honest() {
        let first = WINDOWS_MEDIA_FOUNDATION_BACKEND.probe_info();
        let second = WINDOWS_MEDIA_FOUNDATION_BACKEND.probe_info();
        assert_eq!(first, second, "Windows probe must be cached and deterministic");
        assert_eq!(first.id, "windows-media-foundation");
        assert_eq!(first.platform, "windows");
        assert_eq!(
            first.codecs,
            vec![
                HardwareCodec::H264Decode,
                HardwareCodec::H264Encode,
                HardwareCodec::HevcDecode,
                HardwareCodec::HevcEncode
            ]
        );
        assert!(!first.probe_detail.is_empty());
        assert!(
            first.probe_detail.contains("MFTEnumEx(")
                || first.probe_detail.contains("Media Foundation runtime"),
            "probe detail must explain the Media Foundation probe: {}",
            first.probe_detail
        );
        let detail = first.probe_detail.to_ascii_lowercase();
        assert!(detail.contains("h.264") && detail.contains("hevc"));
        if first.probe_detail.contains("MFTEnumEx(") {
            assert!(first.probe_detail.contains("hardware H.264 decoder MFT(s)"));
            assert!(first.probe_detail.contains("hardware H.264 encoder MFT(s)"));
            assert!(first.probe_detail.contains("hardware HEVC decoder MFT(s)"));
            assert!(first.probe_detail.contains("hardware HEVC encoder MFT(s)"));
        }
        let frame = Frame::new(16, 16, vec![40u8; 16 * 16 * 4]).expect("frame");
        if !first.available {
            let decode = WINDOWS_MEDIA_FOUNDATION_BACKEND.decode(&HardwareDecodeRequest {
                codec: HardwareCodec::H264Decode,
                payload: b"x",
                width: Some(16),
                height: Some(16),
            });
            assert!(decode.is_none());
            let hevc_decode = WINDOWS_MEDIA_FOUNDATION_BACKEND.decode(&HardwareDecodeRequest {
                codec: HardwareCodec::HevcDecode,
                payload: b"x",
                width: None,
                height: None,
            });
            assert!(hevc_decode.is_none());
            assert!(try_hardware_decode(HardwareCodec::H264Decode, b"x", Some(16), Some(16)).is_none());
            assert!(try_hardware_decode(HardwareCodec::HevcDecode, b"x", None, None).is_none());
            assert!(try_hardware_encode(HardwareCodec::H264Encode, &[frame], 30, 1, 80).is_none());
            assert!(try_hardware_encode(HardwareCodec::HevcEncode, &[], 30, 1, 80).is_none());
        } else {
            let decode = WINDOWS_MEDIA_FOUNDATION_BACKEND.decode(&HardwareDecodeRequest {
                codec: HardwareCodec::H264Decode,
                payload: &[],
                width: Some(16),
                height: Some(16),
            });
            assert!(matches!(decode, Some(Err(_))));
            let hevc_decode = WINDOWS_MEDIA_FOUNDATION_BACKEND.decode(&HardwareDecodeRequest {
                codec: HardwareCodec::HevcDecode,
                payload: &[],
                width: None,
                height: None,
            });
            assert!(matches!(hevc_decode, Some(Err(_))));
            let encode = WINDOWS_MEDIA_FOUNDATION_BACKEND.encode(&HardwareEncodeRequest {
                codec: HardwareCodec::H264Encode,
                frames: &[],
                fps_numerator: 30,
                fps_denominator: 1,
                quality: 80,
            });
            assert!(matches!(encode, Some(Err(_))));
            let hevc_encode = WINDOWS_MEDIA_FOUNDATION_BACKEND.encode(&HardwareEncodeRequest {
                codec: HardwareCodec::HevcEncode,
                frames: &[],
                fps_numerator: 30,
                fps_denominator: 1,
                quality: 80,
            });
            assert!(matches!(hevc_encode, Some(Err(_))));
            assert!(
                WINDOWS_MEDIA_FOUNDATION_BACKEND
                    .decode(&HardwareDecodeRequest {
                        codec: HardwareCodec::Av1Decode,
                        payload: &[],
                        width: None,
                        height: None,
                    })
                    .is_none()
            );
        }
    }
}
