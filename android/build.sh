#!/usr/bin/env bash
# Builds the Rust library, its Kotlin bindings and the debug APK.
# Run from anywhere: nix develop path:android -c android/build.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(dirname "$here")"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$here/build/cargo}"
gen="$here/app/build/lim"
abis="${ABIS:-arm64-v8a}"

cd "$root"
rm -rf "$gen"
mkdir -p "$gen/jniLibs" "$gen/kotlin"
targets=()
for abi in $abis; do targets+=(-t "$abi"); done
# The phone downloads it, so this build is for size; the computer's is not.
CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  cargo ndk "${targets[@]}" --platform 28 -o "$gen/jniLibs" build --release -p lim-ffi

# The bindings are read from a host build, which still has its symbols.
cargo build -p lim-ffi
host="$CARGO_TARGET_DIR/debug/liblim_ffi.so"
[ -e "$host" ] || host="$CARGO_TARGET_DIR/debug/liblim_ffi.dylib"
cargo run -p lim-ffi --features bindgen --bin uniffi-bindgen -- \
  generate --library "$host" --language kotlin --no-format --out-dir "$gen/kotlin"

cd "$here"
gradle --no-daemon "${@:-testDebugUnitTest}" assembleDebug
echo "$here/app/build/outputs/apk/debug/app-debug.apk"
