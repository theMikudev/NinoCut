# ADR 0009: HTML/CSS-only authoring bridge (post-1.0)

- Status: implemented (M13). Scene-to-HTML export, `project export-html`, and Boa removal are complete; `project run-script` is a typed migration stub
- Date: 2026-12-15
- Source: `ideas/2026-12-14-html-only-as-bridge.md`

## Context

The 1.0 runtime embeds Boa for dynamic DOM mutation. The user decided that
NinoCut should not ship a JavaScript runtime and should instead treat HTML/CSS
as a compile-time authoring bridge.

## Decision

After 1.0, remove the embedded JavaScript runtime. HTML/CSS is parsed and
compiled into native components; scenes and frames can be exported back to HTML
for inspection. Interaction states remain explicit/deterministic inputs. A
migration plan must cover existing JS-authored scenes and the M5 acceptance
evidence.

## Consequences

- Smaller runtime and dependency surface.
- Dynamic DOM scripting becomes unavailable; HTML/CSS authoring and native
  animation channels replace it.
- Requires an explicit migration milestone, schema/version notes, and removal of
  JS-specific CLI/Skill documentation.
