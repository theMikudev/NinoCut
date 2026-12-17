# Security Policy

## Supported versions

Security fixes target the latest released version and the `main` branch.

## Reporting a vulnerability

Do not open a public issue for a security vulnerability. Report it privately
using GitHub's **Security → Report a vulnerability** (private vulnerability
reporting) for this repository.

Include:

- the affected version or commit;
- a description of the issue and its impact;
- steps to reproduce or a proof of concept, if available;
- any suggested mitigation.

Never include real API keys, tokens, credentials, or personal data in the
report. The maintainer will acknowledge the report, investigate it, and
coordinate disclosure after a fix is available.

## Security model

NinoCut is offline-first. Runtime network access is limited to explicit
user-initiated commands (`install --github`, configured AI audio endpoints,
explicit model downloads, and explicit plugin marketplace commands). Plugins are
effect-only, sandboxed WebAssembly modules with no capability or permission
grants and no native DLL or web plugin paths. Untrusted inputs such as project
files, archives, HTML/CSS, glTF assets, plugin payloads, user font files, and
native codec/media streams (including PNG/APNG, GIF, WebP, JPEG, VP8/AV1 IVF,
HEVC, ProRes MOV, Ogg Theora, MJPEG/H.264 MP4, VP9 WebM, WAV, MP3, FLAC,
HE-AAC ADTS, and Ogg Opus/Vorbis) are bounded, size/format-validated, and
return typed errors. Codecs are pure Rust and offline; the only `unsafe` code
is isolated in the SAFETY-justified FFI-boundary adapter around the pure-Rust
`rav1d` AV1 decoder. Hardware codec acceleration is not bundled: `codec
hardware` and `codec capabilities` report it unavailable rather than faking
support. GPU rendering uses headless wgpu over `RGBA16F` intermediates with
bounded data textures/targets and explicit CPU fallback on adapter limits; GPU
runtime tests skip cleanly when no adapter is available (Windows WARP is
exercised in CI). Linux release builds are pinned to a max GLIBC 2.35 symbol
baseline (`scripts/check-glibc-compat.sh`) and smoke-tested on Debian 13.

See [docs/security.md](docs/security.md) for trust boundaries and resource
limits and [docs/security-audit.md](docs/security-audit.md) for audit findings
and residual risks.