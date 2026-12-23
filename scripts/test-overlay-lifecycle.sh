#!/usr/bin/env bash
set -euo pipefail

# Regression test for resident transparent layer-shell pill lifecycle in an
# isolated headless niri session (never touches the user's real desktop).
# Asserts:
#   1. Zero Wayland / lynx-host errors in pill log
#   2. Across initial show, hide, rapid taps, cancel, and subsequent shows,
#      `niri msg layers` keeps `lynx-voice-ui` on `Overlay layer` (never
#      demoted to `Background layer` after unmap/remap!)
#   3. Rendered PNG bytes differ meaningfully between hidden and shown states.

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
VD_BIN="${ROOT_DIR}/target/release/voice-daemon"
VC_BIN="${ROOT_DIR}/target/release/voice-cli"
UI_BIN="${ROOT_DIR}/target/release/lynx-voice-ui"

if [[ ! -x "${VD_BIN}" || ! -x "${VC_BIN}" || ! -x "${UI_BIN}" ]]; then
  echo "Release binaries missing; run: cargo build --release --workspace" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/lv-e2e.XXXXXX")"
SOCK="${TMP_DIR}/d.sock"
DPID=""
cleanup() {
  local rc=$?
  if (( rc != 0 )) && [[ -f "${TMP_DIR}/ui.log" ]]; then
    echo "--- ui.log ---" >&2
    cat "${TMP_DIR}/ui.log" >&2 || true
  fi
  if [[ -n "${DPID}" ]]; then
    kill "${DPID}" 2>/dev/null || true
    wait "${DPID}" 2>/dev/null || true
  fi
  rm -rf "${TMP_DIR}"
}
trap cleanup EXIT

"${VD_BIN}" --engine mock --commit dry-run --no-ui --socket "${SOCK}" >"${TMP_DIR}/daemon.log" 2>&1 &
DPID=$!
for _ in $(seq 1 40); do
  [[ -S "${SOCK}" ]] && break
  sleep 0.05
done
[[ -S "${SOCK}" ]] || { echo "daemon socket not created" >&2; exit 1; }

"${ROOT_DIR}/scripts/run-in-isolated-wayland.sh" \
  --log "${TMP_DIR}/ui.log" \
  --delay-secs 15 \
  -- bash -euo pipefail -c '
    SOCK="$1"; TMP_DIR="$2"; VC="$3"; UI="$4"

    assert_overlay_layer() {
      local label="$1"
      local layers
      layers="$(niri msg layers)"
      if ! printf "%s\n" "${layers}" | awk "
        /Overlay layer:/ { in_ov=1; next }
        /layer:/ { in_ov=0 }
        in_ov && /Namespace: \"lynx-voice-ui\"/ { found=1 }
        END { exit(found ? 0 : 1) }
      "; then
        echo "FAIL [${label}]: lynx-voice-ui is NOT on Overlay layer!" >&2
        printf "%s\n" "${layers}" >&2
        exit 1
      fi
      echo "PASS [${label}]: Overlay layer verified"
    }

    "${UI}" --mode pill --transparent --anchor bottom --ipc "${SOCK}" >"${TMP_DIR}/pill.log" 2>&1 &
    UPID=$!
    trap "kill ${UPID} 2>/dev/null || true; wait ${UPID} 2>/dev/null || true" EXIT

    sleep 1.0
    grim "${TMP_DIR}/00-hidden.png"
    assert_overlay_layer "initial-hidden"

    # Show 1
    "${VC}" --socket "${SOCK}" start >/dev/null
    sleep 0.8
    assert_overlay_layer "show-1"
    grim "${TMP_DIR}/01-show1.png"

    # Hide 1
    "${VC}" --socket "${SOCK}" stop >/dev/null
    sleep 0.8
    grim "${TMP_DIR}/02-hide1.png"
    # niri resets the layer while unmapped. Check pixels here and layer on remap.
    cmp "${TMP_DIR}/00-hidden.png" "${TMP_DIR}/02-hide1.png"

    # Rapid taps + 20ms too_short
    for _ in 1 2 3; do
      "${VC}" --socket "${SOCK}" start >/dev/null
      sleep 0.25
      "${VC}" --socket "${SOCK}" stop >/dev/null
      sleep 0.20
    done
    "${VC}" --socket "${SOCK}" start >/dev/null
    sleep 0.02
    "${VC}" --socket "${SOCK}" stop >/dev/null
    sleep 0.20

    # Show 2 after rapid hide/show cycles
    "${VC}" --socket "${SOCK}" start >/dev/null
    sleep 0.8
    assert_overlay_layer "show-2-after-rapid"
    grim "${TMP_DIR}/03-show2.png"

    # Interrupt the 150ms exit; the old timer must not hide Show 3.
    "${VC}" --socket "${SOCK}" cancel >/dev/null
    sleep 0.06
    assert_overlay_layer "during-exit"
    "${VC}" --socket "${SOCK}" start >/dev/null
    sleep 0.8
    assert_overlay_layer "show-3-after-cancel"
    grim "${TMP_DIR}/04-show3.png"
    "${VC}" --socket "${SOCK}" stop >/dev/null
    sleep 0.4

    if [[ -s "${TMP_DIR}/pill.log" ]]; then
      echo "FAIL: unexpected pill.log output:" >&2
      cat "${TMP_DIR}/pill.log" >&2
      exit 1
    fi
    echo "PASS: pill.log has 0 protocol/runtime errors"

    h_bytes="$(wc -c < "${TMP_DIR}/00-hidden.png")"
    for f in 01-show1.png 03-show2.png 04-show3.png; do
      s_bytes="$(wc -c < "${TMP_DIR}/${f}")"
      if (( s_bytes <= h_bytes + 1500 )); then
        echo "FAIL: ${f} (${s_bytes}B) looks unrendered vs hidden (${h_bytes}B)" >&2
        exit 1
      fi
      echo "PASS: ${f} rendered (${s_bytes}B vs hidden ${h_bytes}B)"
    done

    # A crashed indicator must recover without restarting the recording service.
    kill "$UPID"
    wait "$UPID" || true
    trap - EXIT
    "$5" --engine mock --commit dry-run --socket "${TMP_DIR}/supervised.sock" --ui-bin "$UI" >"${TMP_DIR}/supervised.log" 2>&1 &
    supervisor=$!
    trap "kill $supervisor; wait $supervisor || true" EXIT
    sleep 0.6
    assert_overlay_layer "supervised"
    kill -KILL "$(pgrep -P "$supervisor" -x lynx-voice-ui)"
    sleep 1.6
    assert_overlay_layer "recovered"
    "${VC}" --socket "${TMP_DIR}/supervised.sock" status >/dev/null
    test ! -s "${XDG_RUNTIME_DIR}/lynx-voice-logs/pill.log"
  ' _ "${SOCK}" "${TMP_DIR}" "${VC_BIN}" "${UI_BIN}" "${VD_BIN}"

cat "${TMP_DIR}/ui.log" || true
echo "ALL OVERLAY LIFECYCLE CHECKS PASSED"
