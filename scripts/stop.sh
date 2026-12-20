#!/usr/bin/env bash
set -euo pipefail

SOCK="${XDG_RUNTIME_DIR:-/tmp}/lynx-voice.sock"
if command -v systemctl >/dev/null 2>&1; then
  systemctl --user stop lynx-voice-pill lynx-voice-daemon >/dev/null 2>&1 || true
fi
pkill -TERM -x lynx-voice-ui 2>/dev/null || true
pkill -TERM -x voice-daemon 2>/dev/null || true
rm -f "${SOCK}"
echo "LynxVoice 已停止"
