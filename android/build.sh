#!/usr/bin/env bash
# Builds the Android app: the Rust library for arm64 (cargo-ndk) into app/src/main/jniLibs,
# then the APK with Gradle.  Needs ANDROID_HOME (SDK with the NDK named in app/build.gradle),
# JAVA_HOME (JDK 17+), cargo-ndk, and the aarch64-linux-android Rust target.
#   android/build.sh [release|debug]   -> prints the APK's path
# The RC3_* variables (app/build.gradle) name the package, version and signing key.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
kind="${1:-release}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/${RC3_NDK_VERSION:-30.0.16248370}}"
cd "$here/.."
cargo ndk -t arm64-v8a -P 26 -o "$here/app/src/main/jniLibs" build --release -p war3-android ${RC3_CARGO_FEATURES:+--features "$RC3_CARGO_FEATURES"} >&2
cd "$here"
./gradlew --quiet "$([ "$kind" = debug ] && echo assembleDebug || echo assembleRelease)" >&2
ls "$here/app/build/outputs/apk/$kind/"*.apk | head -1
