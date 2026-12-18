# ADR 0030: Audio effect plugin ABI, SDK audio DSL, and audio CLI integration

- Status: accepted (2026-12-18)
- Source: user request to finish plugin SDK and audio gaps.

## Manifest v3 extension
`effect.media` optional string: `"image"` (default when omitted) or `"audio"`.
v2 manifests are implicitly image. Audio effects keep typed params, presets,
and skills; `effect.inputs` must be empty/omitted (single audio input for now).
`effect.output` is ignored for audio manifests. Unknown media values rejected.

## ABI `ninocut.audio-effect/v1`
Exports: memory, alloc, dealloc, `process_audio(ctx_ptr: u32) -> u32`.
v3 audio requires `process_audio`; v3 image requires `process_v2`; v2 requires
`process`. Optional import remains only `env.ninocut_trace`.

Context (64 bytes LE): 0 u32 version=1; 4 u32 flags=0; 8 u32 sample_rate
(8000..=192000); 12 u32 channels (1..=8); 16 u32 frames; 20 u32 params_ptr;
24 u32 params_len; 28 u32 in_ptr; 32 u32 in_len_bytes (=frames*channels*4);
36..64 reserved zero. PCM is interleaved f32 [frame*channels+channel].

Result descriptor (32 bytes, guest offset returned by process_audio):
0 status (0=ok); 4 out_ptr; 8 out_len; 12 out_channels; 16 out_frames;
20 format (0=interleaved f32); 24 reserved; 28 reserved. Host validates
out_channels==channels, out_frames==frames, out_len==frames*channels*4,
format==0, finite floats, limits. Host copies output and frees output, params,
input LIFO. Add `max_audio_samples` (interleaved, default 16_000_000, >0,
<=64_000_000) to EffectLimits. Non-finite output is `plugin.abi`.

Host API: `EffectMedia { Image, Audio }`; `AudioEffectInput<'a> { sample_rate,
channels, interleaved: &'a [f32], params: &'a [u8] }`; `AudioEffectOutput {
sample_rate, channels, frames, interleaved: Vec<f32>, fuel_used }`;
`WasmEffect::{media(), run_audio(&AudioEffectInput)}`. Wrong media/export
returns typed HostError (`plugin.abi` or `plugin.wrong_media`). Params reuse
v3 manifest encoding/presets; CLI uses frame 0.

## SDK v3 audio DSL
Top-level `audio { ... }` block plus optional `buffer NAME[SIZE];` and
expression `fn NAME(...)=expr;` declarations. Cannot combine `audio` with
`pass`/`shader`/`output`. Builtins: `sample` (current input f32), `out`
(writable f32, default sample), `channel` (0-based f32), `channels`, `index`
(frame index f32), `frames`, `sample_rate`, `time`, `duration`;
`input_at(ch, frame)` reads interleaved input with bounds checks (0 outside).
Existing params/typed accessors/functions/buffers (zeroed once per call)/math/
hash/noise work. Image-only vars/builtins rejected. Compiler generates
`process_audio` looping frames then channels: load sample, default out=sample,
run statements, store out f32; descriptor at offset 0..32; status 1 bad
context, status 2 alloc failure; all allocations freed reverse. Builder JSON
adds `"media": "image"|"audio"`. Metadata parses/validates media.

## CLI integration
- New session-scoped `audio effect <input> <output> --plugin ID
  [--effect-params JSON] [--effect-preset NAME] --session-id --json`
  (capability `audio.effect`). Decode supported audio/media input via existing
  loader to f32 interleaved (reject >8 channels/limit), load enabled audio
  plugin, apply params/preset frame 0, run_audio, convert f32 to PCM16
  `round(clamp(x,-1,1)*32767)`, write WAV atomically. JSON payload includes
  plugin id/media/sample_rate/channels/frames/duration_seconds, analysis,
  output. Wrong media/plugin typed error.
- `render start` adds `--audio-effect-plugin ID` plus
  `--audio-effect-params JSON`/`--audio-effect-preset NAME`: apply to
  prepared render audio after mixing and before normalize/mastering for
  MP4/WebM with audio; reject silent formats/silent renders/unavailable
  plugins; validate in dry-run; split path applies in parent audio prep.
  Summary adds optional `audio.plugin` {plugin_id, frames, channels,
  sample_rate, fuel_used}. Add `audio.effect` to capabilities.

## Tests
- Plugins: media validation, audio ABI gain/stereo, stereo swap via input_at,
  invalid export/descriptor, non-finite rejection, limits/free order, legacy
  compat.
- SDK: audio DSL params/presets/functions/buffers/math/noise, input_at,
  diagnostics for image-only builtins, media JSON.
- CLI: audio effect gain/params/preset/errors/WAV, render audio plugin MP4/WebM
  + dry-run/errors, capabilities. Docs/skills updated in integration phase.
