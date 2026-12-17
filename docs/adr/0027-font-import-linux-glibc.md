# ADR 0027: User font import and portable Linux GLIBC baseline

- Status: accepted (M26 addendum)
- Date: 2026-12-17
- Source: user request for custom TTF/other font import and Debian 13 GLIBC compatibility

## Context

NinoCut's Linux release built on a newer runner required GLIBC_2.43, while
Debian 13 ships GLIBC 2.41, so the portable Linux binary failed at startup.
Users also need to import custom TrueType/OpenType fonts without changing
NINOCUT_FONTS for every invocation.

## Decisions

- **User font import:** add a persistent per-user font directory at
  `<default-install-root>/config/fonts` (override for tests/isolation with
  `NINOCUT_USER_FONTS`). The default font loader includes system + bundled +
  embedded fallback + user fonts; explicit `NINOCUT_FONTS` remains an explicit
  override with documented precedence. `font import <FILE> [--name NAME]
  [--replace]` validates TTF/OTF/TTC/OTC files (size/ext/content, parseable
  faces, safe basename), atomically copies into the user font dir, and reports
  faces/families/path. `font remove <NAME>` deletes one imported file inside
  the user font dir. `font list`/`status` report user font path/count/sources.
  Commands are global, non-session; import/remove are mutating, list is not.
- **Portable Linux baseline:** build Linux release artifacts on Ubuntu 22.04
  (GLIBC 2.35 baseline) instead of rolling `ubuntu-latest`; add
  `scripts/check-glibc-compat.sh` to fail if required symbol versions exceed
  the declared baseline (and reject GLIBC_PRIVATE), run it in release and CI,
  and smoke-test the built binary inside a Debian 13 container (`version`,
  `--help`, `--get-skills`). `.deb` metadata/dependency baseline follows the
  same build runner.
