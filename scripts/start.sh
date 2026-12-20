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

pkill -TERM -x voice-daemon 2>/dev/null || true
pkill -TERM -x lynx-voice-ui 2>/dev/null || true
sleep 0.3
rm -f "${SOCK}"

nohup "${VD_BIN}" --engine xasr --commit dry-run --socket "${SOCK}" \
  >"${LOG_DIR}/daemon.log" 2>&1 </dev/null &
for _ in $(seq 1 80); do
  if "${VC_BIN}" --socket "${SOCK}" status 2>/dev/null | grep -q '"resident_xasr":true'; then
    break
  fi
  sleep 0.1
done

nohup "${UI_BIN}" --mode pill --transparent --anchor bottom --ipc "${SOCK}" \
  >"${LOG_DIR}/pill.log" 2>&1 </dev/null &

if [[ -f "${HOME}/.local/lib/fcitx5/fcitx5-lynxvoice.so" ]]; then
  nohup env FCITX_ADDON_DIRS="/usr/lib/fcitx5:${HOME}/.local/lib/fcitx5" \
    fcitx5 -r >"${LOG_DIR}/fcitx5.log" 2>&1 </dev/null &
fi

echo "LynxVoice 已启动："
echo "  - 任意输入框按住 F8 说话，松开直接上屏（Esc 取消）"
echo "  - 胶囊平时完全隐藏，说话时自动弹出，上屏后立即安静消失（仅出错时提示）"
echo "  - 日志目录：${LOG_DIR}"
