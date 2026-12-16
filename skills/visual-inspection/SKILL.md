---
name: ninocut-visual-inspection
description: Verify NinoCut frames with metadata, alpha checks, reference comparison, checkpoints, and machine-readable reports.
---

# NinoCut Visual Inspection

## Frame and timeline checks

```pwsh
ninocut inspect --project scene.json --frame 120 --backend cpu --json
ninocut inspect --project scene.json --timeline 0:300 --backend cpu --json
```

The report includes frame dimensions, alpha statistics, mean luma, perceptual
hash, and a render-warning list. A timeline report contains metadata for every
frame in the range.

## Reference comparison

Render a reference PNG, then compare:

```pwsh
ninocut inspect --project scene.json --frame 0 --reference reference.png --backend cpu --json
```

The report contains:
- global and windowed SSIM (1.0 is identical),
- RGB PSNR (absent for identical frames),
- perceptual hashes and Hamming distance,
- per-pixel difference stats.

Use `--output report.json` to write the same JSON to disk. MP4, WebM,
Matroska, AVI, and PNG references are decoded with the native Rust codecs;
unsupported reference containers return a typed error.

## Evidence packs

```pwsh
ninocut inspect --project project.json --frame 0 --evidence .\evidence --backend cpu --json
ninocut inspect --project project.json --timeline 0:60 --evidence .\evidence --backend cpu --json
```

Technical checks run against the real scene. A pack contains `evidence.json`,
`frame.png`, up to 64 issue crops with sanitized names, optional
`difference.png`, metrics, and relative links. Use the manifest's issue IDs and
bounds to give a vision model only the relevant crops.

## Checkpoints

```pwsh
ninocut checkpoint create --label before-grade --json
ninocut checkpoint list --json
ninocut checkpoint compare <id-a> <id-b> --json
ninocut checkpoint restore <id> --json
```

Checkpoints are hash-verified scene snapshots. Restoring rewrites the project
scene (or scene file) only after the snapshot hash validates.

## Rules

- Compare like with like: same backend, dimensions, frame rate, and assets.
- Treat a render warning as a defect unless the limitation is explicitly
  accepted and documented.
- Do not claim visual quality from a single thumbnail; inspect multiple frames,
  transitions, alpha, and out-of-bounds content.