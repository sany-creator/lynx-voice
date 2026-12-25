#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
TARGET_VD_BIN="${ROOT_DIR}/target/release/voice-daemon"
TARGET_VC_BIN="${ROOT_DIR}/target/release/voice-cli"
TARGET_UI_BIN="${ROOT_DIR}/target/release/lynx-voice-ui"
SOCK="${XDG_RUNTIME_DIR:-/tmp}/lynx-voice.sock"
LOG_DIR="${XDG_RUNTIME_DIR:-/tmp}/lynx-voice-logs"
COMMIT_MODE="dry-run"
IS_MAC=0
if [[ "$(uname -s)" == "Darwin" ]]; then
  COMMIT_MODE="mac"
  IS_MAC=1
fi
SDK_PLATFORM="linux"
SDK_LIB="liblynx.so"
if [[ "$(uname -s)" == "Darwin" ]]; then
  SDK_PLATFORM="macos"
  SDK_LIB="libLynx.dylib"
fi
SDK_DIR="${ROOT_DIR}/../lynx-rust/.deps/lynx-sdk/current/${SDK_PLATFORM}"
if [[ -f "${SDK_DIR}/${SDK_LIB}" ]]; then
  export LYNX_DYLIB_PATH="${LYNX_DYLIB_PATH:-${SDK_DIR}/${SDK_LIB}}"
  export LYNX_ICU_DATA_PATH="${LYNX_ICU_DATA_PATH:-${SDK_DIR}/icudtl.dat}"
fi
mkdir -p "${LOG_DIR}"

if [[ ! -x "${TARGET_VD_BIN}" || ! -x "${TARGET_VC_BIN}" || ! -x "${TARGET_UI_BIN}" ]]; then
  echo "Release binaries not found. Build first with:" >&2
  echo "  cargo build --release --workspace" >&2
  exit 1
fi

if (( IS_MAC )); then
  APP_DIR="${ROOT_DIR}/build/LynxVoice.app"
  BUNDLE_VD="${APP_DIR}/Contents/MacOS/voice-daemon"
  BUNDLE_VC="${APP_DIR}/Contents/MacOS/voice-cli"
  BUNDLE_UI="${APP_DIR}/Contents/MacOS/lynx-voice-ui"
  if [[ ! -x "${BUNDLE_VD}" || ! -x "${BUNDLE_VC}" || ! -x "${BUNDLE_UI}" \
    || "${TARGET_VD_BIN}" -nt "${BUNDLE_VD}" \
    || "${TARGET_VC_BIN}" -nt "${BUNDLE_VC}" \
    || "${TARGET_UI_BIN}" -nt "${BUNDLE_UI}" ]]; then
    "${ROOT_DIR}/scripts/build-macos-app.sh"
  fi
  VD_BIN="${BUNDLE_VD}"
  VC_BIN="${BUNDLE_VC}"
  UI_BIN="${BUNDLE_UI}"
else
  VD_BIN="${TARGET_VD_BIN}"
  VC_BIN="${TARGET_VC_BIN}"
  UI_BIN="${TARGET_UI_BIN}"
fi

if command -v systemctl >/dev/null 2>&1; then
  systemctl --user stop lynx-voice-pill lynx-voice-daemon >/dev/null 2>&1 || true
fi
pkill -TERM -x voice-daemon 2>/dev/null || true
pkill -TERM -x lynx-voice-ui 2>/dev/null || true
sleep 0.3
rm -f "${SOCK}"

spawn_daemon() {
  local unit="lynx-voice-daemon"
  local log_file="${LOG_DIR}/daemon.log"
  if (( IS_MAC )); then
    # Launch through LaunchServices so macOS attributes TCC permissions to
    # LynxVoice.app instead of the invoking shell/terminal.
    open -n -g "${APP_DIR}" \
      --stdout /dev/null \
      --stderr "${log_file}" \
      --env "PATH=${PATH}" \
      --env "HOME=${HOME}" \
      --args --engine doubao --commit "${COMMIT_MODE}" --socket "${SOCK}" --ui-bin "${UI_BIN}"
    return 0
  fi
  if command -v systemd-run >/dev/null 2>&1 && systemctl --user status >/dev/null 2>&1; then
    systemctl --user stop "${unit}" >/dev/null 2>&1 || true
    systemctl --user reset-failed "${unit}" >/dev/null 2>&1 || true
    local env_args=()
    for var in WAYLAND_DISPLAY DISPLAY XDG_RUNTIME_DIR XDG_SESSION_TYPE DBUS_SESSION_BUS_ADDRESS HOME PATH; do
      if [[ -n "${!var:-}" ]]; then
        env_args+=("--setenv=${var}=${!var}")
      fi
    done
    systemd-run --user --quiet --collect --unit="${unit}" \
      "${env_args[@]}" \
      --property="Restart=on-failure" \
      --property="RestartSec=1" \
      --property="StandardOutput=append:${log_file}" \
      --property="StandardError=append:${log_file}" \
      -- "${VD_BIN}" --engine doubao --commit "${COMMIT_MODE}" --socket "${SOCK}" --ui-bin "${UI_BIN}"
  else
    nohup "${VD_BIN}" --engine doubao --commit "${COMMIT_MODE}" --socket "${SOCK}" --ui-bin "${UI_BIN}" \
      >>"${log_file}" 2>&1 </dev/null &
  fi
}

: > "${LOG_DIR}/daemon.log"
spawn_daemon
READY=0
for _ in $(seq 1 50); do
  if "${VC_BIN}" --socket "${SOCK}" status 2>/dev/null | grep -q '"ev":"status"'; then
    READY=1
    break
  fi
  sleep 0.1
done
if [[ "${READY}" != "1" ]]; then
  echo "LynxVoice 启动失败，请运行 lynx-voice logs 查看原因。" >&2
  exit 1
fi

read_trigger_key() {
  local conf
  if [[ "$(uname -s)" == "Darwin" ]]; then
    conf="${HOME}/Library/Application Support/LynxVoice/lynxvoice.conf"
  else
    conf="${XDG_CONFIG_HOME:-${HOME}/.config}/fcitx5/conf/lynxvoice.conf"
  fi
  local raw=""
  if [[ -f "${conf}" ]]; then
    raw="$(awk -F= '
      /^\[/ { in_sec = ($0 == "[TriggerKey]"); next }
      in_sec && $1 ~ /^[[:space:]]*0[[:space:]]*$/ { gsub(/^[[:space:]]+|[[:space:]]+$/, "", $2); print $2; exit }
    ' "${conf}")"
  fi
  case "${raw}" in
    "" ) echo "F8" ;;
    Control_R) if [[ "$(uname -s)" == "Darwin" ]]; then echo "右 Control"; else echo "右 Ctrl"; fi ;;
    Control_L) if [[ "$(uname -s)" == "Darwin" ]]; then echo "左 Control"; else echo "左 Ctrl"; fi ;;
    Alt_R) if [[ "$(uname -s)" == "Darwin" ]]; then echo "右 Option"; else echo "右 Alt"; fi ;;
    Alt_L) if [[ "$(uname -s)" == "Darwin" ]]; then echo "左 Option"; else echo "左 Alt"; fi ;;
    Super_R) if [[ "$(uname -s)" == "Darwin" ]]; then echo "右 Command"; else echo "右 Super"; fi ;;
    Super_L) if [[ "$(uname -s)" == "Darwin" ]]; then echo "左 Command"; else echo "左 Super"; fi ;;
    Shift_R) echo "右 Shift" ;;
    Shift_L) echo "左 Shift" ;;
    *) echo "${raw}" ;;
  esac
}

HOTKEY="$(read_trigger_key)"
echo "LynxVoice 已启动，按 ${HOTKEY} 开始说话。"
