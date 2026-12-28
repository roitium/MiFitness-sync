#!/usr/bin/env bash
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO_ROOT="$(cd "$APP_DIR/../.." && pwd)"
OUT="${KAIRO_JNI_OUT:-$APP_DIR/app/build/generated/jniLibs}"
SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/sdk}}"
NDK_VERSION="${ANDROID_NDK_VERSION:-27.1.12297006}"
NDK="${ANDROID_NDK_HOME:-$SDK/ndk/$NDK_VERSION}"
export ANDROID_NDK_HOME="$NDK"
export ANDROID_NDK_ROOT="$NDK"

case "$(uname -s)" in
    Darwin) HOST_TAG="darwin-x86_64" ;;
    Linux) HOST_TAG="linux-x86_64" ;;
    *)
        echo "unsupported host for Android NDK: $(uname -s)" >&2
        exit 1
        ;;
esac

BIN="$NDK/toolchains/llvm/prebuilt/$HOST_TAG/bin"
if [[ ! -x "$BIN/aarch64-linux-android26-clang" ]]; then
    echo "Android NDK toolchain not found at $BIN" >&2
    exit 1
fi

build_abi() {
    local triple="$1"
    local abi="$2"
    local clang="$3"
    local env_name lower_name cc cxx ar
    env_name="$(printf '%s' "$triple" | tr '[:lower:]-' '[:upper:]_')"
    lower_name="$(printf '%s' "$triple" | tr '-' '_')"
    cc="$BIN/$clang"
    cxx="$BIN/${clang}++"
    ar="$BIN/llvm-ar"

    if ! rustup target list --installed | grep -qx "$triple"; then
        rustup target add "$triple"
    fi

    env \
        "CARGO_TARGET_${env_name}_LINKER=$cc" \
        "CC_${triple}=$cc" \
        "CC_${lower_name}=$cc" \
        "CXX_${triple}=$cxx" \
        "CXX_${lower_name}=$cxx" \
        "AR_${triple}=$ar" \
        "AR_${lower_name}=$ar" \
        cargo build \
        --manifest-path "$REPO_ROOT/Cargo.toml" \
        -p kairo-jni \
        --release \
        --target "$triple"

    mkdir -p "$OUT/$abi"
    cp "$REPO_ROOT/target/$triple/release/libkairo_jni.so" "$OUT/$abi/"
}

ABIS="${KAIRO_ANDROID_ABIS:-arm64-v8a,armeabi-v7a,x86_64}"
ABIS="${ABIS//,/ }"
rm -rf "$OUT"
mkdir -p "$OUT"
for abi in $ABIS; do
    case "$abi" in
        arm64-v8a)
            build_abi aarch64-linux-android arm64-v8a aarch64-linux-android26-clang
            ;;
        armeabi-v7a)
            build_abi armv7-linux-androideabi armeabi-v7a armv7a-linux-androideabi26-clang
            ;;
        x86_64)
            build_abi x86_64-linux-android x86_64 x86_64-linux-android26-clang
            ;;
        *)
            echo "unsupported Android ABI: $abi" >&2
            exit 1
            ;;
    esac
done
