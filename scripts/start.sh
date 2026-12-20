#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
VD_BIN="${ROOT_DIR}/target/release/voice-daemon"
VC_BIN="${ROOT_DIR}/target/release/voice-cli"
UI_BIN="${ROOT_DIR}/target/release/lynx-voice-ui"
SOCK="${XDG_RUNTIME_DIR:-/tmp}/lynx-voice.sock"
LOG_DIR="${XDG_RUNTIME_DIR:-/tmp}/lynx-voice-logs"
mkdir -p "${LOG_DIR}"

if [[ ! -x "${VD_BIN}" || ! -x "${UI_BIN}" ]]; then
  echo "Release binaries not found. Build first with:" >&2
  echo "  cargo build --release --workspace" >&2
  exit 1
fi

if command -v systemctl >/dev/null 2>&1; then
  systemctl --user stop lynx-voice-pill lynx-voice-daemon >/dev/null 2>&1 || true
fi
pkill -TERM -x voice-daemon 2>/dev/null || true
pkill -TERM -x lynx-voice-ui 2>/dev/null || true
sleep 0.3
rm -f "${SOCK}"

spawn_detached() {
  local unit="$1"
  local log_file="$2"
  local restart_policy="$3"
  shift 3
  if command -v systemd-run >/dev/null 2>&1 && systemctl --user status >/dev/null 2>&1; then
    systemctl --user stop "${unit}" >/dev/null 2>&1 || true
    systemctl --user reset-failed "${unit}" >/dev/null 2>&1 || true
    local env_args=()
    for var in WAYLAND_DISPLAY DISPLAY XDG_RUNTIME_DIR XDG_SESSION_TYPE DBUS_SESSION_BUS_ADDRESS HOME PATH FCITX_ADDON_DIRS; do
      if [[ -n "${!var:-}" ]]; then
        env_args+=("--setenv=${var}=${!var}")
      fi
    done
    local restart_args=()
    if [[ -n "${restart_policy}" ]]; then
      restart_args+=("--property=Restart=${restart_policy}" "--property=RestartSec=1")
    fi
    systemd-run --user --quiet --collect --unit="${unit}" \
      "${env_args[@]}" \
      "${restart_args[@]}" \
      --property="StandardOutput=append:${log_file}" \
      --property="StandardError=append:${log_file}" \
      -- "$@"
  else
    nohup "$@" >>"${log_file}" 2>&1 </dev/null &
  fi
}

: > "${LOG_DIR}/daemon.log"
: > "${LOG_DIR}/pill.log"
spawn_detached "lynx-voice-daemon" "${LOG_DIR}/daemon.log" "always" \
  "${VD_BIN}" --engine doubao --commit dry-run --socket "${SOCK}"
for _ in $(seq 1 50); do
  if "${VC_BIN}" --socket "${SOCK}" status 2>/dev/null | grep -q '"ev":"status"'; then
    break
  fi
  sleep 0.1
done

spawn_detached "lynx-voice-pill" "${LOG_DIR}/pill.log" "" \
  "${UI_BIN}" --mode pill --transparent --anchor bottom --ipc "${SOCK}"

if [[ -f "${HOME}/.local/lib/fcitx5/fcitx5-lynxvoice.so" ]]; then
  : > "${LOG_DIR}/fcitx5.log"
  FCITX_ADDON_DIRS="/usr/lib/fcitx5:${HOME}/.local/lib/fcitx5" \
    spawn_detached "lynx-voice-fcitx5" "${LOG_DIR}/fcitx5.log" "" fcitx5 -r
else
  echo "提示：尚未安装 Fcitx5 插件（运行 ./fcitx5-lynxvoice/install-user.sh）" >&2
fi

read_trigger_key() {
  local conf="${XDG_CONFIG_HOME:-${HOME}/.config}/fcitx5/conf/lynxvoice.conf"
  local raw=""
  if [[ -f "${conf}" ]]; then
    raw="$(awk -F= '
      /^\[/ { in_sec = ($0 == "[TriggerKey]"); next }
      in_sec && $1 ~ /^[[:space:]]*0[[:space:]]*$/ { gsub(/^[[:space:]]+|[[:space:]]+$/, "", $2); print $2; exit }
    ' "${conf}")"
  fi
  case "${raw}" in
    "" ) echo "F8" ;;
    Control_R) echo "右 Ctrl" ;;
    Control_L) echo "左 Ctrl" ;;
    Alt_R) echo "右 Alt" ;;
    Alt_L) echo "左 Alt" ;;
    Super_R) echo "右 Super" ;;
    Super_L) echo "左 Super" ;;
    Shift_R) echo "右 Shift" ;;
    Shift_L) echo "左 Shift" ;;
    *) echo "${raw}" ;;
  esac
}

HOTKEY="$(read_trigger_key)"
echo "LynxVoice 已启动，按 ${HOTKEY} 开始说话。"
