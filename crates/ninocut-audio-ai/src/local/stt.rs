//! Bundled STT adapters (Whisper via candle, Parakeet ONNX).
//!
//! Both adapters run fully offline on CPU, consume 16 kHz mono `f32` samples in
//! [-1, 1], and never download model files.

use std::path::Path;

use crate::AiError;
use crate::local::VerifiedModel;

const TARGET_SAMPLE_RATE: u32 = 16_000;

pub(crate) fn transcribe(model: &VerifiedModel, audio_wav: &[u8]) -> Result<String, AiError> {
    let audio = decode_audio_16k(audio_wav)?;
    let text = match model.runtime.as_str() {
        "whisper-candle" => whisper::transcribe(model, &audio)?,
        "parakeet-onnx" => parakeet::transcribe(model, &audio)?,
        other => {
            return Err(AiError::Unsupported(format!(
                "bundled STT runtime '{other}' is not supported"
            )));
        }
    };
    let text = text.trim();
    if text.is_empty() {
        return Err(AiError::Protocol(format!(
            "bundled STT runtime '{}' produced no text",
            model.runtime
        )));
    }
    Ok(text.to_string())
}

/// Decode a PCM16 WAV input and resample it to 16 kHz mono `f32`.
fn decode_audio_16k(audio_wav: &[u8]) -> Result<Vec<f32>, AiError> {
    let (sample_rate, mono) = crate::local::decode_wav_mono_f32(audio_wav)?;
    if mono.is_empty() {
        return Err(AiError::Protocol(
            "WAV input contains no audio samples".to_string(),
        ));
    }
    let resampled = crate::local::resample_linear(&mono, sample_rate, TARGET_SAMPLE_RATE);
    if resampled.is_empty() {
        return Err(AiError::Protocol(
            "resampled audio contains no samples".to_string(),
        ));
    }
    Ok(resampled)
}

fn map_failure(context: &str, error: impl std::fmt::Display) -> AiError {
    AiError::Protocol(format!("{context}: {error}"))
}

fn ensure_model_file(path: &Path, label: &str) -> Result<(), AiError> {
    if path.is_file() {
        Ok(())
    } else {
        Err(AiError::NotFound(format!(
            "bundled STT model file '{label}' is missing at {}",
            path.display()
        )))
    }
}

/// Deterministic argmax: NaN values are ignored, ties go to the lowest index,
/// and an empty or all-NaN slice yields index 0.
fn argmax_f32(values: &[f32]) -> usize {
    let mut best_index = 0usize;
    let mut best_value = f32::NEG_INFINITY;
    let mut found = false;
    for (index, &value) in values.iter().enumerate() {
        if value.is_nan() {
            continue;
        }
        if !found || value > best_value {
            best_value = value;
            best_index = index;
            found = true;
        }
    }
    best_index
}

mod whisper {
    use std::collections::{HashMap, HashSet};

    use candle_core::{Device, IndexOp, Tensor};
    use candle_nn::VarBuilder;
    use candle_transformers::models::whisper::{
        self as whisper_model, Config as WhisperConfig, audio, model::Whisper,
    };

    use crate::AiError;
    use crate::local::VerifiedModel;

    use super::{argmax_f32, map_failure};

    const SAMPLE_RATE_F64: f64 = 16_000.0;
    const N_FFT_F64: f64 = 400.0;
    const MEL_FREQS: usize = whisper_model::N_FFT / 2 + 1;
    const TARGET_MEL_FRAMES: usize = whisper_model::N_FRAMES;
    const CHUNK_SAMPLES: usize = whisper_model::N_SAMPLES;
    const DEFAULT_LANGUAGE_TOKEN: &str = "<|en|>";
    const MAX_TOKEN_ID: u32 = 1_000_000;
    const MAX_VOCAB_SIZE: usize = 1_000_000;

    pub(super) fn transcribe(model: &VerifiedModel, audio: &[f32]) -> Result<String, AiError> {
        let config_bytes = model.read("config.json")?;
        let config: WhisperConfig = serde_json::from_slice(&config_bytes)
            .map_err(|error| AiError::Config(format!("parse whisper config.json: {error}")))?;
        validate_config(&config)?;

        let vocab_bytes = model.read("vocab.json")?;
        let added_bytes = model.read("added_tokens.json")?;
        // merges.txt is only required to encode text prompts. Greedy decoding starts
        // from fixed special tokens and only needs vocab.json/added_tokens.json to
        // turn generated token ids back into bytes.
        let tokenizer = WhisperTokenizer::from_json(&vocab_bytes, &added_bytes)?;
        let specials = tokenizer.resolve_specials(config.vocab_size)?;

        let weights = model.read("model.safetensors")?;
        let device = Device::Cpu;
        let mut whisper = {
            let vb = VarBuilder::from_slice_safetensors(&weights, whisper_model::DTYPE, &device)
                .map_err(|error| map_failure("load whisper safetensors", error))?;
            Whisper::load(&vb, config.clone())
                .map_err(|error| map_failure("load whisper model", error))?
        };
        drop(weights);

        let filters = mel_filterbank(config.num_mel_bins)?;
        let max_new_tokens = (config.max_target_positions / 2)
            .max(1)
            .min(
                config
                    .max_target_positions
                    .saturating_sub(specials.initial.len()),
            );

        let mut pieces: Vec<String> = Vec::new();
        let mut chunk_buffer = vec![0f32; CHUNK_SAMPLES];
        for chunk in audio.chunks(CHUNK_SAMPLES) {
            chunk_buffer.fill(0.0);
            chunk_buffer[..chunk.len()].copy_from_slice(chunk);

            let mel = audio::pcm_to_mel(&config, &chunk_buffer, &filters);
            let total_frames = mel.len() / config.num_mel_bins;
            let input_mel =
                select_mel_frames(&mel, config.num_mel_bins, total_frames, TARGET_MEL_FRAMES)?;
            let mel_tensor = Tensor::from_vec(
                input_mel,
                (1, config.num_mel_bins, TARGET_MEL_FRAMES),
                &device,
            )
            .map_err(|error| map_failure("build whisper mel tensor", error))?;

            whisper.reset_kv_cache();
            let encoded = whisper
                .encoder
                .forward(&mel_tensor, true)
                .map_err(|error| map_failure("run whisper encoder", error))?;
            drop(mel_tensor);

            let generated = greedy_decode(
                &mut whisper,
                &encoded,
                &specials.initial,
                specials.eot,
                &config.suppress_tokens,
                config.vocab_size,
                max_new_tokens,
            )?;
            let text = tokenizer.decode(&generated);
            let text = text.trim();
            if !text.is_empty() {
                pieces.push(text.to_string());
            }
        }
        Ok(pieces.join(" "))
    }

    fn validate_config(config: &WhisperConfig) -> Result<(), AiError> {
        if config.num_mel_bins != 80 && config.num_mel_bins != 128 {
            return Err(AiError::Config(format!(
                "unsupported whisper num_mel_bins {}; expected 80 or 128",
                config.num_mel_bins
            )));
        }
        if config.max_source_positions != 1500 {
            return Err(AiError::Config(format!(
                "unsupported whisper max_source_positions {}; expected 1500",
                config.max_source_positions
            )));
        }
        if !(8..=4096).contains(&config.max_target_positions) {
            return Err(AiError::Config(format!(
                "unsupported whisper max_target_positions {}",
                config.max_target_positions
            )));
        }
        if config.d_model == 0 || config.d_model > 8192 {
            return Err(AiError::Config(format!(
                "unsupported whisper d_model {}",
                config.d_model
            )));
        }
        if config.encoder_layers == 0
            || config.encoder_layers > 128
            || config.decoder_layers == 0
            || config.decoder_layers > 128
        {
            return Err(AiError::Config(
                "unsupported whisper encoder/decoder layer count".to_string(),
            ));
        }
        if config.encoder_attention_heads == 0
            || config.decoder_attention_heads == 0
            || config.d_model % config.encoder_attention_heads != 0
            || config.d_model % config.decoder_attention_heads != 0
        {
            return Err(AiError::Config(
                "whisper attention head count does not divide d_model".to_string(),
            ));
        }
        if config.vocab_size == 0 || config.vocab_size > MAX_VOCAB_SIZE {
            return Err(AiError::Config(format!(
                "unsupported whisper vocab_size {}",
                config.vocab_size
            )));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn greedy_decode(
        model: &mut Whisper,
        encoded: &Tensor,
        initial: &[u32],
        eot_token: u32,
        suppress_tokens: &[u32],
        vocab_size: usize,
        max_new_tokens: usize,
    ) -> Result<Vec<u32>, AiError> {
        let device = encoded.device();
        let mut tokens: Vec<u32> = Vec::with_capacity(initial.len().saturating_add(max_new_tokens));
        tokens.extend_from_slice(initial);
        let mut generated: Vec<u32> = Vec::with_capacity(max_new_tokens);
        for step in 0..max_new_tokens {
            let tokens_tensor = Tensor::new(tokens.as_slice(), device)
                .and_then(|tensor| tensor.unsqueeze(0))
                .map_err(|error| map_failure("build whisper decoder tokens", error))?;
            let hidden = model
                .decoder
                .forward(&tokens_tensor, encoded, step == 0)
                .map_err(|error| map_failure("run whisper decoder", error))?;
            let (_, seq_len, _) = hidden
                .dims3()
                .map_err(|error| map_failure("inspect whisper decoder output", error))?;
            let last_index = seq_len.checked_sub(1).ok_or_else(|| {
                AiError::Protocol("whisper decoder returned an empty sequence".to_string())
            })?;
            let last_hidden = hidden
                .narrow(1, last_index, 1)
                .map_err(|error| map_failure("select whisper decoder position", error))?;
            let logits_tensor = model
                .decoder
                .final_linear(&last_hidden)
                .map_err(|error| map_failure("compute whisper logits", error))?;
            let logits_row = logits_tensor
                .i((0, 0))
                .map_err(|error| map_failure("read whisper logits", error))?;
            let mut logits: Vec<f32> = logits_row
                .to_vec1()
                .map_err(|error| map_failure("extract whisper logits", error))?;
            if logits.len() < vocab_size {
                return Err(AiError::Protocol(format!(
                    "whisper decoder produced {} logits for vocab_size {vocab_size}",
                    logits.len()
                )));
            }
            for &token in suppress_tokens {
                if let Some(value) = logits.get_mut(token as usize) {
                    *value = f32::NEG_INFINITY;
                }
            }
            let next_token = argmax_f32(&logits[..vocab_size]) as u32;
            if next_token == eot_token {
                break;
            }
            generated.push(next_token);
            tokens.push(next_token);
            if tokens.len() >= model.config.max_target_positions {
                break;
            }
        }
        Ok(generated)
    }
    struct WhisperTokenizer {
        id_to_token: Vec<Option<String>>,
        token_to_id: HashMap<String, u32>,
        special_ids: HashSet<u32>,
    }

    struct WhisperSpecialTokens {
        eot: u32,
        initial: Vec<u32>,
    }

    impl WhisperTokenizer {
        fn from_json(vocab_json: &[u8], added_json: &[u8]) -> Result<Self, AiError> {
            let vocab: HashMap<String, u32> = serde_json::from_slice(vocab_json)
                .map_err(|error| AiError::Protocol(format!("parse whisper vocab.json: {error}")))?;
            let added: HashMap<String, u32> = serde_json::from_slice(added_json).map_err(|error| {
                AiError::Protocol(format!("parse whisper added_tokens.json: {error}"))
            })?;
            if vocab.is_empty() {
                return Err(AiError::Protocol("whisper vocab.json is empty".to_string()));
            }
            let mut entries: Vec<(u32, bool, String)> =
                Vec::with_capacity(vocab.len().saturating_add(added.len()));
            for (token, id) in vocab {
                if id > MAX_TOKEN_ID {
                    return Err(AiError::Protocol(format!(
                        "whisper vocab token id {id} exceeds {MAX_TOKEN_ID}"
                    )));
                }
                entries.push((id, false, token));
            }
            for (token, id) in added {
                if id > MAX_TOKEN_ID {
                    return Err(AiError::Protocol(format!(
                        "whisper added token id {id} exceeds {MAX_TOKEN_ID}"
                    )));
                }
                entries.push((id, true, token));
            }
            // Sort so that duplicate ids or tokens resolve deterministically, preferring
            // added tokens over regular vocabulary entries.
            entries.sort_by(|left, right| {
                left.0
                    .cmp(&right.0)
                    .then_with(|| right.1.cmp(&left.1))
                    .then_with(|| left.2.cmp(&right.2))
            });
            let max_id = entries.last().map_or(0, |entry| entry.0) as usize;
            let mut id_to_token: Vec<Option<String>> = vec![None; max_id + 1];
            let mut token_to_id = HashMap::with_capacity(entries.len());
            let mut special_ids = HashSet::new();
            for (id, is_added, token) in entries {
                let index = id as usize;
                if id_to_token[index].is_some() {
                    continue;
                }
                if is_added || is_special_token(&token) {
                    special_ids.insert(id);
                }
                token_to_id.insert(token.clone(), id);
                id_to_token[index] = Some(token);
            }
            Ok(Self {
                id_to_token,
                token_to_id,
                special_ids,
            })
        }

        fn token_id(&self, token: &str) -> Option<u32> {
            self.token_to_id.get(token).copied()
        }

        fn resolve_specials(&self, vocab_size: usize) -> Result<WhisperSpecialTokens, AiError> {
            let lookup = |token: &str| -> Option<u32> {
                self.token_id(token)
                    .filter(|id| (*id as usize) < vocab_size)
            };
            let sot = lookup(whisper_model::SOT_TOKEN).ok_or_else(|| {
                AiError::Protocol(format!(
                    "whisper tokenizer has no usable '{}' token",
                    whisper_model::SOT_TOKEN
                ))
            })?;
            let eot = lookup(whisper_model::EOT_TOKEN).ok_or_else(|| {
                AiError::Protocol(format!(
                    "whisper tokenizer has no usable '{}' token",
                    whisper_model::EOT_TOKEN
                ))
            })?;
            let mut initial = Vec::with_capacity(4);
            initial.push(sot);
            if let Some(language) = lookup(DEFAULT_LANGUAGE_TOKEN) {
                initial.push(language);
            }
            if let Some(task) = lookup(whisper_model::TRANSCRIBE_TOKEN) {
                initial.push(task);
            }
            if let Some(no_timestamps) = lookup(whisper_model::NO_TIMESTAMPS_TOKEN) {
                initial.push(no_timestamps);
            }
            Ok(WhisperSpecialTokens { eot, initial })
        }

        fn decode(&self, ids: &[u32]) -> String {
            let mut bytes: Vec<u8> = Vec::new();
            for &id in ids {
                if self.special_ids.contains(&id) {
                    continue;
                }
                let Some(token) = self
                    .id_to_token
                    .get(id as usize)
                    .and_then(|entry| entry.as_deref())
                else {
                    continue;
                };
                if is_special_token(token) {
                    continue;
                }
                for character in token.chars() {
                    if let Some(byte) = gpt2_char_to_byte(character) {
                        bytes.push(byte);
                    }
                }
            }
            String::from_utf8_lossy(&bytes).into_owned()
        }
    }

    fn is_special_token(token: &str) -> bool {
        token.len() >= 4 && token.starts_with("<|") && token.ends_with("|>")
    }

    fn is_direct_gpt2_byte_codepoint(value: u32) -> bool {
        (33..=126).contains(&value) || (161..=172).contains(&value) || (174..=255).contains(&value)
    }

    /// Reverse of the GPT-2 `bytes_to_unicode` table: recover the raw byte
    /// represented by one character of a byte-level BPE token.
    fn gpt2_char_to_byte(character: char) -> Option<u8> {
        let codepoint = character as u32;
        if is_direct_gpt2_byte_codepoint(codepoint) {
            return u8::try_from(codepoint).ok();
        }
        if codepoint < 256 {
            return None;
        }
        let mut skip_index = codepoint - 256;
        for byte in 0u32..=255 {
            if is_direct_gpt2_byte_codepoint(byte) {
                continue;
            }
            if skip_index == 0 {
                return u8::try_from(byte).ok();
            }
            skip_index -= 1;
        }
        None
    }

    fn hz_to_mel_slaney(frequency: f64) -> f64 {
        const F_SP: f64 = 200.0 / 3.0;
        const MIN_LOG_HZ: f64 = 1000.0;
        let log_step = 6.4_f64.ln() / 27.0;
        if frequency >= MIN_LOG_HZ {
            MIN_LOG_HZ / F_SP + (frequency / MIN_LOG_HZ).ln() / log_step
        } else {
            frequency / F_SP
        }
    }

    fn mel_to_hz_slaney(mel: f64) -> f64 {
        const F_SP: f64 = 200.0 / 3.0;
        const MIN_LOG_HZ: f64 = 1000.0;
        let log_step = 6.4_f64.ln() / 27.0;
        let min_log_mel = MIN_LOG_HZ / F_SP;
        if mel >= min_log_mel {
            MIN_LOG_HZ * (log_step * (mel - min_log_mel)).exp()
        } else {
            F_SP * mel
        }
    }

    /// Standard Whisper Slaney mel filterbank, row-major `[n_mels][201]`,
    /// matching `librosa.filters.mel(sr=16000, n_fft=400, n_mels=n)`.
    fn mel_filterbank(num_mel_bins: usize) -> Result<Vec<f32>, AiError> {
        if num_mel_bins != 80 && num_mel_bins != 128 {
            return Err(AiError::Config(format!(
                "unsupported whisper mel bin count {num_mel_bins}"
            )));
        }
        let nyquist_hz = SAMPLE_RATE_F64 / 2.0;
        let min_mel = hz_to_mel_slaney(0.0);
        let max_mel = hz_to_mel_slaney(nyquist_hz);
        let point_count = num_mel_bins + 2;
        let step = (max_mel - min_mel) / (point_count - 1) as f64;
        let mut mel_points_hz = Vec::with_capacity(point_count);
        for index in 0..point_count {
            let mel = min_mel + step * index as f64;
            mel_points_hz.push(mel_to_hz_slaney(mel));
        }
        mel_points_hz[point_count - 1] = mel_to_hz_slaney(max_mel);

        let freq_step = SAMPLE_RATE_F64 / N_FFT_F64;
        let mut filters = vec![0f32; num_mel_bins * MEL_FREQS];
        for mel_bin in 0..num_mel_bins {
            let lower = mel_points_hz[mel_bin];
            let center = mel_points_hz[mel_bin + 1];
            let upper = mel_points_hz[mel_bin + 2];
            let enorm = 2.0 / (upper - lower);
            let row = mel_bin * MEL_FREQS;
            for bin in 0..MEL_FREQS {
                let frequency = bin as f64 * freq_step;
                let rising = (frequency - lower) / (center - lower);
                let falling = (upper - frequency) / (upper - center);
                let weight = rising.min(falling).max(0.0) * enorm;
                filters[row + bin] = weight as f32;
            }
        }
        Ok(filters)
    }

    fn select_mel_frames(
        mel: &[f32],
        num_mel_bins: usize,
        total_frames: usize,
        wanted_frames: usize,
    ) -> Result<Vec<f32>, AiError> {
        if num_mel_bins == 0 || wanted_frames == 0 {
            return Err(AiError::Protocol(
                "invalid whisper mel frame selection".to_string(),
            ));
        }
        if total_frames < wanted_frames
            || mel.len() != num_mel_bins.saturating_mul(total_frames)
            || total_frames == 0
        {
            return Err(AiError::Protocol(format!(
                "whisper mel spectrogram has {} values for {num_mel_bins} bins and {total_frames} frames",
                mel.len()
            )));
        }
        let mut selected = Vec::with_capacity(num_mel_bins.saturating_mul(wanted_frames));
        for bin in 0..num_mel_bins {
            let start = bin * total_frames;
            selected.extend_from_slice(&mel[start..start + wanted_frames]);
        }
        Ok(selected)
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        fn tiny_config(num_mel_bins: usize) -> WhisperConfig {
            WhisperConfig {
                num_mel_bins,
                max_source_positions: 1500,
                d_model: 384,
                encoder_attention_heads: 6,
                encoder_layers: 4,
                vocab_size: 51865,
                max_target_positions: 448,
                decoder_attention_heads: 6,
                decoder_layers: 4,
                suppress_tokens: Vec::new(),
            }
        }

        #[test]
        fn mel_filterbank_is_finite_deterministic_and_matches_slaney_shape() {
            let filters80 = mel_filterbank(80).unwrap();
            assert_eq!(filters80.len(), 80 * 201);
            assert_eq!(filters80, mel_filterbank(80).unwrap());
            assert!(filters80.iter().all(|weight| weight.is_finite() && *weight >= 0.0));
            assert!((filters80[1] - 0.024_862_595).abs() < 1e-6);
            assert!(
                filters80[..201]
                    .iter()
                    .enumerate()
                    .all(|(bin, weight)| bin == 1 || *weight == 0.0)
            );
            for mel_bin in 0..80 {
                let row = &filters80[mel_bin * 201..(mel_bin + 1) * 201];
                assert!(row.iter().any(|weight| *weight > 0.0));
            }

            let filters128 = mel_filterbank(128).unwrap();
            assert_eq!(filters128.len(), 128 * 201);
            assert_eq!(filters128, mel_filterbank(128).unwrap());
            assert!(filters128.iter().all(|weight| weight.is_finite() && *weight >= 0.0));
            assert!((filters128[1] - 0.012_373_987).abs() < 1e-6);
            assert!(mel_filterbank(64).is_err());
        }

        #[test]
        fn config_deserializes_and_rejects_unsupported_values() {
            let json = r#"{"num_mel_bins":80,"max_source_positions":1500,"d_model":384,"encoder_attention_heads":6,"encoder_layers":4,"vocab_size":51865,"max_target_positions":448,"decoder_attention_heads":6,"decoder_layers":4}"#;
            let config: WhisperConfig = serde_json::from_str(json).unwrap();
            validate_config(&config).unwrap();
            assert!(config.suppress_tokens.is_empty());

            let mut bad_bins = config.clone();
            bad_bins.num_mel_bins = 64;
            assert!(matches!(validate_config(&bad_bins), Err(AiError::Config(_))));

            let mut bad_heads = config.clone();
            bad_heads.encoder_attention_heads = 5;
            assert!(matches!(validate_config(&bad_heads), Err(AiError::Config(_))));
        }

        #[test]
        fn gpt2_byte_decoder_maps_byte_representatives() {
            assert_eq!(gpt2_char_to_byte('A'), Some(65));
            assert_eq!(gpt2_char_to_byte('\u{00e9}'), Some(0xe9));
            assert_eq!(gpt2_char_to_byte('\u{0120}'), Some(b' '));
            assert_eq!(gpt2_char_to_byte('\u{010a}'), Some(b'\n'));
            assert_eq!(gpt2_char_to_byte('\u{0100}'), Some(0));
            assert_eq!(gpt2_char_to_byte('\u{0143}'), Some(173));
            assert_eq!(gpt2_char_to_byte('\u{2192}'), None);
        }

        #[test]
        fn tokenizer_decodes_byte_level_tokens_and_skips_specials() {
            let vocab = r#"{"h":0,"i":1,"\u0120":2,"!":3,"\u00c3":4,"\u00a9":5,"<|endoftext|>":6}"#;
            let added = r#"{"<|startoftranscript|>":7,"<|en|>":8,"<|transcribe|>":9,"<|notimestamps|>":10}"#;
            let tokenizer = WhisperTokenizer::from_json(vocab.as_bytes(), added.as_bytes()).unwrap();

            assert_eq!(tokenizer.decode(&[0, 1, 2, 3]), "hi !");
            assert_eq!(
                tokenizer.decode(&[7, 0, 8, 1, 9, 2, 10, 3, 6]),
                "hi !"
            );
            assert_eq!(tokenizer.decode(&[4, 5]), "\u{00e9}");
            assert_eq!(tokenizer.decode(&[999, 0]), "h");
            assert_eq!(tokenizer.decode(&[6, 7, 8]), "");
            assert_eq!(tokenizer.token_id("<|en|>"), Some(8));

            let specials = tokenizer.resolve_specials(11).unwrap();
            assert_eq!(specials.eot, 6);
            assert_eq!(specials.initial, vec![7, 8, 9, 10]);
            assert!(tokenizer.resolve_specials(7).is_err());

            let without_sot = WhisperTokenizer::from_json(vocab.as_bytes(), b"{}").unwrap();
            assert!(matches!(
                without_sot.resolve_specials(11),
                Err(AiError::Protocol(_))
            ));
            assert!(WhisperTokenizer::from_json(b"{}", added.as_bytes()).is_err());
        }

        #[test]
        fn mel_frame_selection_takes_leading_frames_per_bin() {
            let mel = vec![0., 1., 2., 3., 4., 10., 11., 12., 13., 14.];
            let selected = select_mel_frames(&mel, 2, 5, 3).unwrap();
            assert_eq!(selected, vec![0., 1., 2., 10., 11., 12.]);
            assert!(select_mel_frames(&mel, 2, 5, 6).is_err());
            assert!(select_mel_frames(&mel, 2, 4, 3).is_err());
            assert!(select_mel_frames(&mel, 0, 5, 3).is_err());
        }

        #[test]
        fn candle_mel_pipeline_produces_expected_frames() {
            let config = tiny_config(80);
            let filters = mel_filterbank(80).unwrap();
            let silence = vec![0f32; CHUNK_SAMPLES];
            let mel = audio::pcm_to_mel(&config, &silence, &filters);
            let total_frames = mel.len() / config.num_mel_bins;
            assert_eq!(total_frames, 4500);
            assert!(mel.iter().all(|value| value.is_finite()));
            let selected =
                select_mel_frames(&mel, config.num_mel_bins, total_frames, TARGET_MEL_FRAMES)
                    .unwrap();
            assert_eq!(selected.len(), 80 * 3000);
            assert!(selected.iter().all(|value| value.is_finite()));
        }
    }
}

mod parakeet {
    use std::borrow::Cow;

    use tract_onnx::prelude::*;

    use super::{argmax_f32, ensure_model_file, map_failure};
    use crate::AiError;
    use crate::local::VerifiedModel;

    const NEMO_FEATURES: usize = 128;
    const ENCODER_DIM: usize = 1024;
    const DECODER_STATE_LAYERS: usize = 2;
    const DECODER_HIDDEN: usize = 640;
    const TDT_DURATION_BINS: usize = 5;
    const MIN_FEATURE_SAMPLES: usize = 512;
    const DEFAULT_MAX_AUDIO_SAMPLES: usize = 6_399_999;
    const DEFAULT_MAX_TOKENS_PER_STEP: usize = 10;
    const MAX_TOKENS_PER_STEP_LIMIT: usize = 1000;
    const MAX_DECODED_TOKENS: usize = 1_000_000;

    const NEMO_N_FFT: usize = 512;
    const NEMO_WIN_LENGTH: usize = 400;
    const NEMO_HOP_LENGTH: usize = 160;
    const NEMO_REFLECT_PAD: usize = NEMO_N_FFT / 2;
    const NEMO_WINDOW_PAD: usize = (NEMO_N_FFT - NEMO_WIN_LENGTH) / 2;
    const NEMO_MEL_FREQS: usize = NEMO_N_FFT / 2 + 1;
    const NEMO_PREEMPHASIS: f32 = 0.97;
    const NEMO_LOG_ZERO_GUARD: f32 = 1.0 / 16_777_216.0;
    const NEMO_NORMALIZATION_EPSILON: f32 = 1e-5;

    #[derive(Debug, Clone, serde::Deserialize)]
    #[serde(default)]
    struct ParakeetConfig {
        model_type: Option<String>,
        max_audio_samples: usize,
        features_size: usize,
        subsampling_factor: usize,
        max_tokens_per_step: usize,
    }

    impl Default for ParakeetConfig {
        fn default() -> Self {
            Self {
                model_type: None,
                max_audio_samples: DEFAULT_MAX_AUDIO_SAMPLES,
                features_size: NEMO_FEATURES,
                subsampling_factor: 8,
                max_tokens_per_step: DEFAULT_MAX_TOKENS_PER_STEP,
            }
        }
    }

    struct ParakeetVocab {
        tokens: Vec<String>,
        blank_id: usize,
    }

    struct DecoderState {
        state1: TValue,
        state2: TValue,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct TdtDecision {
        token: usize,
        duration: usize,
        emit: bool,
        advance: usize,
        next_emitted: usize,
    }

    pub(super) fn transcribe(model: &VerifiedModel, audio: &[f32]) -> Result<String, AiError> {
        let config = load_config(model)?;
        if audio.is_empty() {
            return Err(AiError::Protocol(
                "audio input contains no samples".to_string(),
            ));
        }
        if audio.len() > config.max_audio_samples {
            return Err(AiError::Unsupported(format!(
                "audio is too long for parakeet-onnx: {} samples at 16 kHz exceeds the model limit of {} samples",
                audio.len(),
                config.max_audio_samples
            )));
        }
        let vocab = load_vocab(model)?;
        let waveforms: Cow<'_, [f32]> = if audio.len() < MIN_FEATURE_SAMPLES {
            let mut padded = vec![0f32; MIN_FEATURE_SAMPLES];
            padded[..audio.len()].copy_from_slice(audio);
            Cow::Owned(padded)
        } else {
            Cow::Borrowed(audio)
        };
        let waveforms = waveforms.as_ref();

        // nemo128.onnx is the bundled frontend. tract 0.22.6 expects a rank-3 STFT
        // input while nemo128.onnx feeds a rank-2 real signal, so a pure-Rust NeMo
        // log-mel fallback matching nemo128.onnx/onnx-asr is used when tract rejects
        // the frontend graph.
        let (features, frames, features_len) = match features_with_nemo128_onnx(model, waveforms) {
            Ok(result) => result,
            Err(_) => nemo_log_mel_features(waveforms),
        };
        if frames == 0
            || features_len == 0
            || features_len > frames
            || features.len() != NEMO_FEATURES.saturating_mul(frames)
        {
            return Err(AiError::Protocol(
                "parakeet-onnx feature extractor returned invalid shapes".to_string(),
            ));
        }

        let (encoder_data, encoder_len) = encode_with_onnx(model, &features, frames, features_len)?;
        drop(features);

        let vocab_size = vocab.tokens.len();
        let expected_logits = vocab_size
            .checked_add(TDT_DURATION_BINS)
            .ok_or_else(|| AiError::Config("parakeet vocab size is too large".to_string()))?;
        let decoder_path = model.path("decoder_joint-model.onnx")?;
        ensure_model_file(&decoder_path, "decoder_joint-model.onnx")?;
        let mut decoder_model = onnx()
            .model_for_path(&decoder_path)
            .map_err(|error| map_failure("load decoder_joint-model.onnx", error))?;
        decoder_model
            .set_output_names(["outputs", "output_states_1", "output_states_2"])
            .map_err(|error| map_failure("bind decoder_joint-model.onnx outputs", error))?;
        set_input_facts(
            &mut decoder_model,
            &[
                (
                    "encoder_outputs",
                    fact(DatumType::F32, &[1, ENCODER_DIM, 1]),
                ),
                ("targets", fact(DatumType::I32, &[1, 1])),
                ("target_length", fact(DatumType::I32, &[1])),
                (
                    "input_states_1",
                    fact(
                        DatumType::F32,
                        &[DECODER_STATE_LAYERS, 1, DECODER_HIDDEN],
                    ),
                ),
                (
                    "input_states_2",
                    fact(
                        DatumType::F32,
                        &[DECODER_STATE_LAYERS, 1, DECODER_HIDDEN],
                    ),
                ),
            ],
        )?;
        let decoder_plan = decoder_model
            .into_optimized()
            .map_err(|error| map_failure("optimize decoder_joint-model.onnx", error))?
            .into_runnable()
            .map_err(|error| map_failure("compile decoder_joint-model.onnx", error))?;

        let initial_state = DecoderState {
            state1: TValue::from(
                Tensor::zero::<f32>(&[DECODER_STATE_LAYERS, 1, DECODER_HIDDEN])
                    .map_err(|error| map_failure("allocate decoder state", error))?,
            ),
            state2: TValue::from(
                Tensor::zero::<f32>(&[DECODER_STATE_LAYERS, 1, DECODER_HIDDEN])
                    .map_err(|error| map_failure("allocate decoder state", error))?,
            ),
        };

        let tokens = tdt_greedy_decode(
            initial_state,
            encoder_len,
            vocab.blank_id,
            config.max_tokens_per_step,
            MAX_DECODED_TOKENS,
            |t, last_token, state| {
                let start = t.checked_mul(ENCODER_DIM).ok_or_else(|| {
                    AiError::Protocol("parakeet-onnx decoder time step overflow".to_string())
                })?;
                let end = start.checked_add(ENCODER_DIM).ok_or_else(|| {
                    AiError::Protocol("parakeet-onnx decoder time step overflow".to_string())
                })?;
                let frame = encoder_data.get(start..end).ok_or_else(|| {
                    AiError::Protocol(
                        "parakeet-onnx encoder output frame is out of range".to_string(),
                    )
                })?;
                let encoder_tensor = Tensor::from_shape(&[1, ENCODER_DIM, 1], frame)
                    .map_err(|error| map_failure("build decoder_joint encoder input", error))?;
                let target = i32::try_from(last_token.unwrap_or(vocab.blank_id)).map_err(|_| {
                    AiError::Protocol("parakeet-onnx token id does not fit in i32".to_string())
                })?;
                let targets_tensor = Tensor::from_shape(&[1, 1], &[target])
                    .map_err(|error| map_failure("build decoder_joint targets input", error))?;
                let target_length_tensor = Tensor::from_shape(&[1], &[1i32])
                    .map_err(|error| map_failure("build decoder_joint length input", error))?;

                let mut inputs: TVec<TValue> = TVec::new();
                inputs.push(TValue::from(encoder_tensor));
                inputs.push(TValue::from(targets_tensor));
                inputs.push(TValue::from(target_length_tensor));
                inputs.push(state.state1.clone());
                inputs.push(state.state2.clone());
                let outputs = decoder_plan
                    .run(inputs)
                    .map_err(|error| map_failure("run decoder_joint-model.onnx", error))?;
                if outputs.len() != 3 {
                    return Err(AiError::Protocol(format!(
                        "decoder_joint-model.onnx returned {} outputs, expected 3",
                        outputs.len()
                    )));
                }
                let logits_view = outputs[0]
                    .to_array_view::<f32>()
                    .map_err(|error| map_failure("read decoder_joint logits", error))?;
                let shape = logits_view.shape();
                if logits_view.len() != expected_logits
                    || shape.last() != Some(&expected_logits)
                {
                    return Err(AiError::Protocol(format!(
                        "decoder_joint-model.onnx produced logits shape {shape:?}, expected a trailing dimension of {expected_logits}"
                    )));
                }
                let values: Vec<f32> = logits_view.iter().copied().collect();
                let (token_logits, duration_logits) = values.split_at(vocab_size);
                Ok((
                    token_logits.to_vec(),
                    duration_logits.to_vec(),
                    DecoderState {
                        state1: outputs[1].clone(),
                        state2: outputs[2].clone(),
                    },
                ))
            },
        )?;
        Ok(decode_parakeet_tokens(&vocab, &tokens))
    }

    fn load_config(model: &VerifiedModel) -> Result<ParakeetConfig, AiError> {
        let bytes = model.read("config.json")?;
        let config: ParakeetConfig = serde_json::from_slice(&bytes)
            .map_err(|error| AiError::Config(format!("parse parakeet config.json: {error}")))?;
        validate_config(config)
    }

    fn validate_config(config: ParakeetConfig) -> Result<ParakeetConfig, AiError> {
        if let Some(model_type) = config.model_type.as_deref() {
            if !model_type.is_empty() && model_type != "nemo-conformer-tdt" {
                return Err(AiError::Config(format!(
                    "unsupported parakeet-onnx model_type '{model_type}'"
                )));
            }
        }
        if config.features_size != NEMO_FEATURES {
            return Err(AiError::Config(format!(
                "parakeet-onnx requires features_size {NEMO_FEATURES}, got {}",
                config.features_size
            )));
        }
        if config.subsampling_factor == 0 {
            return Err(AiError::Config(
                "parakeet-onnx subsampling_factor must be positive".to_string(),
            ));
        }
        if config.max_audio_samples == 0 {
            return Err(AiError::Config(
                "parakeet-onnx max_audio_samples must be positive".to_string(),
            ));
        }
        if config.max_tokens_per_step == 0 || config.max_tokens_per_step > MAX_TOKENS_PER_STEP_LIMIT
        {
            return Err(AiError::Config(format!(
                "parakeet-onnx max_tokens_per_step {} is out of range",
                config.max_tokens_per_step
            )));
        }
        Ok(config)
    }

    fn load_vocab(model: &VerifiedModel) -> Result<ParakeetVocab, AiError> {
        let bytes = model.read("vocab.txt")?;
        let text = String::from_utf8(bytes)
            .map_err(|error| AiError::Protocol(format!("parakeet vocab.txt is not UTF-8: {error}")))?;
        parse_vocab(&text)
    }
    fn parse_vocab(text: &str) -> Result<ParakeetVocab, AiError> {
        let mut entries: Vec<(usize, String)> = Vec::new();
        let mut max_id = 0usize;
        for (line_index, raw_line) in text.lines().enumerate() {
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            if entries.len() >= MAX_DECODED_TOKENS {
                return Err(AiError::Protocol(
                    "parakeet vocab.txt has too many entries".to_string(),
                ));
            }
            let (token, id_text) = line.rsplit_once(' ').ok_or_else(|| {
                AiError::Protocol(format!("invalid parakeet vocab line {}", line_index + 1))
            })?;
            let id_text = id_text.trim();
            if token.is_empty() || id_text.is_empty() {
                return Err(AiError::Protocol(format!(
                    "invalid parakeet vocab line {}",
                    line_index + 1
                )));
            }
            let id: usize = id_text.parse().map_err(|_| {
                AiError::Protocol(format!(
                    "invalid token id on parakeet vocab line {}",
                    line_index + 1
                ))
            })?;
            if id > MAX_DECODED_TOKENS {
                return Err(AiError::Protocol(format!(
                    "parakeet vocab token id {id} exceeds {MAX_DECODED_TOKENS}"
                )));
            }
            let token = token.replace('\u{2581}', " ");
            entries.push((id, token));
            if id > max_id {
                max_id = id;
            }
        }
        if entries.is_empty() {
            return Err(AiError::Protocol(
                "parakeet vocab.txt is empty".to_string(),
            ));
        }
        let mut slots: Vec<Option<String>> = vec![None; max_id + 1];
        for (id, token) in entries {
            if slots[id].is_some() {
                return Err(AiError::Protocol(format!(
                    "duplicate parakeet vocab id {id}"
                )));
            }
            slots[id] = Some(token);
        }
        let mut tokens: Vec<String> = Vec::with_capacity(slots.len());
        for (id, slot) in slots.into_iter().enumerate() {
            let token = slot.ok_or_else(|| {
                AiError::Protocol(format!("parakeet vocab is missing token id {id}"))
            })?;
            tokens.push(token);
        }
        let blank_id = tokens
            .iter()
            .position(|token| token == "<blk>")
            .ok_or_else(|| {
                AiError::Protocol("parakeet vocab is missing the <blk> token".to_string())
            })?;
        Ok(ParakeetVocab { tokens, blank_id })
    }

    fn decode_parakeet_tokens(vocab: &ParakeetVocab, token_ids: &[usize]) -> String {
        let mut text = String::new();
        for &id in token_ids {
            if let Some(token) = vocab.tokens.get(id) {
                text.push_str(token);
            }
        }
        text.trim().to_string()
    }

    fn tdt_decision(
        token_logits: &[f32],
        duration_logits: &[f32],
        blank_id: usize,
        emitted_tokens: usize,
        max_tokens_per_step: usize,
    ) -> TdtDecision {
        let token = argmax_f32(token_logits);
        let duration = argmax_f32(duration_logits);
        let emit = token != blank_id;
        let mut next_emitted = emitted_tokens.saturating_add(if emit { 1 } else { 0 });
        let advance = if duration > 0 {
            next_emitted = 0;
            duration
        } else if !emit || next_emitted >= max_tokens_per_step {
            next_emitted = 0;
            1
        } else {
            0
        };
        TdtDecision {
            token,
            duration,
            emit,
            advance,
            next_emitted,
        }
    }

    fn tdt_greedy_decode<S, F>(
        initial_state: S,
        enc_len: usize,
        blank_id: usize,
        max_tokens_per_step: usize,
        max_tokens: usize,
        mut infer: F,
    ) -> Result<Vec<usize>, AiError>
    where
        F: FnMut(usize, Option<usize>, &S) -> Result<(Vec<f32>, Vec<f32>, S), AiError>,
    {
        let mut prev_state = initial_state;
        let mut tokens: Vec<usize> = Vec::new();
        let mut t = 0usize;
        let mut emitted_tokens = 0usize;
        while t < enc_len {
            let last_token = tokens.last().copied();
            let (token_logits, duration_logits, next_state) = infer(t, last_token, &prev_state)?;
            let decision = tdt_decision(
                &token_logits,
                &duration_logits,
                blank_id,
                emitted_tokens,
                max_tokens_per_step,
            );
            if decision.emit {
                if tokens.len() >= max_tokens {
                    return Err(AiError::Protocol(format!(
                        "parakeet-onnx decoder exceeded the {max_tokens} token limit"
                    )));
                }
                prev_state = next_state;
                tokens.push(decision.token);
            }
            emitted_tokens = decision.next_emitted;
            t = t.saturating_add(decision.advance);
        }
        Ok(tokens)
    }

    fn fact(datum_type: DatumType, shape: &[usize]) -> InferenceFact {
        InferenceFact::dt_shape(datum_type, shape.iter().copied())
    }

    fn set_input_facts(
        model: &mut InferenceModel,
        inputs: &[(&str, InferenceFact)],
    ) -> Result<(), AiError> {
        let input_names: Vec<String> = model
            .input_outlets()
            .map_err(|error| map_failure("inspect ONNX model inputs", error))?
            .iter()
            .map(|outlet| model.node(outlet.node).name.clone())
            .collect();
        if input_names.len() != inputs.len() {
            return Err(AiError::Protocol(format!(
                "unexpected ONNX input count: expected {}, found {} ({input_names:?})",
                inputs.len(),
                input_names.len()
            )));
        }
        let mut assignments: Vec<(usize, InferenceFact)> = Vec::with_capacity(inputs.len());
        for &(name, ref value) in inputs {
            let index = input_names
                .iter()
                .position(|candidate| candidate.as_str() == name)
                .ok_or_else(|| {
                    AiError::Protocol(format!("ONNX model is missing input '{name}'"))
                })?;
            assignments.push((index, InferenceFact::clone(value)));
        }
        for (index, value) in assignments {
            model
                .set_input_fact(index, value)
                .map_err(|error| map_failure("set ONNX input shape", error))?;
        }
        Ok(())
    }
    fn features_with_nemo128_onnx(
        model: &VerifiedModel,
        waveforms: &[f32],
    ) -> Result<(Vec<f32>, usize, usize), AiError> {
        let path = model.path("nemo128.onnx")?;
        ensure_model_file(&path, "nemo128.onnx")?;
        let sample_count = waveforms.len();
        let mut inference_model = onnx()
            .model_for_path(&path)
            .map_err(|error| map_failure("load nemo128.onnx", error))?;
        inference_model
            .set_output_names(["features", "features_lens"])
            .map_err(|error| map_failure("bind nemo128.onnx outputs", error))?;
        set_input_facts(
            &mut inference_model,
            &[
                ("waveforms", fact(DatumType::F32, &[1, sample_count])),
                ("waveforms_lens", fact(DatumType::I64, &[1])),
            ],
        )?;
        let plan = inference_model
            .into_optimized()
            .map_err(|error| map_failure("optimize nemo128.onnx", error))?
            .into_runnable()
            .map_err(|error| map_failure("compile nemo128.onnx", error))?;
        let waveform_tensor = Tensor::from_shape(&[1, sample_count], waveforms)
            .map_err(|error| map_failure("build nemo128 waveform input", error))?;
        let length_tensor = Tensor::from_shape(&[1], &[sample_count as i64])
            .map_err(|error| map_failure("build nemo128 length input", error))?;
        let mut inputs: TVec<TValue> = TVec::new();
        inputs.push(TValue::from(waveform_tensor));
        inputs.push(TValue::from(length_tensor));
        let outputs = plan
            .run(inputs)
            .map_err(|error| map_failure("run nemo128.onnx", error))?;
        if outputs.len() != 2 {
            return Err(AiError::Protocol(format!(
                "nemo128.onnx returned {} outputs, expected 2",
                outputs.len()
            )));
        }
        let features_view = outputs[0]
            .to_array_view::<f32>()
            .map_err(|error| map_failure("read nemo128 features", error))?;
        let shape = features_view.shape();
        if shape.len() != 3 || shape[0] != 1 || shape[1] != NEMO_FEATURES || shape[2] == 0 {
            return Err(AiError::Protocol(format!(
                "nemo128.onnx produced unexpected feature shape {shape:?}"
            )));
        }
        let frames = shape[2];
        let lengths = outputs[1]
            .to_array_view::<i64>()
            .map_err(|error| map_failure("read nemo128 feature lengths", error))?;
        let length_values: Vec<i64> = lengths.iter().copied().collect();
        if length_values.len() != 1 {
            return Err(AiError::Protocol(
                "nemo128.onnx produced unexpected feature lengths shape".to_string(),
            ));
        }
        let length_raw = length_values[0];
        if length_raw <= 0 {
            return Err(AiError::Protocol(
                "nemo128.onnx produced a non-positive feature length".to_string(),
            ));
        }
        let features_len = usize::try_from(length_raw).map_err(|_| {
            AiError::Protocol("nemo128.onnx feature length is out of range".to_string())
        })?;
        if features_len > frames {
            return Err(AiError::Protocol(format!(
                "nemo128.onnx feature length {features_len} exceeds frame count {frames}"
            )));
        }
        let features: Vec<f32> = features_view.iter().copied().collect();
        if features.len() != NEMO_FEATURES * frames {
            return Err(AiError::Protocol(
                "nemo128.onnx produced an inconsistent feature buffer".to_string(),
            ));
        }
        Ok((features, frames, features_len))
    }

    fn encode_with_onnx(
        model: &VerifiedModel,
        features: &[f32],
        frames: usize,
        features_len: usize,
    ) -> Result<(Vec<f32>, usize), AiError> {
        let path = model.path("encoder-model.onnx")?;
        ensure_model_file(&path, "encoder-model.onnx")?;
        let mut inference_model = onnx()
            .model_for_path(&path)
            .map_err(|error| map_failure("load encoder-model.onnx", error))?;
        inference_model
            .set_output_names(["outputs", "encoded_lengths"])
            .map_err(|error| map_failure("bind encoder-model.onnx outputs", error))?;
        set_input_facts(
            &mut inference_model,
            &[
                (
                    "audio_signal",
                    fact(DatumType::F32, &[1, NEMO_FEATURES, frames]),
                ),
                ("length", fact(DatumType::I64, &[1])),
            ],
        )?;
        let plan = inference_model
            .into_optimized()
            .map_err(|error| map_failure("optimize encoder-model.onnx", error))?
            .into_runnable()
            .map_err(|error| map_failure("compile encoder-model.onnx", error))?;
        let audio_tensor = Tensor::from_shape(&[1, NEMO_FEATURES, frames], features)
            .map_err(|error| map_failure("build encoder audio input", error))?;
        let length_tensor = Tensor::from_shape(&[1], &[features_len as i64])
            .map_err(|error| map_failure("build encoder length input", error))?;
        let mut inputs: TVec<TValue> = TVec::new();
        inputs.push(TValue::from(audio_tensor));
        inputs.push(TValue::from(length_tensor));
        let outputs = plan
            .run(inputs)
            .map_err(|error| map_failure("run encoder-model.onnx", error))?;
        if outputs.len() != 2 {
            return Err(AiError::Protocol(format!(
                "encoder-model.onnx returned {} outputs, expected 2",
                outputs.len()
            )));
        }
        let output_view = outputs[0]
            .to_array_view::<f32>()
            .map_err(|error| map_failure("read encoder outputs", error))?;
        let shape = output_view.shape();
        if shape.len() != 3 || shape[0] != 1 || shape[1] != ENCODER_DIM || shape[2] == 0 {
            return Err(AiError::Protocol(format!(
                "encoder-model.onnx produced unexpected output shape {shape:?}"
            )));
        }
        let encoded_frames = shape[2];
        let lengths = outputs[1]
            .to_array_view::<i64>()
            .map_err(|error| map_failure("read encoded lengths", error))?;
        let length_values: Vec<i64> = lengths.iter().copied().collect();
        if length_values.len() != 1 {
            return Err(AiError::Protocol(
                "encoder-model.onnx produced unexpected encoded_lengths shape".to_string(),
            ));
        }
        let length_raw = length_values[0];
        if length_raw < 0 {
            return Err(AiError::Protocol(
                "encoder-model.onnx produced a negative encoded length".to_string(),
            ));
        }
        let encoded_len = usize::try_from(length_raw)
            .map_err(|_| {
                AiError::Protocol("encoder-model.onnx encoded length is out of range".to_string())
            })?
            .min(encoded_frames);
        let raw: Vec<f32> = output_view.iter().copied().collect();
        if raw.len() != ENCODER_DIM * encoded_frames {
            return Err(AiError::Protocol(
                "encoder-model.onnx produced an inconsistent output buffer".to_string(),
            ));
        }
        // encoder-model.onnx emits [1, 1024, encoded_frames]; transpose the valid
        // prefix to time-major frames so each decoder_joint step can consume one
        // contiguous [1, 1024, 1] vector.
        let mut data = Vec::with_capacity(ENCODER_DIM * encoded_len);
        for frame in 0..encoded_len {
            for channel in 0..ENCODER_DIM {
                data.push(raw[channel * encoded_frames + frame]);
            }
        }
        Ok((data, encoded_len))
    }
    fn torch_linspace_f32(start: f32, stop: f32, num: usize) -> Vec<f32> {
        if num == 0 {
            return Vec::new();
        }
        if num == 1 {
            return vec![start];
        }
        let start64 = f64::from(start);
        let stop64 = f64::from(stop);
        let step = f64::from(((stop64 - start64) / (num - 1) as f64) as f32);
        let mut values = Vec::with_capacity(num);
        for index in 0..num {
            let value = if index < num / 2 {
                start64 + step * index as f64
            } else {
                stop64 - step * (num - index - 1) as f64
            };
            values.push(value as f32);
        }
        values
    }

    fn hz_to_mel_nemo(frequency: f64) -> f64 {
        const MIN_LOG_HZ: f64 = 1000.0;
        if frequency < MIN_LOG_HZ {
            3.0 * frequency / 200.0
        } else {
            15.0 + 27.0 * (frequency / MIN_LOG_HZ + f64::from(f32::EPSILON)).ln() / 6.4_f64.ln()
        }
    }

    fn mel_to_hz_nemo(mel: f64) -> f64 {
        if mel < 15.0 {
            200.0 * mel / 3.0
        } else {
            1000.0 * 6.4_f64.powf((mel - 15.0) / 27.0)
        }
    }

    /// NeMo Slaney mel filterbank as [257 frequency bins][128 mel bins], the
    /// layout expected by the Parakeet encoder.
    fn nemo_mel_filterbank() -> Vec<f32> {
        let min_mel = hz_to_mel_nemo(0.0);
        let max_mel = hz_to_mel_nemo(8000.0);
        let frequencies = torch_linspace_f32(0.0, 8000.0, NEMO_MEL_FREQS);
        let mel_points_hz: Vec<f64> =
            torch_linspace_f32(min_mel as f32, max_mel as f32, NEMO_FEATURES + 2)
                .into_iter()
                .map(|point| mel_to_hz_nemo(f64::from(point)))
                .collect();
        let mut filters = vec![0f32; NEMO_MEL_FREQS * NEMO_FEATURES];
        for (freq_index, &frequency) in frequencies.iter().enumerate() {
            let frequency = f64::from(frequency);
            for mel in 0..NEMO_FEATURES {
                let lower = mel_points_hz[mel];
                let center = mel_points_hz[mel + 1];
                let upper = mel_points_hz[mel + 2];
                let rising = (frequency - lower) / (center - lower);
                let falling = (upper - frequency) / (upper - center);
                let weight = rising.min(falling).max(0.0) * (2.0 / (upper - lower));
                filters[freq_index * NEMO_FEATURES + mel] = weight as f32;
            }
        }
        filters
    }

    fn bit_reverse_bits(mut value: usize, bits: usize) -> usize {
        let mut reversed = 0usize;
        for _ in 0..bits {
            reversed = (reversed << 1) | (value & 1);
            value >>= 1;
        }
        reversed
    }

    fn fft_in_place(
        real: &mut [f64; NEMO_N_FFT],
        imag: &mut [f64; NEMO_N_FFT],
        bit_reverse: &[usize; NEMO_N_FFT],
        cos_table: &[f64; NEMO_N_FFT / 2],
        sin_table: &[f64; NEMO_N_FFT / 2],
    ) {
        for index in 0..NEMO_N_FFT {
            let target = bit_reverse[index];
            if index < target {
                real.swap(index, target);
                imag.swap(index, target);
            }
        }
        let mut length = 2usize;
        while length <= NEMO_N_FFT {
            let half = length / 2;
            let twiddle_step = NEMO_N_FFT / length;
            let mut start = 0usize;
            while start < NEMO_N_FFT {
                for offset in 0..half {
                    let twiddle_index = offset * twiddle_step;
                    let wr = cos_table[twiddle_index];
                    let wi = sin_table[twiddle_index];
                    let even = start + offset;
                    let odd = even + half;
                    let odd_real = real[odd];
                    let odd_imag = imag[odd];
                    let product_real = odd_real * wr - odd_imag * wi;
                    let product_imag = odd_real * wi + odd_imag * wr;
                    real[odd] = real[even] - product_real;
                    imag[odd] = imag[even] - product_imag;
                    real[even] += product_real;
                    imag[even] += product_imag;
                }
                start += length;
            }
            length *= 2;
        }
    }

    /// Pure-Rust equivalent of `nemo128.onnx` / onnx-asr NeMo feature extraction:
    /// pre-emphasis 0.97, reflect padding by 256 samples, 512-point STFT with
    /// hop 160 and a padded symmetric 400-sample Hann window, log-mel with guard
    /// 2^-24, and per-mel mean/variance normalization over valid frames.
    /// Returns `(features[128 * frames], frames, features_len)`.
    fn nemo_log_mel_features(waveforms: &[f32]) -> (Vec<f32>, usize, usize) {
        let sample_count = waveforms.len();
        if sample_count < MIN_FEATURE_SAMPLES || sample_count < NEMO_REFLECT_PAD + 1 {
            return (Vec::new(), 0, 0);
        }

        let mut emphasized = vec![0f32; sample_count];
        emphasized[0] = waveforms[0];
        for index in 1..sample_count {
            emphasized[index] = waveforms[index] - NEMO_PREEMPHASIS * waveforms[index - 1];
        }
        let mut padded = vec![0f32; sample_count + 2 * NEMO_REFLECT_PAD];
        for index in 0..NEMO_REFLECT_PAD {
            padded[index] = emphasized[NEMO_REFLECT_PAD - index];
        }
        padded[NEMO_REFLECT_PAD..NEMO_REFLECT_PAD + sample_count].copy_from_slice(&emphasized);
        for index in 0..NEMO_REFLECT_PAD {
            padded[NEMO_REFLECT_PAD + sample_count + index] =
                emphasized[sample_count - 2 - index];
        }

        let mut window = [0f64; NEMO_N_FFT];
        for index in 0..NEMO_WIN_LENGTH {
            let angle = std::f64::consts::TAU * index as f64 / (NEMO_WIN_LENGTH - 1) as f64;
            window[NEMO_WINDOW_PAD + index] = 0.5 - 0.5 * angle.cos();
        }

        let bits = NEMO_N_FFT.trailing_zeros() as usize;
        let mut bit_reverse = [0usize; NEMO_N_FFT];
        for (index, slot) in bit_reverse.iter_mut().enumerate() {
            *slot = bit_reverse_bits(index, bits);
        }
        let mut cos_table = [0f64; NEMO_N_FFT / 2];
        let mut sin_table = [0f64; NEMO_N_FFT / 2];
        for (index, (cos_slot, sin_slot)) in cos_table
            .iter_mut()
            .zip(sin_table.iter_mut())
            .enumerate()
        {
            let angle = std::f64::consts::TAU * index as f64 / NEMO_N_FFT as f64;
            *cos_slot = angle.cos();
            *sin_slot = -angle.sin();
        }

        let frames = sample_count / NEMO_HOP_LENGTH + 1;
        let features_len = frames;
        let filters = nemo_mel_filterbank();
        let mut log_mel = vec![0f32; NEMO_FEATURES * frames];
        let mut real = [0f64; NEMO_N_FFT];
        let mut imag = [0f64; NEMO_N_FFT];
        let mut spectrum = [0f32; NEMO_MEL_FREQS];
        for frame in 0..frames {
            let offset = frame * NEMO_HOP_LENGTH;
            for index in 0..NEMO_N_FFT {
                real[index] = f64::from(padded[offset + index]) * window[index];
                imag[index] = 0.0;
            }
            fft_in_place(&mut real, &mut imag, &bit_reverse, &cos_table, &sin_table);
            for (bin, slot) in spectrum.iter_mut().enumerate() {
                *slot = (real[bin] * real[bin] + imag[bin] * imag[bin]) as f32;
            }
            for mel in 0..NEMO_FEATURES {
                let mut sum = 0f32;
                for bin in 0..NEMO_MEL_FREQS {
                    sum += spectrum[bin] * filters[bin * NEMO_FEATURES + mel];
                }
                log_mel[mel * frames + frame] = (sum + NEMO_LOG_ZERO_GUARD).ln();
            }
        }

        let mut features = vec![0f32; NEMO_FEATURES * frames];
        let divisor = features_len as f32;
        let variance_denominator = features_len.saturating_sub(1).max(1) as f32;
        for mel in 0..NEMO_FEATURES {
            let row = &log_mel[mel * frames..(mel + 1) * frames];
            let valid = &row[..features_len];
            let mut sum = 0f32;
            for &value in valid {
                sum += value;
            }
            let mean = sum / divisor;
            let mut squared = 0f32;
            for &value in valid {
                let difference = value - mean;
                squared += difference * difference;
            }
            let variance = squared / variance_denominator;
            let denominator = variance.sqrt() + NEMO_NORMALIZATION_EPSILON;
            let out_row = mel * frames;
            for (frame, &value) in valid.iter().enumerate() {
                features[out_row + frame] = (value - mean) / denominator;
            }
        }
        (features, frames, features_len)
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn vocab_parses_sentencepiece_markers_and_decodes_tokens() {
            let text = "<unk> 0\n\u{2581}t 1\nin 2\n<blk> 3\n";
            let vocab = parse_vocab(text).unwrap();
            assert_eq!(vocab.tokens.len(), 4);
            assert_eq!(vocab.tokens[0], "<unk>");
            assert_eq!(vocab.tokens[1], " t");
            assert_eq!(vocab.tokens[2], "in");
            assert_eq!(vocab.tokens[3], "<blk>");
            assert_eq!(vocab.blank_id, 3);
            assert_eq!(decode_parakeet_tokens(&vocab, &[1, 2, 1]), "tin t");
            assert_eq!(decode_parakeet_tokens(&vocab, &[2, 1]), "in t");
            assert_eq!(decode_parakeet_tokens(&vocab, &[]), "");

            assert!(parse_vocab("").is_err());
            assert!(parse_vocab("<unk> 0\n\u{2581}t 1\n").is_err());
            assert!(parse_vocab("<unk> 0\n\u{2581}t 1\n<blk> 1\n").is_err());
            assert!(parse_vocab("<unk> 0\n\u{2581}t 2\n<blk> 3\n").is_err());
            assert!(parse_vocab("<unk>\n<blk> 1\n").is_err());
            assert!(parse_vocab("<unk> x\n<blk> 1\n").is_err());
        }

        #[test]
        fn config_defaults_validate_and_reject_mismatches() {
            let json = r#"{"model_type":"nemo-conformer-tdt","max_audio_samples":6399999,"features_size":128,"subsampling_factor":8}"#;
            let config: ParakeetConfig = serde_json::from_str(json).unwrap();
            let config = validate_config(config).unwrap();
            assert_eq!(config.features_size, 128);
            assert_eq!(config.max_audio_samples, 6_399_999);
            assert_eq!(config.max_tokens_per_step, DEFAULT_MAX_TOKENS_PER_STEP);

            let defaults: ParakeetConfig = serde_json::from_str("{}").unwrap();
            assert_eq!(
                validate_config(defaults).unwrap().max_audio_samples,
                DEFAULT_MAX_AUDIO_SAMPLES
            );

            let wrong_features: ParakeetConfig =
                serde_json::from_str(r#"{"features_size":80}"#).unwrap();
            assert!(matches!(
                validate_config(wrong_features),
                Err(AiError::Config(_))
            ));
            let wrong_type: ParakeetConfig =
                serde_json::from_str(r#"{"model_type":"other"}"#).unwrap();
            assert!(matches!(
                validate_config(wrong_type),
                Err(AiError::Config(_))
            ));
            let zero_step: ParakeetConfig =
                serde_json::from_str(r#"{"max_tokens_per_step":0}"#).unwrap();
            assert!(matches!(
                validate_config(zero_step),
                Err(AiError::Config(_))
            ));
        }

        #[test]
        fn nemo_filterbank_is_finite_nonnegative_and_deterministic() {
            let filters = nemo_mel_filterbank();
            assert_eq!(filters.len(), NEMO_MEL_FREQS * NEMO_FEATURES);
            assert_eq!(filters, nemo_mel_filterbank());
            assert!(filters.iter().all(|weight| weight.is_finite() && *weight >= 0.0));
            for mel in 0..NEMO_FEATURES {
                assert!(
                    (0..NEMO_MEL_FREQS).any(|bin| filters[bin * NEMO_FEATURES + mel] > 0.0),
                    "mel bin {mel} has no positive weight"
                );
            }
        }

        #[test]
        fn nemo_features_handle_silence_and_short_signals() {
            let silence = vec![0f32; MIN_FEATURE_SAMPLES];
            let (features, frames, features_len) = nemo_log_mel_features(&silence);
            assert_eq!(frames, MIN_FEATURE_SAMPLES / NEMO_HOP_LENGTH + 1);
            assert_eq!(features_len, frames);
            assert_eq!(features.len(), NEMO_FEATURES * frames);
            assert!(features.iter().all(|value| value.is_finite()));
            assert!(features.iter().all(|value| value.abs() < 1e-3));

            let signal: Vec<f32> = (0..1000)
                .map(|index| (index as f32 * 0.1).sin() * 0.5)
                .collect();
            let (first, frames, features_len) = nemo_log_mel_features(&signal);
            let (second, _, _) = nemo_log_mel_features(&signal);
            assert_eq!(frames, 1000 / NEMO_HOP_LENGTH + 1);
            assert_eq!(features_len, frames);
            assert_eq!(first.len(), NEMO_FEATURES * frames);
            assert_eq!(first, second);
            assert!(first.iter().all(|value| value.is_finite()));
            assert!(first.iter().any(|value| value.abs() > 0.1));

            let (short, short_frames, short_len) = nemo_log_mel_features(&[0.1; 10]);
            assert!(short.is_empty());
            assert_eq!(short_frames, 0);
            assert_eq!(short_len, 0);
        }

        fn step(
            vocab_size: usize,
            token: usize,
            duration_bins: usize,
            duration: usize,
            next_state: usize,
        ) -> (Vec<f32>, Vec<f32>, usize) {
            let mut token_logits = vec![0f32; vocab_size];
            token_logits[token] = 5.0;
            let mut duration_logits = vec![0f32; duration_bins];
            duration_logits[duration] = 5.0;
            (token_logits, duration_logits, next_state)
        }

        #[test]
        fn tdt_decision_follows_greedy_rules() {
            let blank_zero = tdt_decision(&[0.0, 5.0], &[1.0, 0.0], 1, 0, 2);
            assert!(!blank_zero.emit);
            assert_eq!(blank_zero.token, 1);
            assert_eq!(blank_zero.duration, 0);
            assert_eq!(blank_zero.advance, 1);
            assert_eq!(blank_zero.next_emitted, 0);

            let emit_zero = tdt_decision(&[5.0, 0.0], &[1.0, 0.0, 0.0], 1, 0, 2);
            assert!(emit_zero.emit);
            assert_eq!(emit_zero.advance, 0);
            assert_eq!(emit_zero.next_emitted, 1);

            let emit_at_cap = tdt_decision(&[5.0, 0.0], &[1.0, 0.0], 1, 1, 2);
            assert!(emit_at_cap.emit);
            assert_eq!(emit_at_cap.advance, 1);
            assert_eq!(emit_at_cap.next_emitted, 0);

            let emit_with_duration = tdt_decision(&[5.0, 0.0], &[0.0, 0.0, 3.0, 0.0, 0.0], 1, 1, 2);
            assert!(emit_with_duration.emit);
            assert_eq!(emit_with_duration.duration, 2);
            assert_eq!(emit_with_duration.advance, 2);
            assert_eq!(emit_with_duration.next_emitted, 0);

            let blank_with_duration = tdt_decision(&[0.0, 5.0], &[0.0, 0.0, 0.0, 4.0, 0.0], 1, 1, 2);
            assert!(!blank_with_duration.emit);
            assert_eq!(blank_with_duration.advance, 3);
            assert_eq!(blank_with_duration.next_emitted, 0);

            let nan_ties = tdt_decision(&[f32::NAN, 1.0, 1.0], &[f32::NAN, 0.0], 99, 0, 5);
            assert!(nan_ties.emit);
            assert_eq!(nan_ties.token, 1);
            assert_eq!(nan_ties.duration, 1);
            assert_eq!(nan_ties.advance, 1);
        }

        #[test]
        fn tdt_greedy_loop_tracks_state_time_and_tokens() {
            let mut calls: Vec<(usize, Option<usize>, usize)> = Vec::new();
            let tokens = tdt_greedy_decode(
                0usize,
                4,
                3,
                2,
                10,
                |t, last, state| {
                    calls.push((t, last, *state));
                    match (t, *state) {
                        (0, 0) => Ok(step(4, 1, 5, 0, *state + 1)),
                        (0, 1) => Ok(step(4, 2, 5, 0, *state + 1)),
                        (1, 2) => Ok(step(4, 3, 5, 1, *state + 1)),
                        (2, 2) => Ok(step(4, 0, 5, 2, *state + 1)),
                        other => Err(AiError::Protocol(format!(
                            "unexpected decoder call {other:?}"
                        ))),
                    }
                },
            )
            .unwrap();
            assert_eq!(tokens, vec![1, 2, 0]);
            assert_eq!(
                calls,
                vec![
                    (0, None, 0),
                    (0, Some(1), 1),
                    (1, Some(2), 2),
                    (2, Some(2), 2),
                ]
            );

            let capped = tdt_greedy_decode(0usize, 1, 1, 2, 1, |_t, _last, state| {
                Ok(step(2, 0, 5, 0, *state + 1))
            });
            assert!(matches!(capped, Err(AiError::Protocol(_))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::decode_audio_16k;
    use crate::AiError;
    use crate::local::encode_mono_wav_f32;

    #[test]
    fn empty_or_invalid_wav_inputs_are_rejected() {
        assert!(matches!(decode_audio_16k(&[]), Err(AiError::Protocol(_))));
        assert!(matches!(
            decode_audio_16k(b"not a wav file"),
            Err(AiError::Protocol(_))
        ));
        let zero_frame_wav: Vec<u8> = {
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"RIFF");
            bytes.extend_from_slice(&36u32.to_le_bytes());
            bytes.extend_from_slice(b"WAVEfmt ");
            bytes.extend_from_slice(&16u32.to_le_bytes());
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&16_000u32.to_le_bytes());
            bytes.extend_from_slice(&32_000u32.to_le_bytes());
            bytes.extend_from_slice(&2u16.to_le_bytes());
            bytes.extend_from_slice(&16u16.to_le_bytes());
            bytes.extend_from_slice(b"data");
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes
        };
        assert!(matches!(
            decode_audio_16k(&zero_frame_wav),
            Err(AiError::Protocol(_))
        ));
    }

    #[test]
    fn wav_input_is_resampled_to_16khz() {
        let samples = vec![0.0f32, 0.25, -0.25, 0.5, -0.5, 0.1, -0.1, 0.0];
        let wav = encode_mono_wav_f32(&samples, 8_000).unwrap();
        let audio = decode_audio_16k(&wav).unwrap();
        assert_eq!(audio.len(), 16);
        assert!(audio.iter().all(|sample| sample.is_finite()));

        let wav16 = encode_mono_wav_f32(&samples, 16_000).unwrap();
        let audio16 = decode_audio_16k(&wav16).unwrap();
        assert_eq!(audio16.len(), samples.len());
    }
}
