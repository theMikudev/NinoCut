# ADR 0012: Bundled offline AI audio inference runtime

- Status: accepted (M15)
- Date: 2026-12-16
- Source: M15 roadmap completion

## Context

NinoCut's AI audio providers originally delegated inference to configured HTTP
endpoints or user-installed command-line programs. M15 requires a bundled local
inference runtime for the curated presets (Kokoro/Kitten TTS, Whisper sizes,
Parakeet TDT) while keeping the application self-contained, offline-first, and
Rust-only.

Model weights are large explicit user downloads with pinned SHA-256 manifests;
they are not shipped in the repository or release artifacts. The inference
engine itself compiles into the Rust binary with no Python, Node.js, JVM, FFI,
or native ONNX Runtime dependency.

## Decision

- Use `tract-onnx` 0.22.6 (MIT OR Apache-2.0, MSRV 1.85) as the ONNX execution
  engine for Kokoro, Kitten, and Parakeet. tract-linalg builds static CPU
  kernels from assembly sources at compile time (the platform assembler/`cc`
  toolchain, including MSVC `ml64`/`lib` on Windows, is part of the normal Rust
  build environment). There is no native shared library, FFI call, or external
  process at runtime. The pinned `tract-linalg` 0.22.6 crate is taken from a
  vendored copy in `vendor/tract-linalg` with its MIT/Apache-2.0 license
  notices preserved: its x86_64 FMA 16x5 store fast path checked only the
  column stride (64 bytes) and ignored the row stride, corrupting NCHW Conv
  outputs (Parakeet encoder pre-encode projection) on FMA/AVX2 CPUs without
  AVX-512. The local patch also requires the 4-byte row stride before using the
  contiguous store path, so AVX2/FMA and AVX-512 CPUs produce identical model
  output.
- Use `candle-core`/`candle-nn`/`candle-transformers` 0.9.2 (MIT OR
  Apache-2.0, CPU backend) for Whisper from the standard OpenAI safetensors
  weights. Weights are loaded through the safe in-memory slice loader; audio
  mel filtering and the byte-level BPE decoder are implemented locally (no
  tokenizer runtime dependency). Whisper chunks audio into 30-second windows
  and performs deterministic English greedy decoding with timestamps disabled.
- Use `misaki-rs` 0.12.0 (MIT) with `default-features = false` for US English
  grapheme-to-phoneme conversion in Kokoro and Kitten. `espeak` (native C/GPL)
  and `silver`/`gb` lexicon features (GPL-cautious build exclusion documented by
  misaki-rs) stay disabled; the embedded US gold lexicon is used. Words outside
  the lexicon produce the configured unknown marker instead of invoking an
  external phonemizer.
- Kokoro ONNX consumes `input_ids`, `style` (selected from `voices/af.bin` by
  unpadded token count), and `speed = 1.0`; long text is split on sentence and
  word boundaries into padded chunks of at most 510 tokens. After validating
  the exact pinned graph layout, the runtime applies narrowly scoped
  compatibility rewrites for tract 0.22.6: symbolic `TDim` shape-repair
  `Where` nodes are reconstructed from the intended shape fragments, the
  fractional `l_sin_gen` linear `Resize` is lowered to the average of two
  gathered input samples, a unit axis is inserted for the rank-3 `STFT`
  input, duration/frame `Range` arithmetic runs in exact-integer `F32` to avoid
  a `TDim` output-fact mismatch, and the `istft` `window_sum` slice uses the
  full tensor because ONNX Runtime clamps its dynamic end bound. Unexpected
  Kokoro graphs fail with a typed `unsupported` error.
- Kitten ONNX consumes the IPA tokenizer table from KittenTTS,
  `voices.npz` style matrices, and `speed` scaled by the configured speed
  priors. The pinned export lowers its length-regulator alignment to
  `SplitToSequence`/`Loop`/`ConcatFromSequence` and contains unseeded
  `Random*Like` source-excitation nodes. After validating the exact pinned
  graph layout, the runtime replaces the alignment block with an equivalent
  prefix-sum/broadcast mask using standard ONNX operators, repairs the same
  symbolic shape `Where`/single-element `TopK`/constant `Range`/`If`
  patterns, lowers the fractional `l_sin_gen` `Resize`, clears `sequence_lens`
  on batch-1 `LSTM` nodes where it equals the full token count, and adds fixed
  seeds to every random node. Unexpected Kitten graphs fail with a typed
  `unsupported` error rather than running a different computation.
- Parakeet ONNX executes the encoder (`encoder-model.onnx` with its verified
  external-data file resolved relative to the installed model directory) and
  the `decoder_joint-model.onnx` TDT greedy loop on CPU. The pinned ONNX protos
  are decoded in memory and normalized before parsing (dropping trailing empty
  optional `Pad` constant inputs that tract 0.22.6 miscounts; the direct
  `prost` pin is the same pure-Rust protobuf codec tract-onnx already uses and
  adds no new build-graph dependency), and concrete
  encoder/decoder input facts are set for each call without modifying the
  verified model files. Large weight constants are detached from HIR value
  facts during analysis and materialized directly as typed constants, and a
  custom translator adds typed constants without `add_const`'s linear
  content-dedup scan; this avoids quadratic tensor content comparisons that
  otherwise dominate the 2.3 GiB encoder load time while preserving the exact
  verified weight bytes. The `nemo128.onnx` NeMo frontend is attempted with
  tract; because tract 0.22.6 cannot compile its rank-2 STFT node, the runtime
  falls back to a deterministic pure-Rust NeMo log-mel implementation
  (pre-emphasis, reflect padding, 512-point STFT, 128 Slaney mels, log guard,
  per-mel normalization) validated against the reference frontend.
- Bundled model inference runs on a dedicated scoped worker thread with a
  64 MiB stack. tract/candle recursive shape and graph passes can overflow the
  default Windows 1 MiB thread stack; the worker isolates stack limits and
  propagates panics/errors into typed `protocol` failures. ONNX symbolic
  input dimensions are preserved for TTS models so runtime planning resolves
  the dynamic sequence length without overriding verified input facts.
- Curated presets embed repository URLs pinned to immutable HuggingFace commit
  revisions and SHA-256 hashes for every model, tokenizer, voice, and
  configuration file (the preset file record carries an additive `revision`
  field). `ai models install-preset` builds the manifest from these pins
  without a metadata API call; files are downloaded explicitly, streamed to
  staging files with a 4 GiB per-file cap, SHA-256 verified incrementally, and
  published atomically. Every file path is checked and all file hashes are
  re-verified when a bundled inference model is loaded.
- Add the additive provider field `runtime: "bundled"` in `ninocut.ai/v1`.
  Bundled providers name an installed model in `model` (resolved under
  `NINOCUT_MODELS_DIR` or `<install root>/models`), forbid API keys and
  commands, and run fully offline. Existing HTTP and command providers are
  unchanged.
- TTS returns canonical 24 kHz mono PCM16 WAV. STT accepts PCM16 WAV input,
  downmixes to mono, and resamples deterministically to 16 kHz.

## Consequences

- Inference is self-contained and offline at runtime; model downloads remain
  explicit, hash-verified user commands. No release artifact grows by model
  weights.
- Build time and binary size grow substantially because tract and candle compile
  pure-Rust inference stacks; source builds require the normal platform
  C/assembler toolchain for tract's static kernels.
- Supported inference is a documented subset: English Kokoro/Kitten TTS and
  Whisper/Parakeet STT for the curated presets. Kokoro/Kitten voices outside
  the installed files, Parakeet audio above the model sample limit, unknown
  runtimes, unexpected Kokoro/Kitten graph layouts, and malformed model files
  return typed errors (`not_found`, `invalid_config`, `unsupported`,
  `protocol`).
- Without espeak or silver lexicons, heavily out-of-vocabulary text is not
  fully phonemized; the US gold dictionary covers common English vocabulary.