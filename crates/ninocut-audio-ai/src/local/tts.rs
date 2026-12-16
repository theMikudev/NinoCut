//! Bundled TTS adapters (Kokoro ONNX, Kitten TTS ONNX).

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::Path;

use misaki_rs::{G2P, Language};
use serde::Deserialize;
use tract_onnx::prelude::*;
use tract_onnx::tract_core::framework::Framework;

use crate::AiError;
use crate::http::TtsRequest;
use crate::local::VerifiedModel;
use crate::models::safe_relative;

const SAMPLE_RATE: u32 = 24_000;
const MAX_TEXT_BYTES: usize = 64 * 1024;

const KOKORO_MODEL_FILE: &str = "onnx/model.onnx";
const KOKORO_VOICE_FILE: &str = "voices/af.bin";
const KOKORO_CONFIG_FILE: &str = "config.json";
const KOKORO_STYLE_DIM: usize = 256;
const KOKORO_STYLE_ROW_BYTES: usize = KOKORO_STYLE_DIM * 4;
const KOKORO_MAX_TOKENS: usize = 510;
const KOKORO_MAX_VOICE_BYTES: usize = 64 * 1024 * 1024;
const KOKORO_SILENCE_SAMPLES: usize = 1_200;

const KITTEN_CONFIG_FILE: &str = "config.json";
const KITTEN_MAX_NPZ_BYTES: usize = 512 * 1024 * 1024;
const KITTEN_MAX_DECOMPRESSED_BYTES: usize = 512 * 1024 * 1024;
const KITTEN_MAX_ENTRIES: usize = 64;
const KITTEN_MAX_NPY_HEADER_BYTES: usize = 64 * 1024;
const KITTEN_MAX_CHUNK_CHARS: usize = 400;
const KITTEN_TRIM_SAMPLES: usize = 5_000;

const KITTEN_VOICE_ALIASES: &[(&str, &str)] = &[
    ("Bella", "expr-voice-2-f"),
    ("Jasper", "expr-voice-2-m"),
    ("Luna", "expr-voice-3-f"),
    ("Bruno", "expr-voice-3-m"),
    ("Rosie", "expr-voice-4-f"),
    ("Hugo", "expr-voice-4-m"),
    ("Kiki", "expr-voice-5-f"),
    ("Leo", "expr-voice-5-m"),
];

const KITTEN_INTERNAL_VOICES: &[&str] = &[
    "expr-voice-2-f",
    "expr-voice-2-m",
    "expr-voice-3-f",
    "expr-voice-3-m",
    "expr-voice-4-f",
    "expr-voice-4-m",
    "expr-voice-5-f",
    "expr-voice-5-m",
];

pub(crate) fn synthesize(
    model: &VerifiedModel,
    request: &TtsRequest<'_>,
) -> Result<Vec<u8>, AiError> {
    if request.text.trim().is_empty() {
        return Err(AiError::Config("TTS text must not be empty".to_string()));
    }
    if request.text.len() > MAX_TEXT_BYTES {
        return Err(AiError::Config(format!(
            "TTS text exceeds the {MAX_TEXT_BYTES} byte limit"
        )));
    }
    match model.runtime.as_str() {
        "kokoro-onnx" => synthesize_kokoro(model, request),
        "kitten-onnx" => synthesize_kitten(model, request),
        other => Err(AiError::Unsupported(format!(
            "bundled TTS runtime '{other}' is not supported"
        ))),
    }
}

// ---------------------------------------------------------------------------
// Shared ONNX helper
// ---------------------------------------------------------------------------

enum OnnxData {
    I64(Vec<i64>),
    F32(Vec<f32>),
}

pub(super) struct OnnxInput {
    name: &'static str,
    shape: Vec<usize>,
    data: OnnxData,
}

impl OnnxInput {
    pub(super) fn i64(name: &'static str, shape: Vec<usize>, data: Vec<i64>) -> Self {
        Self {
            name,
            shape,
            data: OnnxData::I64(data),
        }
    }

    pub(super) fn f32(name: &'static str, shape: Vec<usize>, data: Vec<f32>) -> Self {
        Self {
            name,
            shape,
            data: OnnxData::F32(data),
        }
    }

    fn len(&self) -> usize {
        match &self.data {
            OnnxData::I64(data) => data.len(),
            OnnxData::F32(data) => data.len(),
        }
    }
}

fn protocol_error(context: &str, error: impl std::fmt::Debug) -> AiError {
    AiError::Protocol(format!("{context}: {error:?}"))
}

fn run_kokoro_onnx(model_path: &Path, inputs: &[OnnxInput]) -> Result<Vec<f32>, AiError> {
    let proto = {
        let bytes = std::fs::read(model_path).map_err(|error| {
            AiError::Io(format!(
                "read Kokoro ONNX model {}: {error}",
                model_path.display()
            ))
        })?;
        let mut cursor = std::io::Cursor::new(bytes.as_slice());
        tract_onnx::onnx()
            .proto_model_for_read(&mut cursor)
            .map_err(|error| {
                protocol_error(
                    &format!("load ONNX model {}", model_path.display()),
                    error,
                )
            })?
    };
    let mut proto = proto;
    crate::local::kokoro_onnx::patch_kokoro_model(&mut proto)?;
    let model = tract_onnx::onnx()
        .model_for_proto_model(&proto)
        .map_err(|error| protocol_error("translate patched Kokoro ONNX model", error))?;
    run_onnx_model(model, inputs)
}

fn run_kitten_onnx(model_path: &Path, inputs: &[OnnxInput]) -> Result<Vec<f32>, AiError> {
    let bytes = std::fs::read(model_path).map_err(|error| {
        AiError::Io(format!(
            "read Kitten ONNX model {}: {error}",
            model_path.display()
        ))
    })?;
    let mut cursor = std::io::Cursor::new(bytes.as_slice());
    let mut proto = tract_onnx::onnx()
        .proto_model_for_read(&mut cursor)
        .map_err(|error| {
            protocol_error(
                &format!("load ONNX model {}", model_path.display()),
                error,
            )
        })?;
    crate::local::kitten_onnx::patch_kitten_model(&mut proto)?;
    let model = tract_onnx::onnx()
        .model_for_proto_model(&proto)
        .map_err(|error| protocol_error("translate patched Kitten ONNX model", error))?;
    run_onnx_model(model, inputs)
}

pub(super) fn run_onnx_model(
    mut model: InferenceModel,
    inputs: &[OnnxInput],
) -> Result<Vec<f32>, AiError> {
    let outlets = model
        .input_outlets()
        .map_err(|error| protocol_error("inspect ONNX model inputs", error))?
        .to_vec();
    if outlets.len() != inputs.len() {
        return Err(AiError::Protocol(format!(
            "ONNX model expects {} inputs, got {}",
            outlets.len(),
            inputs.len()
        )));
    }

    let mut ordered: Vec<&OnnxInput> = Vec::with_capacity(inputs.len());
    let mut used = vec![false; inputs.len()];
    for outlet in &outlets {
        let node_name = model.node(outlet.node).name.clone();
        let input_index = inputs
            .iter()
            .enumerate()
            .position(|(candidate, input)| !used[candidate] && input.name == node_name)
            .ok_or_else(|| {
                AiError::Protocol(format!(
                    "ONNX model input '{node_name}' does not match the expected inputs"
                ))
            })?;
        used[input_index] = true;
        let input = &inputs[input_index];
        let shape_len = input
            .shape
            .iter()
            .try_fold(1usize, |acc, dim| acc.checked_mul(*dim))
            .ok_or_else(|| {
                AiError::Protocol(format!("ONNX input '{}' shape overflows", input.name))
            })?;
        if shape_len != input.len() {
            return Err(AiError::Protocol(format!(
                "ONNX input '{}' shape has {shape_len} elements, got {}",
                input.name,
                input.len()
            )));
        }
        ordered.push(input);
    }

    tract_onnx::Onnx::determinize(&mut model)
        .map_err(|error| protocol_error("make ONNX model deterministic", error))?;
    let plan = model
        .into_optimized()
        .and_then(|typed| typed.into_runnable())
        .map_err(|error| protocol_error("optimize ONNX model", error))?;

    let mut values: TVec<TValue> = TVec::new();
    for input in ordered {
        let tensor = match &input.data {
            OnnxData::I64(data) => Tensor::from_shape(&input.shape, data),
            OnnxData::F32(data) => Tensor::from_shape(&input.shape, data),
        }
        .map_err(|error| protocol_error(&format!("build ONNX input '{}'", input.name), error))?;
        values.push(tensor.into_tvalue());
    }

    let outputs = plan
        .run(values)
        .map_err(|error| protocol_error("run ONNX inference", error))?;
    let output = outputs
        .first()
        .ok_or_else(|| AiError::Protocol("ONNX model returned no output tensors".to_string()))?;
    if output.datum_type() != DatumType::F32 {
        return Err(AiError::Protocol(format!(
            "ONNX model output has type {:?}, expected F32",
            output.datum_type()
        )));
    }
    let view = output
        .to_array_view::<f32>()
        .map_err(|error| protocol_error("read ONNX F32 output", error))?;
    Ok(view.iter().copied().collect())
}

// ---------------------------------------------------------------------------
// Shared text helpers
// ---------------------------------------------------------------------------

fn split_sentences(text: &str) -> Vec<String> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut segments = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < chars.len() {
        let (_, ch) = chars[index];
        if matches!(ch, '.' | '!' | '?') {
            let mut end_index = index;
            while end_index + 1 < chars.len()
                && matches!(chars[end_index + 1].1, '.' | '!' | '?')
            {
                end_index += 1;
            }
            let at_boundary =
                end_index + 1 >= chars.len() || chars[end_index + 1].1.is_whitespace();
            if at_boundary {
                let end = if end_index + 1 < chars.len() {
                    chars[end_index + 1].0
                } else {
                    text.len()
                };
                if let Some(segment) = text.get(start..end) {
                    let segment = segment.trim();
                    if !segment.is_empty() {
                        segments.push(segment.to_string());
                    }
                }
                start = end;
            }
            index = end_index + 1;
            continue;
        }
        index += 1;
    }
    if start < text.len() {
        if let Some(segment) = text.get(start..) {
            let segment = segment.trim();
            if !segment.is_empty() {
                segments.push(segment.to_string());
            }
        }
    }
    segments
}

// ---------------------------------------------------------------------------
// Kokoro ONNX
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct KokoroConfig {
    vocab: BTreeMap<String, i64>,
}

fn resolve_kokoro_voice(requested: Option<&str>) -> Result<&'static str, AiError> {
    let name = requested.map(str::trim).unwrap_or("");
    if name.is_empty()
        || name.eq_ignore_ascii_case("af")
        || name.eq_ignore_ascii_case("af_heart")
    {
        Ok(KOKORO_VOICE_FILE)
    } else {
        Err(AiError::Unsupported(format!(
            "Kokoro voice '{name}' is not bundled; the installed preset only ships the default voice (af or af_heart)"
        )))
    }
}

fn kokoro_vocab(config: &KokoroConfig) -> Result<HashMap<char, i64>, AiError> {
    let mut vocab = HashMap::new();
    for (symbol, &id) in &config.vocab {
        let mut chars = symbol.chars();
        let Some(ch) = chars.next() else {
            return Err(AiError::Protocol(
                "Kokoro config vocab contains an empty key".to_string(),
            ));
        };
        if chars.next().is_some() {
            return Err(AiError::Protocol(format!(
                "Kokoro config vocab key '{symbol}' is not a single character"
            )));
        }
        if !(0..=1_000_000).contains(&id) {
            return Err(AiError::Protocol(format!(
                "Kokoro config vocab id {id} for '{symbol}' is out of range"
            )));
        }
        vocab.insert(ch, id);
    }
    if vocab.is_empty() {
        return Err(AiError::Protocol(
            "Kokoro config vocab is empty".to_string(),
        ));
    }
    Ok(vocab)
}

fn parse_kokoro_voice(bytes: &[u8]) -> Result<Vec<f32>, AiError> {
    if bytes.is_empty() || bytes.len() % KOKORO_STYLE_ROW_BYTES != 0 {
        return Err(AiError::Protocol(format!(
            "Kokoro voice file size {} is not a positive multiple of {} bytes",
            bytes.len(),
            KOKORO_STYLE_ROW_BYTES
        )));
    }
    let mut values = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.chunks_exact(4) {
        let raw: [u8; 4] = chunk
            .try_into()
            .map_err(|_| AiError::Protocol("Kokoro voice float size mismatch".to_string()))?;
        let value = f32::from_le_bytes(raw);
        if !value.is_finite() {
            return Err(AiError::Protocol(
                "Kokoro voice file contains a non-finite value".to_string(),
            ));
        }
        values.push(value);
    }
    Ok(values)
}

fn kokoro_style_row(voice: &[f32], token_count: usize) -> Result<Vec<f32>, AiError> {
    let rows = voice.len() / KOKORO_STYLE_DIM;
    if rows == 0 {
        return Err(AiError::Protocol(
            "Kokoro voice file has no style rows".to_string(),
        ));
    }
    let index = token_count.min(rows - 1);
    let start = index
        .checked_mul(KOKORO_STYLE_DIM)
        .ok_or_else(|| AiError::Protocol("Kokoro style row offset overflow".to_string()))?;
    let end = start
        .checked_add(KOKORO_STYLE_DIM)
        .ok_or_else(|| AiError::Protocol("Kokoro style row offset overflow".to_string()))?;
    let row = voice
        .get(start..end)
        .ok_or_else(|| AiError::Protocol("Kokoro style row is out of range".to_string()))?;
    Ok(row.to_vec())
}

fn kokoro_phoneme_tokens(
    g2p: &G2P,
    vocab: &HashMap<char, i64>,
    text: &str,
) -> Result<Vec<i64>, AiError> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let (phonemes, _tokens) = g2p
        .g2p(text)
        .map_err(|error| AiError::Protocol(format!("Kokoro G2P failed: {error}")))?;
    Ok(phonemes
        .chars()
        .filter_map(|ch| vocab.get(&ch).copied())
        .collect())
}

fn kokoro_chunks(
    g2p: &G2P,
    vocab: &HashMap<char, i64>,
    text: &str,
) -> Result<Vec<Vec<i64>>, AiError> {
    let mut chunks: Vec<Vec<i64>> = Vec::new();
    for sentence in split_sentences(text) {
        let tokens = kokoro_phoneme_tokens(g2p, vocab, &sentence)?;
        if tokens.is_empty() {
            continue;
        }
        if tokens.len() <= KOKORO_MAX_TOKENS {
            chunks.push(tokens);
            continue;
        }

        let space_id = vocab.get(&' ').copied();
        let mut current: Vec<i64> = Vec::new();
        for word in sentence.split_whitespace() {
            let word_tokens = kokoro_phoneme_tokens(g2p, vocab, word)?;
            if word_tokens.is_empty() {
                continue;
            }
            if word_tokens.len() > KOKORO_MAX_TOKENS {
                if !current.is_empty() {
                    chunks.push(std::mem::take(&mut current));
                }
                for slice in word_tokens.chunks(KOKORO_MAX_TOKENS) {
                    if !slice.is_empty() {
                        chunks.push(slice.to_vec());
                    }
                }
                continue;
            }
            let separator = if current.is_empty() {
                0
            } else if space_id.is_some() {
                1
            } else {
                0
            };
            if !current.is_empty()
                && current.len() + separator + word_tokens.len() > KOKORO_MAX_TOKENS
            {
                chunks.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                if let Some(id) = space_id {
                    current.push(id);
                }
            }
            current.extend_from_slice(&word_tokens);
        }
        if !current.is_empty() {
            chunks.push(current);
        }
    }
    if chunks.is_empty() {
        return Err(AiError::Protocol(
            "Kokoro G2P produced no phoneme tokens for the input text".to_string(),
        ));
    }
    Ok(chunks)
}

fn read_bounded_file(path: &Path, max_bytes: usize, label: &str) -> Result<Vec<u8>, AiError> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| AiError::Io(format!("inspect {label} {}: {error}", path.display())))?;
    if !metadata.is_file() {
        return Err(AiError::Io(format!(
            "{label} {} is not a regular file",
            path.display()
        )));
    }
    if metadata.len() > max_bytes as u64 {
        return Err(AiError::Protocol(format!(
            "{label} exceeds the {} MiB limit",
            max_bytes / (1024 * 1024)
        )));
    }
    let bytes = std::fs::read(path)
        .map_err(|error| AiError::Io(format!("read {label} {}: {error}", path.display())))?;
    if bytes.len() > max_bytes {
        return Err(AiError::Protocol(format!(
            "{label} exceeds the {} MiB limit",
            max_bytes / (1024 * 1024)
        )));
    }
    Ok(bytes)
}

fn synthesize_kokoro(
    model: &VerifiedModel,
    request: &TtsRequest<'_>,
) -> Result<Vec<u8>, AiError> {
    let voice_file = resolve_kokoro_voice(request.voice)?;

    let config_bytes = model.read(KOKORO_CONFIG_FILE)?;
    let config: KokoroConfig = serde_json::from_slice(&config_bytes)
        .map_err(|error| AiError::Protocol(format!("invalid Kokoro config.json: {error}")))?;
    let vocab = kokoro_vocab(&config)?;

    let voice_path = model.path(voice_file)?;
    let voice_bytes = read_bounded_file(&voice_path, KOKORO_MAX_VOICE_BYTES, "Kokoro voice file")?;
    let voice = parse_kokoro_voice(&voice_bytes)?;

    let model_path = model.path(KOKORO_MODEL_FILE)?;

    let g2p = G2P::new(Language::EnglishUS);
    let chunks = kokoro_chunks(&g2p, &vocab, request.text)?;

    let mut samples: Vec<f32> = Vec::new();
    for (chunk_index, tokens) in chunks.iter().enumerate() {
        let style = kokoro_style_row(&voice, tokens.len())?;
        let mut padded = Vec::with_capacity(tokens.len() + 2);
        padded.push(0i64);
        padded.extend_from_slice(tokens);
        padded.push(0i64);

        let inputs = [
            OnnxInput::i64("input_ids", vec![1, padded.len()], padded),
            OnnxInput::f32("style", vec![1, KOKORO_STYLE_DIM], style),
            OnnxInput::f32("speed", vec![1], vec![1.0f32]),
        ];
        let audio = run_kokoro_onnx(&model_path, &inputs)?;
        if audio.is_empty() {
            return Err(AiError::Protocol(
                "Kokoro ONNX model produced no audio samples".to_string(),
            ));
        }
        if chunk_index > 0 {
            samples.extend(std::iter::repeat_n(0.0f32, KOKORO_SILENCE_SAMPLES));
        }
        samples.extend_from_slice(&audio);
    }
    if samples.is_empty() {
        return Err(AiError::Protocol(
            "Kokoro ONNX model produced no audio samples".to_string(),
        ));
    }
    crate::local::encode_mono_wav_f32(&samples, SAMPLE_RATE)
}

// ---------------------------------------------------------------------------
// Kitten TTS ONNX
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct KittenConfig {
    #[serde(rename = "type")]
    model_type: String,
    model_file: String,
    voices: String,
    #[serde(default)]
    speed_priors: BTreeMap<String, f32>,
    #[serde(default)]
    voice_aliases: BTreeMap<String, String>,
}

struct VoiceMatrix {
    rows: usize,
    cols: usize,
    data: Vec<f32>,
}

impl VoiceMatrix {
    fn row(&self, index: usize) -> Result<&[f32], AiError> {
        let start = index
            .checked_mul(self.cols)
            .ok_or_else(|| AiError::Protocol("Kitten voice row offset overflow".to_string()))?;
        let end = start
            .checked_add(self.cols)
            .ok_or_else(|| AiError::Protocol("Kitten voice row offset overflow".to_string()))?;
        self.data
            .get(start..end)
            .ok_or_else(|| AiError::Protocol("Kitten voice row is out of range".to_string()))
    }
}

fn kitten_symbol_table() -> Vec<char> {
    let pad = "$";
    let punctuation = ";:,.!?¡¿—…\"«»\"\" ";
    let letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let letters_ipa = "ɑɐɒæɓʙβɔɕçɗɖðʤəɘɚɛɜɝɞɟʄɡɠɢʛɦɧħɥʜɨɪʝɭɬɫɮʟɱɯɰŋɳɲɴøɵɸθœɶʘɹɺɾɻʀʁɽʂʃʈʧʉʊʋⱱʌɣɤʍχʎʏʑʐʒʔʡʕʢǀǁǂǃˈˌːˑʼʴʰʱʲʷˠˤ˞↓↑→↗↘'̩'ᵻ";

    let mut symbols = Vec::new();
    for ch in pad.chars() {
        symbols.push(ch);
    }
    for ch in punctuation.chars() {
        symbols.push(ch);
    }
    for ch in letters.chars() {
        symbols.push(ch);
    }
    for ch in letters_ipa.chars() {
        symbols.push(ch);
    }
    symbols
}

fn kitten_char_ids() -> HashMap<char, i64> {
    let mut map = HashMap::new();
    for (index, ch) in kitten_symbol_table().into_iter().enumerate() {
        map.entry(ch).or_insert(index as i64);
    }
    map
}

fn is_kitten_word_char(ch: char) -> bool {
    ch.is_alphanumeric()
        || ch == '_'
        || matches!(ch, '\u{0300}'..='\u{036F}')
}

fn kitten_tokenize_phonemes(phonemes: &str, char_ids: &HashMap<char, i64>) -> Vec<i64> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in phonemes.chars() {
        if is_kitten_word_char(ch) {
            current.push(ch);
        } else {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            if !ch.is_whitespace() {
                tokens.push(ch.to_string());
            }
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    let joined = tokens.join(" ");
    let mut ids = Vec::new();
    ids.push(0i64);
    for ch in joined.chars() {
        if let Some(&id) = char_ids.get(&ch) {
            ids.push(id);
        }
    }
    ids.push(10i64);
    ids.push(0i64);
    ids
}

fn resolve_kitten_voice<'a>(
    requested: Option<&str>,
    config_aliases: &BTreeMap<String, String>,
    voices: &'a BTreeMap<String, VoiceMatrix>,
) -> Result<(String, &'a VoiceMatrix), AiError> {
    let requested = requested.map(str::trim).unwrap_or("");
    let requested = if requested.is_empty() {
        "Bella"
    } else {
        requested
    };
    if requested.len() > 128 || requested.chars().any(char::is_control) {
        return Err(AiError::NotFound(
            "Kitten voice name is invalid or too long".to_string(),
        ));
    }
    let internal = if let Some(target) = config_aliases.get(requested) {
        target.clone()
    } else if let Some((_, internal)) = KITTEN_VOICE_ALIASES
        .iter()
        .find(|(friendly, _)| friendly.eq_ignore_ascii_case(requested))
    {
        (*internal).to_string()
    } else if KITTEN_INTERNAL_VOICES.contains(&requested) {
        requested.to_string()
    } else {
        let available: Vec<&str> = KITTEN_VOICE_ALIASES
            .iter()
            .map(|(friendly, _)| *friendly)
            .collect();
        return Err(AiError::NotFound(format!(
            "Kitten voice '{requested}' is not available; available voices: {}",
            available.join(", ")
        )));
    };
    let matrix = voices.get(&internal).ok_or_else(|| {
        AiError::Protocol(format!(
            "Kitten voice '{internal}' is missing from voices.npz"
        ))
    })?;
    Ok((internal, matrix))
}

fn validate_kitten_asset(
    model: &VerifiedModel,
    declared: &str,
    label: &str,
) -> Result<String, AiError> {
    let _ = safe_relative(declared).map_err(|error| {
        AiError::Protocol(format!(
            "Kitten config {label} '{declared}' is not a safe relative path: {error}"
        ))
    })?;
    if !model.manifest.files.iter().any(|file| file.path == declared) {
        return Err(AiError::Protocol(format!(
            "Kitten config {label} '{declared}' is not listed in the installed model manifest"
        )));
    }
    if !model.has_file(declared) {
        return Err(AiError::NotFound(format!(
            "Kitten model file '{declared}' is missing from the model directory"
        )));
    }
    Ok(declared.to_string())
}

fn npy_header_value<'a>(header: &'a str, key: &str) -> Option<&'a str> {
    for quote in ['\'', '"'] {
        let needle = format!("{quote}{key}{quote}");
        if let Some(found) = header.find(&needle) {
            let rest = header.get(found + needle.len()..)?;
            let rest = rest.trim_start();
            let rest = rest.strip_prefix(':')?;
            return Some(rest.trim_start());
        }
    }
    None
}

fn parse_npy_f32(data: &[u8]) -> Result<VoiceMatrix, AiError> {
    if data.len() < 10 || data.get(..6) != Some(b"\x93NUMPY".as_slice()) {
        return Err(AiError::Protocol(
            "NPY data has an invalid or truncated header".to_string(),
        ));
    }
    let major = data[6];
    if !(1..=3).contains(&major) {
        return Err(AiError::Protocol(format!(
            "unsupported NPY format version {}.{}",
            data[6], data[7]
        )));
    }
    let (header_len, header_start) = if major == 1 {
        let bytes: [u8; 2] = data
            .get(8..10)
            .and_then(|slice| slice.try_into().ok())
            .ok_or_else(|| AiError::Protocol("truncated NPY v1 header length".to_string()))?;
        (usize::from(u16::from_le_bytes(bytes)), 10usize)
    } else {
        let bytes: [u8; 4] = data
            .get(8..12)
            .and_then(|slice| slice.try_into().ok())
            .ok_or_else(|| AiError::Protocol("truncated NPY header length".to_string()))?;
        (u32::from_le_bytes(bytes) as usize, 12usize)
    };
    if header_len > KITTEN_MAX_NPY_HEADER_BYTES {
        return Err(AiError::Protocol(format!(
            "NPY header length {header_len} exceeds the limit"
        )));
    }
    let header_end = header_start
        .checked_add(header_len)
        .ok_or_else(|| AiError::Protocol("NPY header length overflows".to_string()))?;
    let header_bytes = data
        .get(header_start..header_end)
        .ok_or_else(|| AiError::Protocol("NPY header is truncated".to_string()))?;
    let header = std::str::from_utf8(header_bytes)
        .map_err(|error| AiError::Protocol(format!("NPY header is not UTF-8: {error}")))?;
    let header = header.trim();
    if !header.starts_with('{') || !header.ends_with('}') {
        return Err(AiError::Protocol(
            "NPY header is not a dictionary".to_string(),
        ));
    }

    let descr_rest = npy_header_value(header, "descr")
        .ok_or_else(|| AiError::Protocol("NPY header has no descr field".to_string()))?;
    let quote = descr_rest
        .chars()
        .next()
        .filter(|ch| *ch == '\'' || *ch == '"')
        .ok_or_else(|| AiError::Protocol("NPY descr field is not a string".to_string()))?;
    let descr_tail = &descr_rest[quote.len_utf8()..];
    let descr = descr_tail
        .split(quote)
        .next()
        .ok_or_else(|| AiError::Protocol("NPY descr field is not a string".to_string()))?;
    if descr != "<f4" && descr != "|f4" {
        return Err(AiError::Protocol(format!(
            "unsupported NPY descr '{descr}'; expected '<f4' or '|f4'"
        )));
    }

    let fortran_rest = npy_header_value(header, "fortran_order")
        .ok_or_else(|| AiError::Protocol("NPY header has no fortran_order field".to_string()))?;
    let fortran_token = fortran_rest
        .split(|ch: char| ch == ',' || ch == '}' || ch.is_whitespace())
        .next()
        .unwrap_or("");
    if fortran_token != "False" {
        return Err(AiError::Protocol(
            "NPY fortran_order must be False".to_string(),
        ));
    }

    let shape_rest = npy_header_value(header, "shape")
        .ok_or_else(|| AiError::Protocol("NPY header has no shape field".to_string()))?;
    let shape_inner = shape_rest
        .strip_prefix('(')
        .ok_or_else(|| AiError::Protocol("NPY shape is not a tuple".to_string()))?;
    let close = shape_inner
        .find(')')
        .ok_or_else(|| AiError::Protocol("NPY shape tuple is not closed".to_string()))?;
    let shape_inner = shape_inner.get(..close).unwrap_or("");
    let mut dims = Vec::new();
    for part in shape_inner.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let dim = part
            .parse::<usize>()
            .map_err(|error| AiError::Protocol(format!("invalid NPY shape dimension '{part}': {error}")))?;
        dims.push(dim);
    }
    if dims.len() != 2 {
        return Err(AiError::Protocol(format!(
            "NPY voice matrix must be two-dimensional, got {} dimensions",
            dims.len()
        )));
    }
    let (rows, cols) = (dims[0], dims[1]);
    if rows == 0 || cols == 0 {
        return Err(AiError::Protocol(
            "NPY voice matrix must have non-zero rows and columns".to_string(),
        ));
    }
    let element_count = rows
        .checked_mul(cols)
        .ok_or_else(|| AiError::Protocol("NPY shape size overflows".to_string()))?;
    let expected_bytes = element_count
        .checked_mul(4)
        .ok_or_else(|| AiError::Protocol("NPY data size overflows".to_string()))?;
    let data_end = header_end
        .checked_add(expected_bytes)
        .ok_or_else(|| AiError::Protocol("NPY data size overflows".to_string()))?;
    let raw_values = data
        .get(header_end..data_end)
        .ok_or_else(|| AiError::Protocol("NPY voice matrix data is truncated".to_string()))?;
    let mut values = Vec::with_capacity(element_count);
    for chunk in raw_values.chunks_exact(4) {
        let raw: [u8; 4] = chunk
            .try_into()
            .map_err(|_| AiError::Protocol("NPY float element size mismatch".to_string()))?;
        let value = f32::from_le_bytes(raw);
        if !value.is_finite() {
            return Err(AiError::Protocol(
                "NPY voice matrix contains a non-finite value".to_string(),
            ));
        }
        values.push(value);
    }
    Ok(VoiceMatrix {
        rows,
        cols,
        data: values,
    })
}

fn parse_voices_npz(bytes: &[u8]) -> Result<BTreeMap<String, VoiceMatrix>, AiError> {
    if bytes.len() > KITTEN_MAX_NPZ_BYTES {
        return Err(AiError::Protocol(format!(
            "voices NPZ exceeds the {} MiB limit",
            KITTEN_MAX_NPZ_BYTES / (1024 * 1024)
        )));
    }
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|error| AiError::Protocol(format!("invalid voices NPZ archive: {error}")))?;
    if archive.len() > KITTEN_MAX_ENTRIES {
        return Err(AiError::Protocol(format!(
            "voices NPZ has {} entries, above the {KITTEN_MAX_ENTRIES} entry limit",
            archive.len()
        )));
    }
    let mut voices = BTreeMap::new();
    let mut total_decompressed = 0usize;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| AiError::Protocol(format!("read voices NPZ entry {index}: {error}")))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        let Some(stem) = name.strip_suffix(".npy") else {
            continue;
        };
        if stem.is_empty()
            || stem.len() > 128
            || stem.contains('/')
            || stem.contains('\\')
            || stem.contains("..")
            || stem.chars().any(char::is_control)
        {
            return Err(AiError::Protocol(format!(
                "voices NPZ contains an unsafe entry name '{name}'"
            )));
        }
        let remaining = KITTEN_MAX_DECOMPRESSED_BYTES
            .checked_sub(total_decompressed)
            .ok_or_else(|| AiError::Protocol("voices NPZ exceeds the decompressed size limit".to_string()))?;
        let declared = entry.size();
        if declared > remaining as u64 {
            return Err(AiError::Protocol(
                "voices NPZ entry exceeds the decompressed size limit".to_string(),
            ));
        }
        let mut data = Vec::new();
        entry
            .take(remaining as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|error| AiError::Protocol(format!("decompress voices NPZ entry '{name}': {error}")))?;
        if data.len() > remaining {
            return Err(AiError::Protocol(
                "voices NPZ entry exceeds the decompressed size limit".to_string(),
            ));
        }
        total_decompressed = total_decompressed
            .checked_add(data.len())
            .ok_or_else(|| AiError::Protocol("voices NPZ decompressed size overflows".to_string()))?;
        let matrix = parse_npy_f32(&data).map_err(|error| match error {
            AiError::Protocol(message) => AiError::Protocol(format!("voice '{stem}': {message}")),
            other => other,
        })?;
        if voices.insert(stem.to_string(), matrix).is_some() {
            return Err(AiError::Protocol(format!(
                "voices NPZ contains duplicate voice '{stem}'"
            )));
        }
    }
    if voices.is_empty() {
        return Err(AiError::Protocol(
            "voices NPZ contains no .npy voice matrices".to_string(),
        ));
    }
    Ok(voices)
}

fn split_kitten_chunks(text: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    for sentence in split_sentences(text) {
        let char_count = sentence.chars().count();
        if char_count <= KITTEN_MAX_CHUNK_CHARS {
            if !sentence.is_empty() {
                chunks.push(sentence);
            }
            continue;
        }
        let mut current = String::new();
        let mut current_chars = 0usize;
        for word in sentence.split_whitespace() {
            let word_chars = word.chars().count();
            if word_chars > KITTEN_MAX_CHUNK_CHARS {
                if !current.is_empty() {
                    chunks.push(std::mem::take(&mut current));
                    current_chars = 0;
                }
                let mut piece = String::new();
                let mut piece_chars = 0usize;
                for ch in word.chars() {
                    piece.push(ch);
                    piece_chars += 1;
                    if piece_chars == KITTEN_MAX_CHUNK_CHARS {
                        chunks.push(std::mem::take(&mut piece));
                        piece_chars = 0;
                    }
                }
                if !piece.is_empty() {
                    chunks.push(piece);
                }
                continue;
            }
            let separator = if current.is_empty() { 0 } else { 1 };
            if current_chars + separator + word_chars <= KITTEN_MAX_CHUNK_CHARS {
                if separator == 1 {
                    current.push(' ');
                    current_chars += 1;
                }
                current.push_str(word);
                current_chars += word_chars;
            } else {
                if !current.is_empty() {
                    chunks.push(std::mem::take(&mut current));
                }
                current.push_str(word);
                current_chars = word_chars;
            }
        }
        if !current.is_empty() {
            chunks.push(current);
        }
    }
    chunks
}

fn synthesize_kitten(
    model: &VerifiedModel,
    request: &TtsRequest<'_>,
) -> Result<Vec<u8>, AiError> {
    let config_bytes = model.read(KITTEN_CONFIG_FILE)?;
    let config: KittenConfig = serde_json::from_slice(&config_bytes)
        .map_err(|error| AiError::Protocol(format!("invalid Kitten config.json: {error}")))?;
    if config.model_type != "ONNX1" && config.model_type != "ONNX2" {
        return Err(AiError::Unsupported(format!(
            "unsupported Kitten ONNX model type '{}'",
            config.model_type
        )));
    }
    let model_rel = validate_kitten_asset(model, &config.model_file, "model_file")?;
    let voices_rel = validate_kitten_asset(model, &config.voices, "voices")?;
    for (internal, prior) in &config.speed_priors {
        if !prior.is_finite() || *prior <= 0.0 {
            return Err(AiError::Protocol(format!(
                "Kitten speed prior for '{internal}' must be finite and positive"
            )));
        }
    }
    let model_path = model.path(&model_rel)?;
    let voices_path = model.path(&voices_rel)?;
    let npz_bytes = read_bounded_file(&voices_path, KITTEN_MAX_NPZ_BYTES, "Kitten voices NPZ")?;
    let voices = parse_voices_npz(&npz_bytes)?;

    let (internal_voice, matrix) =
        resolve_kitten_voice(request.voice, &config.voice_aliases, &voices)?;
    let speed = config
        .speed_priors
        .get(&internal_voice)
        .copied()
        .map_or(1.0f32, |prior| 1.0f32 * prior);

    let chunks = split_kitten_chunks(request.text);
    if chunks.is_empty() {
        return Err(AiError::Config("TTS text must not be empty".to_string()));
    }

    let g2p = G2P::new(Language::EnglishUS);
    let char_ids = kitten_char_ids();
    let mut samples: Vec<f32> = Vec::new();
    for chunk in &chunks {
        let (phonemes, _tokens) = g2p
            .g2p(chunk)
            .map_err(|error| AiError::Protocol(format!("Kitten G2P failed: {error}")))?;
        let token_ids = kitten_tokenize_phonemes(&phonemes, &char_ids);
        let style_index = chunk.chars().count().min(matrix.rows.saturating_sub(1));
        let style = matrix.row(style_index)?.to_vec();
        let inputs = [
            OnnxInput::i64("input_ids", vec![1, token_ids.len()], token_ids),
            OnnxInput::f32("style", vec![1, matrix.cols], style),
            OnnxInput::f32("speed", vec![1], vec![speed]),
        ];
        let audio = run_kitten_onnx(&model_path, &inputs)?;
        let trim = KITTEN_TRIM_SAMPLES.min(audio.len());
        let trimmed = audio
            .get(..audio.len() - trim)
            .ok_or_else(|| AiError::Protocol("Kitten audio trim range is invalid".to_string()))?;
        if trimmed.is_empty() {
            return Err(AiError::Protocol(
                "Kitten ONNX model produced no audio samples after trimming".to_string(),
            ));
        }
        samples.extend_from_slice(trimmed);
    }
    if samples.is_empty() {
        return Err(AiError::Protocol(
            "Kitten ONNX model produced no audio samples".to_string(),
        ));
    }
    crate::local::encode_mono_wav_f32(&samples, SAMPLE_RATE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn kitten_symbol_table_and_token_ids() {
        let symbols = kitten_symbol_table();
        assert_eq!(symbols.len(), 178);
        assert_eq!(symbols.first().copied(), Some('$'));
        let ids = kitten_char_ids();
        assert_eq!(ids.get(&'$').copied(), Some(0));
        assert_eq!(ids.get(&'h').copied(), Some(50));

        let tokens = kitten_tokenize_phonemes("hello", &ids);
        assert_eq!(tokens.first().copied(), Some(0));
        assert_eq!(tokens.get(tokens.len().saturating_sub(2)).copied(), Some(10));
        assert_eq!(tokens.last().copied(), Some(0));
        assert_eq!(tokens.len(), 8);

        let empty = kitten_tokenize_phonemes("", &ids);
        assert_eq!(empty, vec![0, 10, 0]);
    }

    #[test]
    fn misaki_g2p_handles_hello_world() {
        let g2p = G2P::new(Language::EnglishUS);
        let (phonemes, _tokens) = g2p.g2p("hello world").unwrap();
        assert!(!phonemes.trim().is_empty());
    }

    fn synthetic_npy(rows: usize, cols: usize, values: &[f32]) -> Vec<u8> {
        let header_text = format!(
            "{{'descr': '<f4', 'fortran_order': False, 'shape': ({rows}, {cols}), }}"
        );
        let mut header = header_text.into_bytes();
        let prefix_len = 10usize;
        while (prefix_len + header.len() + 1) % 64 != 0 {
            header.push(b' ');
        }
        header.push(b'\n');
        let mut out = Vec::new();
        out.extend_from_slice(b"\x93NUMPY");
        out.push(1);
        out.push(0);
        out.extend_from_slice(&(header.len() as u16).to_le_bytes());
        out.extend_from_slice(&header);
        for value in values {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    fn synthetic_npz(entries: &[(&str, &[f32], usize, usize)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, values, rows, cols) in entries {
            writer.start_file(format!("{name}.npy"), options).unwrap();
            writer
                .write_all(&synthetic_npy(*rows, *cols, values))
                .unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn npz_parser_reads_voice_matrix_and_rejects_bad_input() {
        let values = [0.5f32, -1.0, 2.25, 0.0, 0.125, 3.5];
        let npz = synthetic_npz(&[("expr-voice-2-f", values.as_slice(), 2, 3)]);
        let voices = parse_voices_npz(&npz).unwrap();
        let matrix = voices.get("expr-voice-2-f").unwrap();
        assert_eq!(matrix.rows, 2);
        assert_eq!(matrix.cols, 3);
        assert_eq!(matrix.row(0).unwrap(), &values[..3]);
        assert_eq!(matrix.row(1).unwrap(), &values[3..]);

        let bad_magic = synthetic_npy(2, 3, &values);
        let mut truncated = bad_magic.clone();
        truncated.truncate(truncated.len() - 2);
        assert!(matches!(parse_npy_f32(&truncated), Err(AiError::Protocol(_))));

        let mut bad_descr = synthetic_npy(2, 3, &values);
        let pos = bad_descr
            .windows(4)
            .position(|window| window == b"<f4'".as_slice())
            .unwrap();
        bad_descr[pos] = b'>';
        assert!(matches!(parse_npy_f32(&bad_descr), Err(AiError::Protocol(_))));

        assert!(matches!(parse_voices_npz(b"not a zip"), Err(AiError::Protocol(_))));
    }

    fn fixture_value_info(
        name: &str,
        data_type: tract_onnx::pb::tensor_proto::DataType,
        dims: &[i64],
    ) -> tract_onnx::pb::ValueInfoProto {
        use tract_onnx::pb;
        pb::ValueInfoProto {
            name: name.to_string(),
            r#type: Some(pb::TypeProto {
                denotation: String::new(),
                value: Some(pb::type_proto::Value::TensorType(pb::type_proto::Tensor {
                    elem_type: data_type as i32,
                    shape: Some(pb::TensorShapeProto {
                        dim: dims
                            .iter()
                            .map(|&dim| pb::tensor_shape_proto::Dimension {
                                denotation: String::new(),
                                value: Some(
                                    pb::tensor_shape_proto::dimension::Value::DimValue(dim),
                                ),
                            })
                            .collect(),
                    }),
                })),
            }),
            doc_string: String::new(),
        }
    }

    fn fixture_model() -> tract_onnx::pb::ModelProto {
        use tract_onnx::pb;
        use tract_onnx::pb::tensor_proto::DataType;
        pb::ModelProto {
            ir_version: 8,
            opset_import: vec![pb::OperatorSetIdProto {
                domain: String::new(),
                version: 13,
            }],
            graph: Some(pb::GraphProto {
                name: "fixture".to_string(),
                node: vec![pb::NodeProto {
                    input: vec!["style".to_string()],
                    output: vec!["out".to_string()],
                    name: "identity".to_string(),
                    op_type: "Identity".to_string(),
                    ..Default::default()
                }],
                input: vec![
                    fixture_value_info("input_ids", DataType::Int64, &[1, 2]),
                    fixture_value_info("style", DataType::Float, &[1, 4]),
                    fixture_value_info("speed", DataType::Float, &[1]),
                ],
                output: vec![fixture_value_info("out", DataType::Float, &[1, 4])],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn onnx_helper_runs_tiny_model_deterministically() {
        let proto = fixture_model();
        let onnx = tract_onnx::onnx();
        let inputs = || {
            vec![
                OnnxInput::f32("speed", vec![1], vec![1.0]),
                OnnxInput::i64("input_ids", vec![1, 2], vec![1, 2]),
                OnnxInput::f32("style", vec![1, 4], vec![0.25, -0.5, 1.0, 0.0]),
            ]
        };
        let first_model = onnx.model_for_proto_model(&proto).unwrap();
        let first = run_onnx_model(first_model, &inputs()).unwrap();
        let second_model = onnx.model_for_proto_model(&proto).unwrap();
        let second = run_onnx_model(second_model, &inputs()).unwrap();
        assert_eq!(first, vec![0.25, -0.5, 1.0, 0.0]);
        assert_eq!(first, second);

        let bad_model = onnx.model_for_proto_model(&proto).unwrap();
        let bad = vec![
            OnnxInput::f32("speed", vec![1], vec![1.0]),
            OnnxInput::i64("input_ids", vec![1, 2], vec![1, 2]),
            OnnxInput::f32("wrong", vec![1, 4], vec![0.0; 4]),
        ];
        let error = run_onnx_model(bad_model, &bad).unwrap_err();
        assert!(matches!(error, AiError::Protocol(_)));
    }

    #[test]
    fn text_chunking_is_bounded_and_preserves_words() {
        let chunks = split_kitten_chunks("Hello world. This is a second sentence!");
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0], "Hello world.");
        assert_eq!(chunks[1], "This is a second sentence!");

        let long_text = "word ".repeat(200);
        let chunks = split_kitten_chunks(&long_text);
        assert!(!chunks.is_empty());
        assert!(chunks.iter().all(|chunk| chunk.chars().count() <= KITTEN_MAX_CHUNK_CHARS));
    }
}
