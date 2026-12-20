#!/usr/bin/env bash
# Run a Wayland GUI command inside a completely isolated headless Wayland session
# (mutter --headless + nested niri) inside a private XDG_RUNTIME_DIR and D-Bus
# session. Never touches the user's real desktop, sockets, or input devices.
#
# Usage:
#   ./run_in_isolated_wayland.sh [options] -- <command> [args...]
#
# Options:
#   --out <path>           Capture PNG screenshot via grim to <path>
#   --delay-secs <secs>    Seconds to wait before screenshot & shutdown (default: 2)
#   --timeout <secs>       Max seconds to allow the app to run (default: 30)
#   --log <path>           Log app stdout/stderr to <path>
#                          (default: <script-dir>/logs/app-<pid>.log)
#   --size <WxH>           Outer virtual monitor size (default: 1280x720)
#   --wayland-info <path>  Save wayland-info output for the isolated session
#   -h, --help             Show this help message

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT_PNG=""
DELAY_SECS="2"
TIMEOUT_SECS="30"
APP_LOG="${SCRIPT_DIR}/logs/app-$$.log"
SIZE="1280x720"
WAYLAND_INFO_OUT=""

usage() {
  sed -n '2,18p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

while [ $# -gt 0 ]; do
  case "$1" in
    --out)
      OUT_PNG="$2"; shift 2 ;;
    --delay-secs)
      DELAY_SECS="$2"; shift 2 ;;
    --timeout)
      TIMEOUT_SECS="$2"; shift 2 ;;
    --log)
      APP_LOG="$2"; shift 2 ;;
    --size)
      SIZE="$2"; shift 2 ;;
    --wayland-info)
      WAYLAND_INFO_OUT="$2"; shift 2 ;;
    -h|--help)
      usage; exit 0 ;;
    --)
      shift; break ;;
    *)
      break ;;
  esac
done

if [ $# -eq 0 ]; then
  echo "Error: missing command to run." >&2
  usage >&2
  exit 2
fi

for tool in mutter niri dbus-run-session grim timeout; do
  if ! command -v "${tool}" >/dev/null 2>&1; then
    echo "Error: required tool '${tool}' not found in PATH." >&2
    exit 1
  fi
done

if [ -n "${WAYLAND_INFO_OUT}" ] && ! command -v wayland-info >/dev/null 2>&1; then
  echo "Error: --wayland-info requested, but 'wayland-info' not found." >&2
  exit 1
fi

ORIG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
if [ ! -d "${ORIG_RUNTIME_DIR}" ]; then
  echo "Error: XDG_RUNTIME_DIR '${ORIG_RUNTIME_DIR}' does not exist." >&2
  exit 1
fi

mkdir -p "$(dirname "${APP_LOG}")"
if [ -n "${OUT_PNG}" ]; then
  mkdir -p "$(dirname "${OUT_PNG}")"
fi
if [ -n "${WAYLAND_INFO_OUT}" ]; then
  mkdir -p "$(dirname "${WAYLAND_INFO_OUT}")"
fi

# Short private runtime dir so Unix domain socket paths stay well under 108 bytes.
PRIV_RT="$(mktemp -d "${ORIG_RUNTIME_DIR}/lwl.XXXXXX")"
chmod 700 "${PRIV_RT}"

OUTER_SOCK="lynx-test-$$"
NIRI_CFG="${PRIV_RT}/niri.kdl"
MUTTER_LOG="${PRIV_RT}/mutter.log"
NIRI_LOG="${PRIV_RT}/niri.log"
cat > "${NIRI_CFG}" <<'EOF'
hotkey-overlay {
    skip-at-startup
}
xwayland-satellite {
    off
}
prefer-no-csd
EOF

cleanup_outer() {
  if [ -d "${PRIV_RT}/gvfs" ]; then
    fusermount3 -u "${PRIV_RT}/gvfs" 2>/dev/null || umount "${PRIV_RT}/gvfs" 2>/dev/null || true
  fi
  rm -rf "${PRIV_RT}"
}
trap cleanup_outer EXIT INT TERM

# Preserve only safe non-IPC environment variables; drop all desktop/display IPC vars.
ENV_ARGS=(
  "HOME=${HOME}"
  "USER=${USER:-$(id -un)}"
  "LOGNAME=${LOGNAME:-$(id -un)}"
  "PATH=${PATH}"
  "XDG_RUNTIME_DIR=${PRIV_RT}"
  "LANG=${LANG:-C.UTF-8}"
  "GIO_USE_VFS=local"
  "GVFS_DISABLE_FUSE=1"
  "LYNX_OUT_PNG=${OUT_PNG}"
  "LYNX_DELAY_SECS=${DELAY_SECS}"
  "LYNX_TIMEOUT_SECS=${TIMEOUT_SECS}"
  "LYNX_APP_LOG=${APP_LOG}"
  "LYNX_SIZE=${SIZE}"
  "LYNX_WAYLAND_INFO_OUT=${WAYLAND_INFO_OUT}"
  "LYNX_OUTER_SOCK=${OUTER_SOCK}"
  "LYNX_ORIG_RUNTIME_DIR=${ORIG_RUNTIME_DIR}"
  "LYNX_NIRI_CFG=${NIRI_CFG}"
  "LYNX_MUTTER_LOG=${MUTTER_LOG}"
  "LYNX_NIRI_LOG=${NIRI_LOG}"
)

# Pass through selected harmless runtime/debug vars if present.
for var in LC_ALL LC_CTYPE RUST_LOG RUST_BACKTRACE NO_COLOR XDG_DATA_DIRS XDG_CONFIG_DIRS; do
  if [ -n "${!var:-}" ]; then
    ENV_ARGS+=("${var}=${!var}")
  fi
done
while IFS='=' read -r k v; do
  case "${k}" in
    LYNX_*|WGPU_*|LIBGL_*|MESA_*|FONTCONFIG_*)
      # Avoid overriding our own LYNX_* control variables.
      case "${k}" in
        LYNX_OUT_PNG|LYNX_DELAY_SECS|LYNX_TIMEOUT_SECS|LYNX_APP_LOG|LYNX_SIZE|LYNX_WAYLAND_INFO_OUT|LYNX_OUTER_SOCK|LYNX_ORIG_RUNTIME_DIR|LYNX_NIRI_CFG|LYNX_MUTTER_LOG|LYNX_NIRI_LOG)
          ;;
        *)
          ENV_ARGS+=("${k}=${v}") ;;
      esac
      ;;
  esac
done < <(env)

# Execute the isolated session inside a fresh D-Bus session bus.
env -i "${ENV_ARGS[@]}" dbus-run-session -- bash -c '
  set -euo pipefail

  APP_PID=""
  NIRI_PID=""
  OUTER_PID=""

  cleanup() {
    local rc=$?
    set +e
    if [ -n "${APP_PID}" ] && kill -0 "${APP_PID}" 2>/dev/null; then
      kill -TERM "${APP_PID}" 2>/dev/null
      for _ in $(seq 1 20); do
        kill -0 "${APP_PID}" 2>/dev/null || break
        sleep 0.1
      done
      kill -KILL "${APP_PID}" 2>/dev/null
      wait "${APP_PID}" 2>/dev/null
    fi
    if [ -n "${NIRI_PID}" ] && kill -0 "${NIRI_PID}" 2>/dev/null; then
      kill -TERM "${NIRI_PID}" 2>/dev/null
      wait "${NIRI_PID}" 2>/dev/null
    fi
    if [ -n "${OUTER_PID}" ] && kill -0 "${OUTER_PID}" 2>/dev/null; then
      kill -TERM "${OUTER_PID}" 2>/dev/null
      wait "${OUTER_PID}" 2>/dev/null
    fi
    exit "${rc}"
  }
  trap cleanup EXIT INT TERM

  # Hard safety check: runtime dir must be private and distinct from the real desktop.
  if [ "${XDG_RUNTIME_DIR}" = "${LYNX_ORIG_RUNTIME_DIR}" ]; then
    echo "SAFETY ABORT: XDG_RUNTIME_DIR matches host runtime dir!" >&2
    exit 99
  fi

  # 1. Start headless outer Mutter display server.
  mutter --headless --no-x11 --virtual-monitor "${LYNX_SIZE}" \
    --wayland-display "${LYNX_OUTER_SOCK}" \
    >"${LYNX_MUTTER_LOG}" 2>&1 &
  OUTER_PID=$!

  for _ in $(seq 1 100); do
    [ -S "${XDG_RUNTIME_DIR}/${LYNX_OUTER_SOCK}" ] && break
    if ! kill -0 "${OUTER_PID}" 2>/dev/null; then
      echo "Error: headless mutter exited unexpectedly:" >&2
      cat "${LYNX_MUTTER_LOG}" >&2
      exit 1
    fi
    sleep 0.05
  done
  if [ ! -S "${XDG_RUNTIME_DIR}/${LYNX_OUTER_SOCK}" ]; then
    echo "Error: timed out waiting for outer socket ${XDG_RUNTIME_DIR}/${LYNX_OUTER_SOCK}" >&2
    cat "${LYNX_MUTTER_LOG}" >&2
    exit 1
  fi

  # 2. Start nested niri compositor on top of headless mutter.
  WAYLAND_DISPLAY="${LYNX_OUTER_SOCK}" \
    niri -c "${LYNX_NIRI_CFG}" \
    >"${LYNX_NIRI_LOG}" 2>&1 &
  NIRI_PID=$!

  NIRI_SOCK=""
  NIRI_IPC=""
  for _ in $(seq 1 100); do
    s="$(ls -1 "${XDG_RUNTIME_DIR}" | grep -E "^wayland-[0-9]+$" | head -n1 || true)"
    ipc="$(ls -1 "${XDG_RUNTIME_DIR}" | grep -E "^niri\.wayland-[0-9]+\.[0-9]+\.sock$" | head -n1 || true)"
    if [ -n "${s}" ] && [ -S "${XDG_RUNTIME_DIR}/${s}" ] && [ -n "${ipc}" ] && [ -S "${XDG_RUNTIME_DIR}/${ipc}" ]; then
      NIRI_SOCK="${s}"
      NIRI_IPC="${ipc}"
      break
    fi
    if ! kill -0 "${NIRI_PID}" 2>/dev/null; then
      echo "Error: nested niri exited unexpectedly:" >&2
      cat "${LYNX_NIRI_LOG}" >&2
      exit 1
    fi
    sleep 0.05
  done
  if [ -z "${NIRI_SOCK}" ]; then
    echo "Error: timed out waiting for nested niri socket" >&2
    cat "${LYNX_NIRI_LOG}" >&2
    exit 1
  fi

  # Export ONLY the isolated nested session sockets.
  unset DISPLAY WAYLAND_SOCKET SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE UWSM_WAIT_VARNAMES UWSM_FINALIZE_VARNAMES
  export WAYLAND_DISPLAY="${NIRI_SOCK}"
  export NIRI_SOCKET="${XDG_RUNTIME_DIR}/${NIRI_IPC}"

  # Final socket isolation assertion before running any client or capture tool.
  if [ ! -S "${XDG_RUNTIME_DIR}/${WAYLAND_DISPLAY}" ]; then
    echo "SAFETY ABORT: isolated WAYLAND_DISPLAY socket missing!" >&2
    exit 99
  fi

  # Let niri finish its first frame / output registration.
  sleep 0.3

  if [ -n "${LYNX_WAYLAND_INFO_OUT}" ]; then
    wayland-info >"${LYNX_WAYLAND_INFO_OUT}" 2>&1
  fi

  # 3. Run the target app under timeout, logging stdout/stderr.
  echo "[isolated-wayland] WAYLAND_DISPLAY=${WAYLAND_DISPLAY} XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR} NIRI_SOCKET=${NIRI_SOCKET}"
  echo "[isolated-wayland] Log: ${LYNX_APP_LOG}"

  timeout -k 3 "${LYNX_TIMEOUT_SECS}" "$@" >"${LYNX_APP_LOG}" 2>&1 &
  APP_PID=$!

  sleep "${LYNX_DELAY_SECS}"

  # 4. Capture screenshot via grim if requested.
  if [ -n "${LYNX_OUT_PNG}" ]; then
    if grim "${LYNX_OUT_PNG}"; then
      echo "[isolated-wayland] Screenshot saved: ${LYNX_OUT_PNG}"
    else
      echo "[isolated-wayland] Warning: grim screenshot failed (exit $?)" >&2
      exit 1
    fi
  fi

  # Check if app already exited with an error before we stop it.
  if ! kill -0 "${APP_PID}" 2>/dev/null; then
    wait "${APP_PID}"
    APP_RC=$?
    APP_PID=""
    echo "[isolated-wayland] App exited with status ${APP_RC}"
    exit "${APP_RC}"
  fi

  echo "[isolated-wayland] Stopping app (pid ${APP_PID}) and tearing down session."
' -- "$@"
