#!/usr/bin/env bash
# One-time, development-time download of a whisper.cpp model into ./models.
# This is the ONLY networked step; the app itself never touches the network.
#
# Usage: scripts/download-model.sh [base.en|tiny.en|small.en|...]
set -euo pipefail

name="${1:-base.en}"
dir="$(cd "$(dirname "$0")/.." && pwd)/models"
file="$dir/ggml-$name.bin"
url="https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-$name.bin"

# SHA-1 checksums published by whisper.cpp (models/README.md).
case "$name" in
  tiny.en)  sha1=c78c86eb1a8faa21b369bcd33207cc90d64ae9df ;;
  base.en)  sha1=137c40403d78fd54d454da0f9bd998f78703390c ;;
  small.en) sha1=db8a495a91d927739e50b3fc1cc4c6b8f6c2d022 ;;
  *)        sha1="" ;;
esac

if [[ -f "$file" ]]; then echo "Already present: $file"; exit 0; fi
mkdir -p "$dir"
curl --fail --location --progress-bar --output "$file.part" "$url"
if [[ -n "$sha1" ]]; then
  actual="$(shasum -a 1 "$file.part" | cut -d' ' -f1)"
  [[ "$actual" == "$sha1" ]] || { rm -f "$file.part"; echo "Checksum mismatch for $name" >&2; exit 1; }
else
  echo "No known checksum for '$name'; skipping verification." >&2
fi
mv "$file.part" "$file"
echo "Saved $file"
