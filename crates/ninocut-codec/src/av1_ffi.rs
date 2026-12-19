//! Isolated FFI-boundary adapter for the pure-Rust `rav1d` AV1 decoder.
//!
//! `rav1d` is a pure-Rust port of dav1d that exposes a dav1d-compatible C
//! API. All calls into that API, and all raw picture pointer/stride handling,
//! live in this module so the rest of NinoCut stays safe Rust. Every unsafe
//! block carries a SAFETY justification. The decoder is configured for one
//! thread, no frame delay, no film grain, 8-bit 4:2:0 output, and a bounded
//! frame-size limit.

#![allow(unsafe_code)]

use std::mem::MaybeUninit;
use std::ptr::NonNull;

use rav1d::include::dav1d::data::Dav1dData;
use rav1d::include::dav1d::dav1d::{
    DAV1D_DECODEFRAMETYPE_ALL, DAV1D_INLOOPFILTER_ALL, Dav1dContext, Dav1dLogger, Dav1dSettings,
};
use rav1d::include::dav1d::headers::{DAV1D_PIXEL_LAYOUT_I400, DAV1D_PIXEL_LAYOUT_I420};
use rav1d::include::dav1d::picture::Dav1dPicture;
use rav1d::src::lib::{
    dav1d_close, dav1d_data_create, dav1d_data_unref, dav1d_default_settings, dav1d_get_picture,
    dav1d_open, dav1d_picture_unref, dav1d_send_data,
};
use crate::ivf::{MAX_DIMENSION, MAX_PIXELS};
use crate::yuv::{YuvMatrix, yuv420_to_rgba_with_color};
use crate::{CodecError, Frame};

/// dav1d error code for "try again" (negative errno for EAGAIN; 11 on the
/// supported Linux and Windows targets).
const DAV1D_EAGAIN: i32 = -11;

fn check_picture_dimensions(width: u32, height: u32) -> Result<(), CodecError> {
    if width == 0 || height == 0 {
        return Err(CodecError::Decode(
            "AV1 decoder returned an empty picture".to_string(),
        ));
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(CodecError::Unsupported(format!(
            "AV1 decoded dimensions exceed the {MAX_DIMENSION} pixel limit"
        )));
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| CodecError::Unsupported("AV1 frame dimensions overflow".to_string()))?;
    if pixels > MAX_PIXELS {
        return Err(CodecError::Unsupported(format!(
            "AV1 frame exceeds the {MAX_PIXELS} pixel budget"
        )));
    }
    Ok(())
}

pub(crate) enum SendOutcome {
    Accepted,
    Again,
}

/// A bounded AV1 decoder handle created from `dav1d_open`.
pub(crate) struct Av1Decoder {
    ctx: Option<Dav1dContext>,
}

impl Av1Decoder {
    pub(crate) fn new() -> Result<Self, CodecError> {
        let mut settings_storage = MaybeUninit::<Dav1dSettings>::uninit();
        let settings_ptr = NonNull::new(settings_storage.as_mut_ptr())
            .ok_or_else(|| CodecError::Decode("AV1 settings pointer was null".to_string()))?;
        // SAFETY: settings_ptr points to writable, properly aligned storage
        // for Dav1dSettings; dav1d_default_settings initializes it completely.
        unsafe { dav1d_default_settings(settings_ptr) };
        // SAFETY: dav1d_default_settings initialized settings_storage.
        let mut settings = unsafe { settings_storage.assume_init() };
        settings.n_threads = 1;
        settings.max_frame_delay = 1;
        settings.apply_grain = 0;
        settings.operating_point = 0;
        settings.all_layers = 1;
        settings.frame_size_limit = u32::try_from(MAX_PIXELS).map_err(|_| {
            CodecError::Unsupported("AV1 pixel limit overflows decoder limit".to_string())
        })?;
        settings.strict_std_compliance = 0;
        settings.output_invisible_frames = 0;
        settings.inloop_filters = DAV1D_INLOOPFILTER_ALL;
        settings.decode_frame_type = DAV1D_DECODEFRAMETYPE_ALL;
        // SAFETY: Dav1dLogger::new only stores the provided optional cookie
        // and callback pointers; passing None disables logging and has no
        // pointer validity requirements.
        settings.logger = unsafe { Dav1dLogger::new(None, None) };
        let mut context: Option<Dav1dContext> = None;
        // SAFETY: context is writable stack storage and settings is a fully
        // initialized Dav1dSettings; dav1d_open writes the new context or
        // leaves context as None on failure.
        let result = unsafe { dav1d_open(Some(NonNull::from(&mut context)), Some(NonNull::from(&mut settings))) };
        match result.0 {
            0 => {}
            code => {
                return Err(CodecError::Decode(format!(
                    "AV1 decoder open failed with rav1d error {code}"
                )));
            }
        }
        if context.is_none() {
            return Err(CodecError::Decode(
                "AV1 decoder failed to create a context".to_string(),
            ));
        }
        Ok(Self { ctx: context })
    }

    pub(crate) fn send(&mut self, data: &mut Av1Data) -> Result<SendOutcome, CodecError> {
        let Some(ctx) = self.ctx else {
            return Err(CodecError::Decode(
                "AV1 decoder context is not open".to_string(),
            ));
        };
        let data_ptr = NonNull::new(&mut data.data as *mut Dav1dData)
            .ok_or_else(|| CodecError::Decode("AV1 input data pointer was null".to_string()))?;
        // SAFETY: ctx came from dav1d_open and is still open; data_ptr points
        // to an initialized Dav1dData owned by Av1Data for the duration of
        // the call, and dav1d_send_data reads/writes it as documented.
        let result = unsafe { dav1d_send_data(Some(ctx), Some(data_ptr)) };
        match result.0 {
            0 => Ok(SendOutcome::Accepted),
            DAV1D_EAGAIN => Ok(SendOutcome::Again),
            code => Err(CodecError::Decode(format!(
                "AV1 decode failed: rav1d send_data error {code}"
            ))),
        }
    }

    /// Try to receive one decoded picture.
    ///
    /// Returns `Ok(true)` when a picture was produced, `Ok(false)` when the
    /// decoder needs more input, and a typed error for malformed bitstreams.
    pub(crate) fn receive(&mut self, picture: &mut Av1Picture) -> Result<bool, CodecError> {
        let Some(ctx) = self.ctx else {
            return Err(CodecError::Decode(
                "AV1 decoder context is not open".to_string(),
            ));
        };
        let picture_ptr = NonNull::new(picture.picture.as_mut_ptr())
            .ok_or_else(|| CodecError::Decode("AV1 picture pointer was null".to_string()))?;
        // SAFETY: ctx came from dav1d_open and is still open; picture_ptr
        // points to writable Dav1dPicture storage. dav1d_get_picture writes a
        // fully initialized Dav1dPicture (including an empty default on
        // failure), which is tracked by picture.armed and unref'd on drop.
        let result = unsafe { dav1d_get_picture(Some(ctx), Some(picture_ptr)) };
        picture.armed = true;
        match result.0 {
            0 => Ok(true),
            DAV1D_EAGAIN => Ok(false),
            code => Err(CodecError::Decode(format!(
                "AV1 decode failed: rav1d get_picture error {code}"
            ))),
        }
    }
}

impl Drop for Av1Decoder {
    fn drop(&mut self) {
        // SAFETY: self.ctx is an initialized Option<Dav1dContext> from
        // dav1d_open (or None); dav1d_close accepts a pointer to it, consumes
        // any remaining context, and writes None. Drop runs at most once.
        unsafe { dav1d_close(Some(NonNull::from(&mut self.ctx))) };
    }
}

/// Owns one input buffer for `dav1d_send_data`.
pub(crate) struct Av1Data {
    data: Dav1dData,
}

impl Av1Data {
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, CodecError> {
        if bytes.is_empty() {
            return Err(CodecError::Decode(
                "AV1 IVF frame payload is empty".to_string(),
            ));
        }
        let mut data = Dav1dData::default();
        let data_ptr = NonNull::new(&mut data as *mut Dav1dData)
            .ok_or_else(|| CodecError::Decode("AV1 input data pointer was null".to_string()))?;
        // SAFETY: data_ptr points to writable stack storage for a Dav1dData;
        // dav1d_data_create allocates a buffer of bytes.len() bytes, writes
        // its reference into data, and returns a pointer to it (or null).
        let destination = unsafe { dav1d_data_create(Some(data_ptr), bytes.len()) };
        if destination.is_null() {
            // SAFETY: data is initialized (default); dav1d_data_unref resets
            // any partially stored state safely.
            unsafe { dav1d_data_unref(Some(data_ptr)) };
            return Err(CodecError::Decode(
                "AV1 decoder could not allocate an input buffer".to_string(),
            ));
        }
        // SAFETY: destination is non-null and points to bytes.len() writable
        // bytes inside data's buffer; source bytes is valid for that length
        // and the two allocations do not overlap.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), destination, bytes.len()) };
        Ok(Self { data })
    }
}

impl Drop for Av1Data {
    fn drop(&mut self) {
        // SAFETY: self.data is an initialized Dav1dData; dav1d_data_unref
        // consumes any buffer reference and resets the structure.
        unsafe { dav1d_data_unref(Some(NonNull::from(&mut self.data))) };
    }
}

/// Owns one decoded picture and releases it with `dav1d_picture_unref`.
pub(crate) struct Av1Picture {
    picture: MaybeUninit<Dav1dPicture>,
    armed: bool,
}

impl Av1Picture {
    pub(crate) fn new() -> Self {
        Self {
            picture: MaybeUninit::uninit(),
            armed: false,
        }
    }

    fn armed_picture(&self) -> Result<&Dav1dPicture, CodecError> {
        if !self.armed {
            return Err(CodecError::Decode(
                "AV1 picture was not initialized by the decoder".to_string(),
            ));
        }
        // SAFETY: armed is set only after dav1d_get_picture wrote a fully
        // initialized Dav1dPicture into self.picture.
        Ok(unsafe { self.picture.assume_init_ref() })
    }

    fn checked_dimensions(picture: &Dav1dPicture) -> Result<(u32, u32), CodecError> {
        if picture.p.bpc != 8 {
            return Err(CodecError::Unsupported(format!(
                "AV1 bit depth {} is not supported (only 8-bit)",
                picture.p.bpc
            )));
        }
        let coded_width = u32::try_from(picture.p.w)
            .map_err(|_| CodecError::Decode("AV1 decoded width is negative".to_string()))?;
        let coded_height = u32::try_from(picture.p.h)
            .map_err(|_| CodecError::Decode("AV1 decoded height is negative".to_string()))?;
        check_picture_dimensions(coded_width, coded_height)?;
        Ok((coded_width, coded_height))
    }

    fn checked_visible_dimensions(
        coded_width: u32,
        coded_height: u32,
        visible_width: u32,
        visible_height: u32,
    ) -> Result<(), CodecError> {
        check_picture_dimensions(visible_width, visible_height)?;
        if coded_width < visible_width || coded_height < visible_height {
            return Err(CodecError::Decode(format!(
                "AV1 frame is {coded_width}x{coded_height}, smaller than declared {visible_width}x{visible_height}"
            )));
        }
        Ok(())
    }

    /// Validate the decoded picture and convert it to a visible RGBA frame.
    ///
    /// Returns the frame together with the coded picture dimensions.
    pub(crate) fn decode_picture(
        &self,
        visible_width: u32,
        visible_height: u32,
    ) -> Result<(Frame, u32, u32), CodecError> {
        self.decode_picture_with_color(
            visible_width,
            visible_height,
            YuvMatrix::Bt709,
            false,
            "AV1",
        )
    }

    /// Validate an I420 8-bit decoded picture and convert it with the selected
    /// YUV matrix and range.
    pub(crate) fn decode_picture_with_color(
        &self,
        visible_width: u32,
        visible_height: u32,
        matrix: YuvMatrix,
        full_range: bool,
        codec: &str,
    ) -> Result<(Frame, u32, u32), CodecError> {
        let picture = self.armed_picture()?;
        if picture.p.bpc != 8 {
            return Err(CodecError::Unsupported(format!(
                "AV1 bit depth {} is not supported (only 8-bit)",
                picture.p.bpc
            )));
        }
        if picture.p.layout != DAV1D_PIXEL_LAYOUT_I420 {
            return Err(CodecError::Unsupported(format!(
                "AV1 chroma layout {} is not supported (only I420)",
                picture.p.layout
            )));
        }
        let (coded_width, coded_height) = Self::checked_dimensions(picture)?;
        Self::checked_visible_dimensions(
            coded_width,
            coded_height,
            visible_width,
            visible_height,
        )?;
        let width = coded_width as usize;
        let height = coded_height as usize;
        let chroma_width = width.div_ceil(2);
        let chroma_height = height.div_ceil(2);
        let stride_y = usize::try_from(picture.stride[0])
            .map_err(|_| CodecError::Unsupported("AV1 negative luma stride is not supported".to_string()))?;
        let stride_uv = usize::try_from(picture.stride[1])
            .map_err(|_| CodecError::Unsupported("AV1 negative chroma stride is not supported".to_string()))?;
        if stride_y < width || stride_uv < chroma_width {
            return Err(CodecError::Decode(
                "AV1 decoder returned an invalid plane stride".to_string(),
            ));
        }
        let y_len = stride_y
            .checked_mul(height - 1)
            .and_then(|value| value.checked_add(width))
            .ok_or_else(|| CodecError::Decode("AV1 luma plane size overflows".to_string()))?;
        let uv_len = stride_uv
            .checked_mul(chroma_height - 1)
            .and_then(|value| value.checked_add(chroma_width))
            .ok_or_else(|| CodecError::Decode("AV1 chroma plane size overflows".to_string()))?;
        let Some(y_ptr) = picture.data[0] else {
            return Err(CodecError::Decode(
                "AV1 decoder returned a picture without luma data".to_string(),
            ));
        };
        let Some(u_ptr) = picture.data[1] else {
            return Err(CodecError::Decode(
                "AV1 decoder returned a picture without Cb data".to_string(),
            ));
        };
        let Some(v_ptr) = picture.data[2] else {
            return Err(CodecError::Decode(
                "AV1 decoder returned a picture without Cr data".to_string(),
            ));
        };
        // SAFETY: dav1d guarantees picture.data[0..3] point to valid,
        // initialized plane buffers with the corresponding strides and at
        // least the coded frame height (chroma height for U/V) rows. We
        // validated positive strides, stride >= row width, and dimensions
        // within the bounded pixel budget, so the computed slice lengths stay
        // inside those plane allocations.
        let (luma, cb, cr) = unsafe {
            (
                std::slice::from_raw_parts(y_ptr.as_ptr().cast::<u8>(), y_len),
                std::slice::from_raw_parts(u_ptr.as_ptr().cast::<u8>(), uv_len),
                std::slice::from_raw_parts(v_ptr.as_ptr().cast::<u8>(), uv_len),
            )
        };
        let frame = yuv420_to_rgba_with_color(
            [luma, cb, cr],
            [stride_y, stride_uv, stride_uv],
            width,
            height,
            visible_width,
            visible_height,
            matrix,
            full_range,
            codec,
        )?;
        Ok((frame, coded_width, coded_height))
    }

    /// Decode a monochrome 8-bit picture (AVIF alpha auxiliary item) into its
    /// packed visible luma samples. Returns the coded dimensions and whether
    /// the AV1 sequence header declares full-range samples.
    pub(crate) fn decode_luma_plane(
        &self,
        visible_width: u32,
        visible_height: u32,
    ) -> Result<(Vec<u8>, u32, u32, bool), CodecError> {
        let picture = self.armed_picture()?;
        if picture.p.bpc != 8 {
            return Err(CodecError::Unsupported(format!(
                "AV1 bit depth {} is not supported (only 8-bit)",
                picture.p.bpc
            )));
        }
        if picture.p.layout != DAV1D_PIXEL_LAYOUT_I400 {
            return Err(CodecError::Unsupported(format!(
                "AV1 chroma layout {} is not supported for monochrome decode (only I400)",
                picture.p.layout
            )));
        }
        let (coded_width, coded_height) = Self::checked_dimensions(picture)?;
        Self::checked_visible_dimensions(
            coded_width,
            coded_height,
            visible_width,
            visible_height,
        )?;
        let width = coded_width as usize;
        let height = coded_height as usize;
        let Some(y_ptr) = picture.data[0] else {
            return Err(CodecError::Decode(
                "AV1 decoder returned a monochrome picture without luma data".to_string(),
            ));
        };
        let stride_y = usize::try_from(picture.stride[0])
            .map_err(|_| CodecError::Unsupported("AV1 negative luma stride is not supported".to_string()))?;
        if stride_y < width {
            return Err(CodecError::Decode(
                "AV1 decoder returned an invalid plane stride".to_string(),
            ));
        }
        let y_len = stride_y
            .checked_mul(height - 1)
            .and_then(|value| value.checked_add(width))
            .ok_or_else(|| CodecError::Decode("AV1 luma plane size overflows".to_string()))?;
        // SAFETY: dav1d guarantees picture.data[0] points to a valid,
        // initialized luma plane buffer with the corresponding stride and at
        // least the coded frame height rows. We validated positive stride,
        // stride >= width, and dimensions within the bounded pixel budget.
        let luma = unsafe { std::slice::from_raw_parts(y_ptr.as_ptr().cast::<u8>(), y_len) };
        let visible_width_usize = visible_width as usize;
        let visible_height_usize = visible_height as usize;
        let total = visible_width_usize
            .checked_mul(visible_height_usize)
            .ok_or_else(|| CodecError::Unsupported("AV1 frame dimensions overflow".to_string()))?;
        let mut output = Vec::with_capacity(total);
        for row in 0..visible_height_usize {
            let start = row
                .checked_mul(stride_y)
                .ok_or_else(|| CodecError::Decode("AV1 luma plane offset overflows".to_string()))?;
            let end = start
                .checked_add(visible_width_usize)
                .ok_or_else(|| CodecError::Decode("AV1 luma plane offset overflows".to_string()))?;
            output.extend_from_slice(&luma[start..end]);
        }
        let full_range = match picture.seq_hdr {
            Some(sequence) => {
                // SAFETY: seq_hdr is a non-null pointer to a
                // Dav1dSequenceHeader owned by this armed picture and valid
                // for its lifetime; only the color_range field is read.
                unsafe { sequence.as_ref().color_range != 0 }
            }
            None => true,
        };
        Ok((output, coded_width, coded_height, full_range))
    }
}

impl Drop for Av1Picture {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let Some(picture_ptr) = NonNull::new(self.picture.as_mut_ptr()) else {
            return;
        };
        // SAFETY: armed is true, so dav1d_get_picture initialized this
        // Dav1dPicture (or wrote its default empty value). dav1d_picture_unref
        // reads, releases, and resets it; Drop runs once.
        unsafe { dav1d_picture_unref(Some(picture_ptr)) };
    }
}

