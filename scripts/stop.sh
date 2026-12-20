#!/usr/bin/env bash
set -euo pipefail

SOCK="${XDG_RUNTIME_DIR:-/tmp}/lynx-voice.sock"
pkill -TERM -x lynx-voice-ui 2>/dev/null || true
pkill -TERM -x voice-daemon 2>/dev/null || true
rm -f "${SOCK}"
echo "LynxVoice daemon and pill stopped."
