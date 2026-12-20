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
TriggerMode=Hold
SocketPath=
Engine=auto
ShowPreedit=True

[TriggerKey]
0=F8
EOF
fi

echo "安装完成。运行 lynx-voice 启动，随时可通过 lynx-voice settings 修改快捷键。"
