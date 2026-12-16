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
  process at runtime.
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
  word boundaries into padded chunks of at most 510 tokens.
- Kitten ONNX consumes the IPA tokenizer table from KittenTTS,
  `voices.npz` style matrices, and `speed` scaled by the configured speed
  priors. The pinned export lowers its length-regulator alignment to
  `SplitToSequence`/`Loop`/`ConcatFromSequence` and contains unseeded
  `Random*Like` source-excitation nodes. After validating the exact pinned
  graph layout, the runtime rewrites only that alignment block into an
  equivalent prefix-sum/broadcast mask using standard ONNX operators and adds
  fixed seeds to every random node. Unexpected Kitten graphs fail with a typed
  `unsupported` error rather than running a different computation.
- Parakeet ONNX executes the encoder (`encoder-model.onnx` with its verified
  external-data file via `model_for_path`) and the `decoder_joint-model.onnx`
  TDT greedy loop on CPU. The `nemo128.onnx` NeMo frontend is attempted with
  tract; because tract 0.22.6 cannot compile its rank-2 STFT node, the runtime
  falls back to a deterministic pure-Rust NeMo log-mel implementation
  (pre-emphasis, reflect padding, 512-point STFT, 128 Slaney mels, log guard,
  per-mel normalization) validated against the reference frontend.
- Curated presets embed pinned repository URLs and SHA-256 hashes for every
  model, tokenizer, voice, and configuration file. `ai models install-preset`
  builds the manifest from these pins without a metadata API call; files are
  downloaded explicitly, streamed to staging files with a 4 GiB per-file cap,
  SHA-256 verified incrementally, and published atomically. Every file path is
  checked and all file hashes are re-verified when a bundled inference model is
  loaded.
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
  runtimes, unexpected Kitten graph layouts, and malformed model files return
  typed errors (`not_found`, `invalid_config`, `unsupported`, `protocol`).
- Without espeak or silver lexicons, heavily out-of-vocabulary text is not
  fully phonemized; the US gold dictionary covers common English vocabulary.