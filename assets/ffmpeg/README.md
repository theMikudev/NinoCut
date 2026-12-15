# Bundled FFmpeg sidecar

`ffmpeg-lgpl-win64.zip` contains an LGPL FFmpeg build for Windows x64:

- Source: BtbN FFmpeg-Builds, `ffmpeg-master-latest-win64-lgpl-shared`
  (`https://github.com/BtbN/FFmpeg-Builds`)
- Source offer: the build scripts, FFmpeg source, and license for this LGPL
  build are published in that repository; the source archive corresponding to
  `ffmpeg-master-latest-win64-lgpl-shared` is available there.
- License: GNU Lesser General Public License v3 (inside the zip as `LICENSE.txt`)
- SHA-256 of the zip: `7d26a3542624af55f526dffd6a798c8da450bd470f05fbb6c75a1006f2692979`
- Contents: `bin/ffmpeg.exe`, `bin/ffprobe.exe`, shared FFmpeg DLLs, license
- The archive also contains `bin/ffplay.exe`; the installer intentionally does
  not extract it because the engine does not use the player.

The installer extracts only `bin/*` next to the engine, skips `ffplay.exe`,
and writes the license as `FFMPEG-LICENSE.txt` plus this file as
`FFMPEG-SOURCE.txt` into the version directory. No runtime download is
performed. Replace this zip only with another LGPL-compatible build and update
the hash, license, and source-offer information.
