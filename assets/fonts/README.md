# Bundled fonts

`NotoSans-Regular.ttf` is Noto Sans Regular from the Noto Fonts project,
licensed under the SIL Open Font License 1.1. `OFL.txt` is the upstream license.

- Source: https://github.com/googlefonts/noto-fonts
- Runtime: the installer must copy this directory into the installation under
  `app/<version>/fonts/`; rendering prefers it over system fonts so reference
  output is deterministic across machines.

Do not replace these files with fonts that lack a redistributable license. A
bundled font must remain usable offline and its license must ship with it.
