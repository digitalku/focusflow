#!/bin/sh
# Builds crates/bridge for Android into app/src/main/jniLibs. Gradle runs it
# before every build; cargo does nothing when the Rust code has not changed.
#
# It needs the NDK and a Rust toolchain with the Android targets:
#   ANDROID_HOME         default ~/Android/Sdk (the newest NDK in it is used)
#   FOCUSFLOW_RUST_HOME  default ~/Android/rust, holding rustup/ and cargo/;
#                        set it to "" to use the cargo on PATH
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
sdk=${ANDROID_HOME:-$HOME/Android/Sdk}
ndk=${ANDROID_NDK_HOME:-$(ls -d "$sdk"/ndk/* 2>/dev/null | sort -V | tail -n 1)}
[ -n "$ndk" ] || { echo "build-native.sh: no NDK in $sdk/ndk" >&2; exit 1; }
bin="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
api=26 # minSdk

rust=${FOCUSFLOW_RUST_HOME-$HOME/Android/rust}
if [ -n "$rust" ]; then
  export RUSTUP_HOME="$rust/rustup" CARGO_HOME="$rust/cargo"
  PATH="$rust/cargo/bin:$PATH"
fi
# Apart from the desktop builds, which may use another rustc.
export CARGO_TARGET_DIR="$root/target/android"

toolchain() { # <rust target>
  export "CARGO_TARGET_$(echo "$1" | tr 'a-z-' 'A-Z_')_LINKER=$bin/$1$api-clang"
  export "CC_$(echo "$1" | tr - _)=$bin/$1$api-clang"
  export "AR_$(echo "$1" | tr - _)=$bin/llvm-ar"
}

install() { # <rust target> <Android ABI>
  mkdir -p "$here/app/src/main/jniLibs/$2"
  "$bin/llvm-strip" -o "$here/app/src/main/jniLibs/$2/libfocusflow_bridge.so" \
    "$CARGO_TARGET_DIR/$1/release/libfocusflow_bridge.so"
}

toolchain aarch64-linux-android
toolchain x86_64-linux-android
(cd "$root" && cargo build --release --locked -p focusflow-bridge \
  --target aarch64-linux-android --target x86_64-linux-android)
install aarch64-linux-android arm64-v8a
install x86_64-linux-android x86_64
