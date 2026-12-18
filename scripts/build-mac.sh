#!/usr/bin/env bash
# Builds Live Captions for macOS (Apple Silicon): dist-installers/Live Captions_<version>_aarch64.dmg
#
#   bash scripts/build-mac.sh            # build
#   bash scripts/build-mac.sh --install  # build and copy the app to /Applications
#
# Installs what is missing: Xcode Command Line Tools (asks), Rust (rustup), Node.js (via Homebrew).
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

if [ "$(uname -s)" != "Darwin" ]; then
  echo "This script is for macOS." >&2
  exit 1
fi

# 1. Toolchain -----------------------------------------------------------------
if ! xcode-select -p >/dev/null 2>&1; then
  echo "Installing Xcode Command Line Tools (a system dialog will open)..."
  xcode-select --install || true
  echo "Re-run this script when the installation has finished."
  exit 1
fi

if ! command -v cargo >/dev/null 2>&1; then
  if [ -x "$HOME/.cargo/bin/cargo" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
  else
    echo "Installing Rust..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    export PATH="$HOME/.cargo/bin:$PATH"
  fi
fi

if ! command -v npm >/dev/null 2>&1; then
  if command -v brew >/dev/null 2>&1; then
    echo "Installing Node.js..."
    brew install node
  else
    echo "Node.js is missing. Install it from https://nodejs.org (LTS) or install Homebrew, then re-run." >&2
    exit 1
  fi
fi

echo "cargo: $(cargo --version)"
echo "node:  $(node --version)"

# 2. Models --------------------------------------------------------------------
bash "$root/scripts/download-models.sh"

# 3. Build ---------------------------------------------------------------------
npm install --prefer-offline --no-audit --no-fund
npm run tauri build -- --bundles app,dmg

bundle="$root/src-tauri/target/release/bundle"
dmg="$(ls -t "$bundle"/dmg/*.dmg | head -1)"
app="$(ls -dt "$bundle"/macos/*.app | head -1)"
mkdir -p "$root/dist-installers"
cp -f "$dmg" "$root/dist-installers/"
echo
echo "App:  $app"
echo "DMG:  $root/dist-installers/$(basename "$dmg")"

if [ "${1:-}" = "--install" ]; then
  rm -rf "/Applications/Live Captions.app"
  cp -R "$app" /Applications/
  echo "Installed to /Applications/Live Captions.app"
fi

cat <<'EOF'

First launch on macOS:
  - Allow "Microphone" when asked (for the Microphone source).
  - For "System audio", allow Live Captions in
    System Settings > Privacy & Security > Screen & System Audio Recording
    (section "System Audio Recording Only"), then press Start again.
EOF
