# Contributing to NinoCut

Thanks for helping improve NinoCut. This repository is maintained by
`@theMikudev` and uses automated tests and an automated PR reviewer.

## Before you start

1. Follow the engineering invariants and guidelines in this file, `README.md`, and `docs/`.
2. Search existing issues and pull requests to avoid duplicates.
3. For security issues, follow [SECURITY.md](SECURITY.md) instead of opening a
   public issue.
## Development workflow

- Fork the repository and branch from `main`.
- Keep changes focused. Do not refactor unrelated code or change global
  toolchains, locale settings, or cache defaults.
- Add or update tests for behavior changes. Use temporary directories and
  dependency injection; tests must not require network access or a real Windows
  installation.
- Update documentation, schemas, bundled skills, and `CHANGELOG.md` when the
  behavior or public interface changes.
- Keep the JSON CLI contract and schema versioning rules documented in `docs/editor-cli.md` and `schemas/`.

## Pull requests

- Explain what changed, why, and how it was verified.
- Complete the pull request template checklist.
- CI runs tests on Windows and Linux. The automated PR reviewer reads the diff
  and CI results; a green PR is reviewed and assigned to the maintainer for
  final approval. Harmful or malicious PRs are closed without comment.
- Never commit API keys, tokens, credentials, generated binaries, caches, or
  logs.

## Commit messages

Use clear, focused, imperative commit messages, for example:

- `feat: add native H.264 MP4 encoding`
- `fix: reject path traversal in plugin entrypoints`
- `docs: add contributing and security guides`

## Code of conduct

By participating, you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).