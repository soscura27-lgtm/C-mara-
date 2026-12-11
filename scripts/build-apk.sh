#!/usr/bin/env bash
# Compila Lente y arma el APK firmado sin Gradle:
#   cargo (NDK) -> aapt2 (manifiesto y recursos) -> zip (lib nativa) -> zipalign -> apksigner
# Necesita: Rust con el destino aarch64-linux-android, Android SDK (build-tools y una plataforma)
# y el NDK. En GitHub Actions ya vienen instalados.
set -euo pipefail
cd "$(dirname "$0")/.."

SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
NDK="${ANDROID_NDK_HOME:-${ANDROID_NDK_LATEST_HOME:-}}"
if [[ -z "$NDK" && -n "$SDK" && -d "$SDK/ndk" ]]; then
  NDK="$SDK/ndk/$(ls "$SDK/ndk" | sort -V | tail -1)"
fi
[[ -d "$SDK" ]] || { echo "Falta el Android SDK (ANDROID_HOME)"; exit 1; }
[[ -d "$NDK" ]] || { echo "Falta el NDK (ANDROID_NDK_HOME)"; exit 1; }

MIN_SDK=30
TARGET_SDK=34
BT="$SDK/build-tools/$(ls "$SDK/build-tools" | grep -E '^[0-9]+\.[0-9]+\.[0-9]+$' | sort -V | tail -1)"
PLATFORM="$(ls -d "$SDK"/platforms/android-* | grep -E '/android-[0-9]+$' | sort -V | tail -1)"
JAR="$PLATFORM/android.jar"
TOOLCHAIN="$NDK/toolchains/llvm/prebuilt/linux-x86_64"

VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
IFS=. read -r MA MI PA <<<"$VERSION"
CODE=$((MA * 10000 + MI * 100 + PA))
OUT="build"
APK="$OUT/Lente-$VERSION.apk"

echo "==> Lente $VERSION (código $CODE)"
echo "    build-tools: $BT"
echo "    plataforma:  $PLATFORM"
echo "    NDK:         $NDK"

# 1) Biblioteca nativa
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TOOLCHAIN/bin/aarch64-linux-android${MIN_SDK}-clang"
export CC_aarch64_linux_android="$TOOLCHAIN/bin/aarch64-linux-android${MIN_SDK}-clang"
export AR_aarch64_linux_android="$TOOLCHAIN/bin/llvm-ar"
cargo build --release --target aarch64-linux-android --lib
SO="target/aarch64-linux-android/release/liblente.so"
"$TOOLCHAIN/bin/llvm-strip" --strip-unneeded "$SO" || true
ls -lh "$SO"

# 2) Manifiesto y recursos
rm -rf "$OUT" && mkdir -p "$OUT/lib/arm64-v8a"
"$BT/aapt2" compile --dir android/res -o "$OUT/res.zip"
"$BT/aapt2" link -o "$OUT/base.apk" \
  -I "$JAR" \
  --manifest android/AndroidManifest.xml \
  --min-sdk-version "$MIN_SDK" --target-sdk-version "$TARGET_SDK" \
  --version-code "$CODE" --version-name "$VERSION" \
  "$OUT/res.zip"

# 3) Biblioteca sin comprimir (se carga directo desde el APK)
cp "$SO" "$OUT/lib/arm64-v8a/liblente.so"
(cd "$OUT" && zip -q -0 -r base.apk lib)

# 4) Alinear a páginas de 16 KB (o 4 KB si las herramientas son viejas) y firmar siempre con la misma llave
if "$BT/zipalign" -P 16 -f 4 "$OUT/base.apk" "$OUT/aligned.apk" 2>/dev/null; then
  echo "    alineado a 16 KB"
else
  "$BT/zipalign" -p -f 4 "$OUT/base.apk" "$OUT/aligned.apk"
fi
"$BT/apksigner" sign \
  --ks android/lente.keystore --ks-key-alias lente \
  --ks-pass pass:lente-firma --key-pass pass:lente-firma \
  --out "$APK" "$OUT/aligned.apk"
"$BT/apksigner" verify --print-certs "$APK" | head -3
"$BT/zipalign" -c -P 16 4 "$APK" >/dev/null 2>&1 || "$BT/zipalign" -c -p 4 "$APK"
"$BT/aapt2" dump badging "$APK" | head -4
ls -lh "$APK"
echo "==> Listo: $APK"
