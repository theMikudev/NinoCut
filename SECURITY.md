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
files, archives, HTML/CSS, glTF assets, plugin payloads, and native codec/
media streams (including GIF, WebP, JPEG, MP3, FLAC, and Ogg Opus/Vorbis) are
bounded and validated; Vorbis encoding remains unsupported natively.

See [docs/security.md](docs/security.md) for trust boundaries and resource
limits and [docs/security-audit.md](docs/security-audit.md) for audit findings
and residual risks.