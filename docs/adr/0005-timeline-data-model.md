# ADR 0005: Rational timeline and scene animation model

- Status: accepted
- Date: 2026-12-15

## Context

Frame-accurate editing and reproducible renders must not accumulate
floating-point error, and scene IDs must be stable for agent iteration.

## Decision

Store time as a rational `num/den` pair and frame rates as exact fractions.
Timeline placement, clip source ranges, transitions, and markers compare
rational values exactly. Keyframes sample from a frame-derived rational time;
the render path never reads the wall clock. Scene objects carry stable IDs that
do not depend on sibling order, pointer addresses, or hash-map iteration.

## Consequences

- Timeline sampling uses exact arithmetic when speed is 1.0; other speeds round
  to microsecond rationals deterministically.
- Serialized projects and clips are versioned and additive within a schema
  major.
- Video decode frame indices are derived from rational source times.
