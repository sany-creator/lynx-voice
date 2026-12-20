#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BUILD_DIR="${SCRIPT_DIR}/build"

if [ ! -f "${BUILD_DIR}/fcitx5-lynxvoice.so" ] || [ ! -f "${BUILD_DIR}/lynxvoice.conf" ]; then
  echo "Build artifacts missing. Run:" >&2
  echo "  cmake -S \"${SCRIPT_DIR}\" -B \"${BUILD_DIR}\" -G Ninja && cmake --build \"${BUILD_DIR}\"" >&2
  exit 1
fi

LIB_DIR="${HOME}/.local/lib/fcitx5"
ADDON_DIR="${HOME}/.local/share/fcitx5/addon"
CONF_DIR="${HOME}/.config/fcitx5/conf"
CONF_FILE="${CONF_DIR}/lynxvoice.conf"

mkdir -p "${LIB_DIR}" "${ADDON_DIR}" "${CONF_DIR}"
install -m 755 "${BUILD_DIR}/fcitx5-lynxvoice.so" "${LIB_DIR}/fcitx5-lynxvoice.so"
install -m 644 "${BUILD_DIR}/lynxvoice.conf" "${ADDON_DIR}/lynxvoice.conf"

if [ ! -f "${CONF_FILE}" ]; then
  cat >"${CONF_FILE}" <<'EOF'
# LynxVoice Fcitx5 module configuration
# Default TriggerKey=F8 avoids conflicting with fcitx5-vinput (Control_R) or Pinyin (Shift).
# To switch to Control_R later (after disabling vinput's Control_R hotkey), set under [TriggerKey]:
#   0=Control_R
TriggerMode=Hold
SocketPath=
Engine=xasr
ShowPreedit=True

[TriggerKey]
0=F8
EOF
  echo "Created starter config: ${CONF_FILE}"
else
  echo "Keeping existing config: ${CONF_FILE}"
fi

echo "Installed:"
echo "  ${LIB_DIR}/fcitx5-lynxvoice.so"
echo "  ${ADDON_DIR}/lynxvoice.conf"
echo
echo "Next steps:"
echo "  1. Start voice-daemon in dry-run mode (so clipboard stays untouched):"
echo "       voice-daemon --engine xasr --commit dry-run --socket \"\${XDG_RUNTIME_DIR:-/tmp}/lynx-voice.sock\""
echo "  2. Reload fcitx5:"
echo "       fcitx5 -r"
echo "  3. Hold F8 to dictate (Escape cancels). To use Toggle mode, set TriggerMode=Toggle in ${CONF_FILE}."
