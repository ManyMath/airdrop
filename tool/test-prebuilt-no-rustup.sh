#!/usr/bin/env bash
# Verify that airdrop_dart can run its complete test suite from a prebuilt
# native library without invoking rustup.
set -euo pipefail

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
package_root="$repo_root/packages/airdrop_dart"
dart_bin=${DART_BIN:-}
prebuilt=${1:-}

if [[ -z "$dart_bin" ]]; then
  dart_bin=$(command -v dart || true)
fi
if [[ -z "$dart_bin" || ! -x "$dart_bin" ]]; then
  echo 'Set DART_BIN to an executable Dart SDK binary.' >&2
  exit 2
fi
if [[ -z "$prebuilt" || ! -f "$prebuilt" ]]; then
  echo 'Pass libairdrop_cli as argument 1.' >&2
  exit 2
fi

dart_bin=$(realpath "$dart_bin")
prebuilt=$(realpath "$prebuilt")
sentinel_dir=$(mktemp -d)
case "$(uname -m)" in
  x86_64|amd64) target_arch=x64 ;;
  aarch64|arm64) target_arch=arm64 ;;
  *)
    echo "Unsupported Linux architecture: $(uname -m)" >&2
    exit 2
    ;;
esac
prebuilt_dir="$repo_root/.dart_tool/prebuilt/linux_$target_arch"
staged_lib="$prebuilt_dir/libairdrop_cli.so"
staged_by_script=false

cleanup() {
  rm -rf -- "$sentinel_dir"
  if [[ "$staged_by_script" == true ]]; then
    rm -f -- "$staged_lib"
    rmdir --ignore-fail-on-non-empty "$prebuilt_dir" 2>/dev/null || true
    rmdir --ignore-fail-on-non-empty "${prebuilt_dir%/*}" 2>/dev/null || true
  fi
}
trap cleanup EXIT

if [[ -e "$staged_lib" || -L "$staged_lib" ]]; then
  if [[ $(realpath "$staged_lib") != "$prebuilt" ]]; then
    echo "Refusing to replace existing prebuilt asset: $staged_lib" >&2
    exit 2
  fi
else
  mkdir -p "$prebuilt_dir"
  ln -s "$prebuilt" "$staged_lib"
  staged_by_script=true
fi

# If the hook regresses and calls rustup, fail with a recognizable status
# instead of silently using a developer installation elsewhere on PATH.
printf '%s\n' '#!/bin/sh' \
  'echo "ERROR: build hook invoked rustup in prebuilt mode" >&2' \
  'exit 97' >"$sentinel_dir/rustup"
chmod +x "$sentinel_dir/rustup"
printf '%s\n' '#!/bin/sh' \
  'echo "ERROR: build hook invoked cargo in prebuilt mode" >&2' \
  'exit 98' >"$sentinel_dir/cargo"
chmod +x "$sentinel_dir/cargo"
ln -s "$dart_bin" "$sentinel_dir/dart"

cd "$package_root"
env \
  PATH="$sentinel_dir:/usr/bin:/bin" \
  dart test -r expanded

