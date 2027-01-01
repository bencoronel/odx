#!/usr/bin/env bash
# Draws every Odx icon: an open ring with a dot crossing it. Needs rsvg-convert. Run it after changing a shape or colour.
set -euo pipefail
cd "$(dirname "$0")/../apps/desktop/src-tauri/icons"

# draw <file> <tile> <ring> <dot>: for 48 px and up.
draw() {
  cat > "$1.svg" <<SVG
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96"><rect width="96" height="96" rx="22" fill="$2"/><path d="M69 32A27 27 0 1 0 69 64" fill="none" stroke="$3" stroke-width="13" stroke-linecap="round"/><circle cx="72" cy="48" r="9" fill="$4"/></svg>
SVG
}
# small <file> <tile> <ring> <dot> <dot radius>: for the tray, the title bar and 32 px; thicker, and filling the tile.
small() {
  cat > "$1.svg" <<SVG
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96"><rect width="96" height="96" rx="20" fill="$2"/><path d="M70 25A32 32 0 1 0 70 71" fill="none" stroke="$3" stroke-width="16" stroke-linecap="round"/><circle cx="74" cy="48" r="$5" fill="$4"/></svg>
SVG
}
png() { rsvg-convert -w "$3" -h "$3" "$1.svg" -o "$2.png"; }

dark=#1a2230 violet=#8a72ff red=#ff3b3b
draw icon $dark $violet '#fff'
small small $dark $violet '#fff' 12
small tray-alert $dark $violet $red 18
# Dev builds: teal, far from the red of the alert.
draw icon-dev '#0b2c33' '#35c9c3' '#fff'
small small-dev '#0b2c33' '#35c9c3' '#fff' 12
small tray-alert-dev '#0b2c33' '#35c9c3' $red 18

png icon icon 512
png icon 256x256 256
png icon 128x128 128
png icon 64x64 64
png small 32x32 32
png icon-dev icon-dev 512
png small tray 64
png small-dev tray-dev 64
png tray-alert tray-alert 64
png tray-alert-dev tray-alert-dev 64
rm icon-dev.svg tray-alert.svg tray-alert-dev.svg
