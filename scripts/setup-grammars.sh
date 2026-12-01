#!/usr/bin/env bash
set -euo pipefail

# Locate or install Helix tree-sitter grammars used by `ptc-kit outline` and symbol-scoped `patch`.

find_grammars_dir() {
  local candidates=(
    "${PTC_KIT_GRAMMARS:-}/grammars"
    "${PTC_KIT_GRAMMARS:-}"
    "${HELIX_RUNTIME:-}/grammars"
    "/usr/local/bin/runtime/grammars"
    "/opt/homebrew/opt/helix/libexec/runtime/grammars"
    "/usr/local/opt/helix/libexec/runtime/grammars"
    "/opt/homebrew/share/helix/runtime/grammars"
    "/usr/local/share/helix/runtime/grammars"
    "/usr/share/helix/runtime/grammars"
    "/usr/lib/helix/runtime/grammars"
    "${HOME}/.config/helix/runtime/grammars"
    "${HOME}/.local/share/helix/runtime/grammars"
  )
  for dir in "${candidates[@]}"; do
    if [[ -n "$dir" && -d "$dir" ]] && [[ -f "$dir/rust.so" || -f "$dir/rust.dylib" ]]; then
      printf "%s" "$dir"
      return 0
    fi
  done
  return 1
}

GRAMMARS_DIR="$(find_grammars_dir || true)"
if [[ -z "$GRAMMARS_DIR" ]]; then
  echo "[dsh-ptc-kit] Helix tree-sitter grammars not found; installing helix..."
  if [[ "$(uname -s)" == "Darwin" ]] && command -v brew >/dev/null 2>&1; then
    brew install helix
  elif command -v pacman >/dev/null 2>&1; then
    sudo pacman -S --needed --noconfirm helix
  elif command -v dnf >/dev/null 2>&1; then
    sudo dnf install -y helix
  elif command -v apt-get >/dev/null 2>&1; then
    sudo apt-get update && sudo apt-get install -y helix
  else
    echo "[dsh-ptc-kit] ERROR: install Helix manually or set PTC_KIT_GRAMMARS." >&2
    exit 1
  fi
  GRAMMARS_DIR="$(find_grammars_dir || true)"
fi

if [[ -z "$GRAMMARS_DIR" ]]; then
  echo "[dsh-ptc-kit] ERROR: Helix grammars directory still not found." >&2
  exit 1
fi

echo "[dsh-ptc-kit] Using tree-sitter grammars: $GRAMMARS_DIR"
