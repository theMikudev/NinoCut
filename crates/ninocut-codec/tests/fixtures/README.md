# Test fixtures

## `tiny.ogg`

- Source: original synthetic test audio generated for NinoCut with
  `ffmpeg`/libvorbis from the expression
  `0.4*sin(2*PI*440*t)|0.3*sin(2*PI*660*t)` at 44,100 Hz stereo for 0.25 s.
  It contains no third-party audio or copyrighted sample material and is
  committed as project test data under the repository MIT license.
- Format: Ogg Vorbis I, 44,100 Hz, 2 channels, 11,025 sample frames (250 ms),
  final EOS page granule position 11025.
- SHA-256: 09B881626F6012AD043ED27B24111A584E3A3FF12B0F93257886F8800CCC7AA9
- Purpose: deterministic offline Vorbis decode and probe fixture.
