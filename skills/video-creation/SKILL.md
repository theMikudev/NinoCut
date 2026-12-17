---
name: ninocut-video-creation
description: End-to-end NinoCut workflow to create, author, animate, mix, render, inspect, and iterate a video project with the headless JSON CLI, including validation, contact sheets, strict rendering, and audio normalization.
---

# NinoCut Video Creation

Turn a project or scene into a verified MP4/PNG without a GUI. Every
project/media/output command needs an active folder-owned session id from
`ninocut session start --folder <existing-dir> --json`. Pass
`--session-id <ID>` on every command and keep source/output paths inside the
session folder. The CLI never creates the folder. Use `--json` and parse the
single `ninocut.cli/v1` envelope; check `ok`, `error`, `warnings`, and exit
code. Discover flags with `capabilities --json [COMMAND]` (do not guess).
For the complete reference see the `editor-cli` skill and `docs/editor-cli.md`.

## 1. Session and project

```pwsh
ninocut session start --folder D:\Projects\My-Video --label edit --json
ninocut project create "My Video" --session-id <ID> --json
ninocut project open D:\Projects\My-Video\project.json --session-id <ID> --json   # only if reopening
ninocut project update --width 1920 --height 1080 --fps 30 --background "#0b1020" --session-id <ID> --json
ninocut project info --session-id <ID> --json
```

Only one live session and one project are allowed per canonical folder; state
and snapshots live under `<folder>/.ninocut/`. A new session resumes the last
saved state. The watcher autosaves about every 3 seconds and on stop; always
finish with `ninocut session stop --id <ID> --json`. Never hand-edit
`project.json`; if it was edited externally, run `project validate --stats`
and render again.

## 2. Import assets and author the scene

`asset import SOURCE --id ID` copies media into `<project>/assets/` atomically;
SOURCE must stay inside the session folder. Supported extensions: `png`,
`glb`, `gltf`, `mp4`, `webm`, `avi`, `wav`. Use `asset list`, `asset info`,
`asset remove [--delete-file] [--force]`, `asset relink`.

```pwsh
ninocut asset import .\media\logo.png --id logo --session-id <ID> --json
ninocut asset import .\media\voice.wav --id voice --session-id <ID> --json
ninocut node create --kind group --id root --session-id <ID> --json
ninocut node create --kind rect --id card --parent root --size 640,360 --position 960,540 --anchor 0.5,0.5 --anchor-mode pivot --fill "#1d3557" --corner-radius 20 --session-id <ID> --json
ninocut node create --kind image --id logo --parent root --asset logo --size 120,120 --fit contain --position 720,420 --anchor 0.5,0.5 --anchor-mode pivot --session-id <ID> --json
ninocut node create --kind text --id title --parent root --content "My Video" --font-family "Orbitron, Noto Sans" --font-size 72 --font-weight 900 --text-color "#ffffff" --max-width 760 --text-align center --position 960,480 --anchor 0.5,0.5 --anchor-mode pivot --session-id <ID> --json
ninocut project validate --stats --session-id <ID> --json
```

- Use `--anchor-mode pivot` for new layouts: `position` is the pivot location,
  so `--anchor 0.5,0.5` centers the box on `position`. Legacy default applies
  the anchor twice; see the `editor-cli` skill formulas.
- Text auto-sizes unless you give a fixed `--box-size W,H` (fixed boxes clip and
  warn `text_truncated`). `node bounds title --session-id <ID>` reports real
  measured bounds. Read `missing_font` / `missing_glyph` warnings; pin fonts with
  `NINOCUT_FONTS=<dir>` for deterministic renders; check `status --json` fonts.
- Paths: normalize points to the 0..W/H box; fill-rule JSON accepts
  `non_zero`/`nonzero`/`non-zero` and `even_odd`/`evenodd`/`even-odd`
  (canonical output `non_zero`/`even_odd`). Gradients auto-clear conflicting
  solid paint unless both are explicitly passed (then error).
- Remember linear light: white at opacity 0.2 over black looks ≈ #7c7c7c (~50%
  sRGB), not 20%; use explicit dark hex fills for dark grays.

## 3. Animate

```pwsh
ninocut animation clip add title --id reveal --start-frame 0 --duration-frames 45 --session-id <ID> --json
ninocut animation channel add title reveal --path opacity --frame 0 --value 0 --easing ease-out --session-id <ID> --json
ninocut animation keyframe add title reveal --path opacity --frame 15 --value 1 --session-id <ID> --json
ninocut animation channel add title reveal --path transform.position --frame 0 --value 960,560,0 --easing ease-out --session-id <ID> --json
ninocut animation keyframe add title reveal --path transform.position --frame 18 --value 960,480,0 --session-id <ID> --json

# modifiers, copy/stagger/shift, clip duration fixes
ninocut animation modifier add title reveal --path opacity --type loop --session-id <ID> --json
ninocut animation clip update title reveal --duration-frames 60 --session-id <ID> --json
ninocut animation clip duplicate title reveal --new-id reveal2 --offset-frames 8 --session-id <ID> --json
ninocut animation clip stagger title reveal --nodes card,logo --offset-frames 4 --id-prefix reveal --session-id <ID> --json
ninocut animation channel shift title reveal --path opacity --frames 2 --session-id <ID> --json
```

Typed paths include `transform.position/rotation/scale`, `opacity`, `visible`,
`fill_color`, `transform`, `style.color`, `style.font_size`,
`style.letter_spacing`, `size`, `corner_radius`, `stroke.width`,
`stroke.color`, plus `generic.*` compatibility names. Easing is stored on the
starting keyframe of each segment (`linear`, `step`/`hold`, `ease`,
`ease-in`, `ease-out`, `ease-in-out`, `back-in`, `back-out`,
`back-in-out`, `cubic-bezier:x1,y1,x2,y2`). Keyframes are clip-relative,
strictly increasing, and must be <= clip duration; an out-of-range error names
the channel/time/duration and hints to extend the clip (`animation clip
update`) or move the keyframe. At most one modifier (loop/ping-pong) per
channel. Read `motion-graphics` for recipes.

## 4. Timeline and audio

```pwsh
ninocut timeline set-duration --duration 10 --session-id <ID> --json
ninocut timeline track add --id audio.voice --kind audio --gain 0.9 --pan 0 --session-id <ID> --json
ninocut timeline clip add audio.voice --id vo --kind audio --asset voice --start 0.5 --duration 3 --fade-in 0.1 --fade-out 0.2 --session-id <ID> --json

# synthesize deterministic SFX or generate PCM16 WAV externally, import, then place
ninocut audio synth --output .\whoosh.wav --waveform noise --duration 0.8 --amplitude 0.6 --attack 0.05 --release 0.3 --seed 42 --pan -0.1 --session-id <ID> --json
ninocut audio synth --output .\kick.wav --preset kick --duration 0.4 --amplitude 0.9 --session-id <ID> --json
ninocut asset import .\whoosh.wav --id whoosh --session-id <ID> --json
ninocut audio analyze .\whoosh.wav --session-id <ID> --json

# inspect the mix before rendering
ninocut timeline audio --session-id <ID> --json
ninocut timeline info --session-id <ID> --json
```

- `audio synth` writes deterministic stereo PCM16 WAV (48 kHz default) from
  `--waveform sine|square|saw|triangle|noise` or
  `--preset kick|snare|hi_hat|riser|impact` with `--duration`, `--frequency`,
  `--end-frequency`, `--amplitude`, `--attack/--decay/--release`, `--sustain`,
  `--seed`, `--pan`, `--sample-rate` (default 48000). Presets use their own
  pitch/envelope and ignore frequency/ADSR flags.
- For full music, bring your own PCM16 WAV: place it inside the session folder,
  `asset import`, add an audio track/clip with `--gain`/`--pan`/`--fade-in`/
  `--fade-out`, verify with `timeline audio`, then render. Or pass
  `--audio track.wav` to `render start` to override timeline audio.
- Mixer: gain × track gain × linear fade; pan is linear balance (not
  constant-power); muted tracks skipped; solo rules apply; samples summed and
  clamped ±1; speed ≠ 1 is skipped with `timeline_audio_speed` warning.
- `timeline audio` reports asset availability, track/clip warnings, mix
  peak/RMS/integrated LUFS/clipping. `audio analyze <FILE>` reports the same
  metrics for a WAV.

## 5. Validate, inspect, and contact sheet

```pwsh
ninocut project validate --stats --session-id <ID> --json
ninocut node show title --frame 10 --session-id <ID> --json
ninocut node bounds title --frame 10 --session-id <ID> --json

ninocut inspect --frame 15 --values --backend cpu --session-id <ID> --json
ninocut inspect --timeline 0:90 --sheet .\storyboard --step 10 --columns 4 --cell-width 320 --cell-height 180 --backend cpu --session-id <ID> --json
ninocut inspect --frame 15 --evidence .\evidence --backend cpu --session-id <ID> --json
```

`project validate` reports unused assets as warnings plus typed diagnostics;
fix every error and review warnings before rendering. `--stats` adds node,
root, depth, animation (clips/channels/keyframes/modifiers), asset
(missing/unused), visibility, and timeline per-frame active-node counts.
`inspect --frame N --values` adds sampled animation values per node/channel;
`inspect --timeline START:END --sheet DIR` writes a storyboard contact-sheet PNG
and JSON manifest via `ninocut-verify` — do not write custom sheet scripts.
Use `--reference reference.png` for SSIM/PSNR/pHash comparison.

## 6. Render and verify

```pwsh
# fast draft with preview scaling and explicit controls
ninocut render start --session-id <ID> --output draft.mp4 --frames 0:300 --fps 30 --quality preview --backend cpu --json

# final, strict, normalized audio
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --fps 30 --quality final --encoding-preset web --video-quality 70 --audio-bitrate 160 --normalize-audio --target-lufs -14 --strict-warnings --backend cpu --json

# split across workers (MP4 only; no --clip/--effect-plugin; preview/draft scaling honored)
ninocut render start --session-id <ID> --output out.mp4 --frames 0:300 --split 4 --quality preview --json

# verify output and frames
ninocut inspect --session-id <ID> --frame 30 --reference reference-030.png --backend cpu --json
ninocut capture --session-id <ID> --frame 30 --output .\captures --backend cpu --json
```

- `START:END` is end-exclusive; `.png` output requires exactly one frame;
  `.mp4` accepts ranges. Project fps is used unless `--fps` overrides.
  `--backend cpu` is deterministic reference; `auto` tries GPU and reports
  `gpu_cpu_fallback` when CPU handles a frame.
- `--quality`: final = full scale/85, preview = 0.5/60, draft = 0.25/40.
  `--video-quality 1..=100` and `--audio-bitrate KBPS` override the
  corresponding native quality/bitrate. `--encoding-preset web|balanced|high`
  selects size/fidelity tradeoff. Final-native H.264 is high bitrate (1080p60
  10 s final ≈ 100+ Mbit/s, large MP4); prefer preview drafts and smaller
  quality/bitrate/web settings for iteration and delivery.
- `--strict-warnings` (alias `--fail-on-warning`) exits non-zero typed with
  warnings and removes incomplete output. Always read `warnings`: missing
  assets, text `missing_font`/`missing_glyph`/`text_truncated`, audio
  clipping, `gpu_cpu_fallback`, and unsupported features are explicit.
- `--normalize-audio --target-lufs -14` (default -14, peak ceiling -1 dBFS) is
  deterministic gain + peak ceiling, not a dynamic limiter. AAC can raise peak
  ≈0.15 dB; leave headroom.
- `--split N` (2–32) runs N worker processes over frame ranges, merges in
  order, requires enough RAM/CPU per worker, and honors preview/draft scaling.
- The session auto limiter can slow rendering (thread/RAM limits, throttle);
  `session start --no-limit` disables it. Frame cache is in-memory, bounded
  (default 256 MiB), keyed by scene/asset hashes, frame/fps/size/backend/HTML
  states/timeline overlays; no persistent cache.

## 7. Checkpoints and finish

```pwsh
ninocut checkpoint create --session-id <ID> --label before-grade --json
ninocut checkpoint list --session-id <ID> --json
ninocut checkpoint compare --session-id <ID> <A> <B> --json
ninocut checkpoint restore --session-id <ID> <ID> --json
ninocut session stop --id <ID> --json
```

## Rules

- Use `--json` everywhere; parse stdout as one envelope, never parse human
  output. Exit codes: 0 success, 2 usage/invalid argument, 10 not_implemented,
  20 not_found, 30 invalid_state (including missing session/outside-folder
  state), 40 I/O, 50 internal.
- Do not claim completion while errors or relevant warnings remain. Fix root
  causes (fonts, assets, text box sizes, clip durations, audio levels) rather
  than suppressing output.
- Compare like with like: same backend, dimensions, fps, assets, and font
  bytes. Pin `NINOCUT_FONTS` for reproducible typography.
- Use checkpoints for risky edits; checkpoints are the only history mechanism.
  The project files remain after `session stop`; stop to end the watcher.
