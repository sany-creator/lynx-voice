#!/usr/bin/env bash
# Builds a self-contained macOS application bundle under build/LynxVoice.app.
# Newer macOS versions require an app bundle (not a bare CLI binary) for
# Accessibility and Microphone TCC permissions.
# The fallback local signing identity/password below are for local development
# only; set LYNX_SIGN_IDENTITY for distribution builds.
set -euo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
APP_DIR="${ROOT_DIR}/build/LynxVoice.app"
CONTENTS="${APP_DIR}/Contents"
MACOS_DIR="${CONTENTS}/MacOS"
FRAMEWORKS_DIR="${CONTENTS}/Frameworks"
RESOURCES_DIR="${CONTENTS}/Resources"

if [[ ! -x "${ROOT_DIR}/target/release/lynx-voice" ]]; then
  echo "找不到发布版程序 lynx-voice，请先运行：cargo build --release --workspace" >&2
  exit 1
fi

rm -rf "${APP_DIR}"
mkdir -p "${MACOS_DIR}" "${FRAMEWORKS_DIR}" "${RESOURCES_DIR}"

cp "${ROOT_DIR}/target/release/lynx-voice" "${MACOS_DIR}/lynx-voice"
chmod 755 "${MACOS_DIR}/lynx-voice"

SDK_DIR="${LYNX_SDK_DIR:-}"
if [[ -z "${SDK_DIR}" ]]; then
  sdk_lib="$(find "${ROOT_DIR}/target/release/build" -path "*/lynx-host-*/out/lynx-sdk/*/libLynx.dylib" -print -quit 2>/dev/null || true)"
  if [[ -n "${sdk_lib}" ]]; then
    SDK_DIR="$(dirname "${sdk_lib}")"
  fi
fi
if [[ -z "${SDK_DIR}" || ! -f "${SDK_DIR}/libLynx.dylib" ]]; then
  echo "找不到 lynx-host 下载的 macOS SDK（libLynx.dylib）；可通过 LYNX_SDK_DIR 指定" >&2
  exit 1
fi
cp "${SDK_DIR}/libLynx.dylib" "${FRAMEWORKS_DIR}/libLynx.dylib"
if [[ -f "${SDK_DIR}/icudtl.dat" ]]; then
  cp "${SDK_DIR}/icudtl.dat" "${RESOURCES_DIR}/icudtl.dat"
fi

cat >"${CONTENTS}/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>zh_CN</string>
  <key>CFBundleExecutable</key>
  <string>lynx-voice</string>
  <key>CFBundleIdentifier</key>
  <string>com.lynxvoice.app</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>LynxVoice</string>
  <key>CFBundleDisplayName</key>
  <string>LynxVoice</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>0.1.0</string>
  <key>CFBundleVersion</key>
  <string>0.1.0</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>LynxVoice 需要使用麦克风将语音转成文字。</string>
</dict>
</plist>
EOF

sign_app() {
  if [[ -n "${LYNX_SIGN_IDENTITY:-}" ]]; then
    codesign --force --deep --sign "${LYNX_SIGN_IDENTITY}" \
      --identifier com.lynxvoice.app "${APP_DIR}" >/dev/null
    return 0
  fi

  local sign_dir="${LYNX_SIGN_DIR:-${HOME}/Library/Application Support/LynxVoice/macos-signing}"
  local keychain="${sign_dir}/signing.keychain-db"
  local password="lynxvoice-local"
  local identity="LynxVoice Local"

  if [[ ! -f "${keychain}" ]]; then
    mkdir -p "${sign_dir}"
    chmod 700 "${sign_dir}"
    local tmp_dir
    tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/lynxvoice-sign.XXXXXX")"
    trap 'rm -rf -- "${tmp_dir}"' RETURN
    openssl req -x509 -newkey rsa:2048 \
      -keyout "${tmp_dir}/key.pem" -out "${tmp_dir}/cert.pem" \
      -days 3650 -nodes -subj "/CN=${identity}" \
      -addext "keyUsage=critical,digitalSignature" \
      -addext "extendedKeyUsage=critical,codeSigning" \
      -addext "basicConstraints=critical,CA:FALSE" >/dev/null 2>&1
    openssl pkcs12 -export \
      -out "${tmp_dir}/identity.p12" \
      -inkey "${tmp_dir}/key.pem" -in "${tmp_dir}/cert.pem" \
      -passout "pass:${password}" >/dev/null 2>&1
    security create-keychain -p "${password}" "${keychain}" >/dev/null
    security unlock-keychain -p "${password}" "${keychain}" >/dev/null
    security set-keychain-settings -lut 21600 "${keychain}" >/dev/null
    security import "${tmp_dir}/identity.p12" -k "${keychain}" \
      -P "${password}" -T /usr/bin/codesign >/dev/null
    security set-key-partition-list -S apple-tool:,apple:,codesign: \
      -s -k "${password}" "${keychain}" >/dev/null
    rm -rf -- "${tmp_dir}"
    trap - RETURN
  fi

  security unlock-keychain -p "${password}" "${keychain}" >/dev/null
  codesign --force --deep --sign "${identity}" \
    --keychain "${keychain}" \
    --identifier com.lynxvoice.app "${APP_DIR}" >/dev/null
}

sign_app
codesign --verify --deep --strict "${APP_DIR}" >/dev/null

if [[ ! -x "${MACOS_DIR}/lynx-voice" || ! -f "${CONTENTS}/Info.plist" ]]; then
  echo "LynxVoice.app 生成失败" >&2
  exit 1
fi
