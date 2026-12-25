#!/usr/bin/env bash
set -euo pipefail

SOCK="${XDG_RUNTIME_DIR:-/tmp}/lynx-voice.sock"
if command -v systemctl >/dev/null 2>&1; then
  # Stop legacy lynx-voice-pill unit if left over from earlier versions.
  systemctl --user stop lynx-voice-daemon lynx-voice-pill >/dev/null 2>&1 || true
fi
pkill -TERM -x voice-daemon 2>/dev/null || true
pkill -TERM -x lynx-voice-ui 2>/dev/null || true
for _ in $(seq 1 30); do
  if ! pgrep -x voice-daemon >/dev/null 2>&1 && ! pgrep -x lynx-voice-ui >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done
pkill -KILL -x voice-daemon 2>/dev/null || true
pkill -KILL -x lynx-voice-ui 2>/dev/null || true
rm -f "${SOCK}"
echo "LynxVoice 已停止"
