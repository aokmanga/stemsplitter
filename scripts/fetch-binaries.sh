#!/bin/bash
# Scarica ffmpeg, ffprobe e yt-dlp (versioni statiche, per Mac Apple Silicon)
# in src-tauri/bin/ con il nome richiesto da Tauri (externalBin).
# Da lanciare UNA VOLTA prima di `npx tauri dev` o `npx tauri build`.
set -e
cd "$(dirname "$0")/.."
TRIPLE="aarch64-apple-darwin"
DEST="src-tauri/bin"
mkdir -p "$DEST"
TMP="$(mktemp -d)"

for tool in ffmpeg ffprobe; do
  echo "⬇️  $tool"
  curl -fL "https://ffmpeg.martin-riedl.de/redirect/latest/macos/arm64/release/$tool.zip" -o "$TMP/$tool.zip"
  unzip -oq "$TMP/$tool.zip" -d "$TMP/$tool"
  cp "$TMP/$tool/$tool" "$DEST/$tool-$TRIPLE"
done

echo "⬇️  yt-dlp"
curl -fL "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos" -o "$DEST/yt-dlp-$TRIPLE"

chmod +x "$DEST"/*-"$TRIPLE"
# Toglie il blocco "scaricato da internet" (altrimenti macOS può bloccarli)
xattr -cr "$DEST" 2>/dev/null || true
rm -rf "$TMP"

echo ""
for f in "$DEST"/*-"$TRIPLE"; do echo "✅ $f"; done
"$DEST/ffmpeg-$TRIPLE" -version | head -1
"$DEST/yt-dlp-$TRIPLE" --version
