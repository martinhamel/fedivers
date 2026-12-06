#!/usr/bin/env bash
# Construit la PWA dans web-dist/pkg.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

build() {
  cd "$ROOT/crates/fedivers-web"
  wasm-pack build --target web --out-dir ../../web-dist/pkg --out-name fedivers_web --release
}

if command -v wasm-pack >/dev/null 2>&1; then
  build
else
  nix shell nixpkgs#wasm-pack nixpkgs#lld nixpkgs#binaryen -c bash -c     'cd "$0/crates/fedivers-web" && wasm-pack build --target web --out-dir ../../web-dist/pkg --out-name fedivers_web --release' "$ROOT"
fi

# Le service worker met en cache le shell. La version dérive du wasm produit :
# chaque build invalide l'ancien cache sans intervention manuelle.
version="$(sha256sum "$ROOT/web-dist/pkg/fedivers_web_bg.wasm" | cut -c1-12)"
sed "s/__VERSION__/$version/" "$ROOT/web-dist/sw.template.js" > "$ROOT/web-dist/sw.js"
echo "service worker : fedivers-shell-$version"
