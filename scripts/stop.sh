#!/usr/bin/env bash
set -euo pipefail

SOCK="${XDG_RUNTIME_DIR:-/tmp}/lynx-voice.sock"
if command -v systemctl >/dev/null 2>&1; then
  # Stop legacy lynx-voice-pill unit if left over from earlier versions.
  systemctl --user stop lynx-voice-daemon lynx-voice-pill >/dev/null 2>&1 || true
fi
pkill -TERM -x voice-daemon 2>/dev/null || true
sleep 0.2
rm -f "${SOCK}"
echo "LynxVoice 已停止"
