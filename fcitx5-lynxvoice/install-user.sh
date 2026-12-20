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
ENV_DIR="${HOME}/.config/environment.d"
ENV_FILE="${ENV_DIR}/lynx-voice.conf"

mkdir -p "${LIB_DIR}" "${ADDON_DIR}" "${CONF_DIR}" "${ENV_DIR}"
install -m 755 "${BUILD_DIR}/fcitx5-lynxvoice.so" "${LIB_DIR}/fcitx5-lynxvoice.so"
install -m 644 "${BUILD_DIR}/lynxvoice.conf" "${ADDON_DIR}/lynxvoice.conf"

cat >"${ENV_FILE}" <<'EOF'
# Load user-local fcitx5 addons (such as fcitx5-lynxvoice.so) from the normal
# desktop fcitx5 process without requiring LynxVoice to manage fcitx5.
FCITX_ADDON_DIRS=/usr/lib/fcitx5:${HOME}/.local/lib/fcitx5
EOF

if [ ! -f "${CONF_FILE}" ]; then
  cat >"${CONF_FILE}" <<'EOF'
TriggerMode=Hold
SocketPath=
Engine=doubao
ShowPreedit=True

[TriggerKey]
0=F8
EOF
fi

if command -v systemctl >/dev/null 2>&1 && systemctl --user status >/dev/null 2>&1; then
  systemctl --user daemon-reload >/dev/null 2>&1 || true
fi

echo "安装完成。运行 lynx-voice 启动后台服务（重新登录或重载 fcitx5 后自动加载插件）。"
