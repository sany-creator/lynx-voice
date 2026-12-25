#!/usr/bin/env bash
set -euo pipefail

# Regression test for the unified resident pill lifecycle in an isolated
# headless niri session (never touches the user's real desktop).
# Asserts:
#   1. Zero Wayland / lynx-host errors in the service log
#   2. Across initial show, hide, rapid taps, cancel, and subsequent shows,
#      `niri msg layers` keeps `lynx-voice` on `Overlay layer` (never
#      demoted to `Background layer` after unmap/remap!)
#   3. Rendered PNG bytes differ meaningfully between hidden and shown states.
#   4. `lynx-voice stop` shuts down the combined process and removes the socket.

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
BIN="${ROOT_DIR}/target/release/lynx-voice"

if [[ ! -x "${BIN}" ]]; then
  echo "Release binary missing; run: cargo build --release --workspace" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/lv-e2e.XXXXXX")"
SOCK="${TMP_DIR}/d.sock"
cleanup() {
  local rc=$?
  if (( rc != 0 )) && [[ -f "${TMP_DIR}/ui.log" ]]; then
    echo "--- ui.log ---" >&2
    cat "${TMP_DIR}/ui.log" >&2 || true
  fi
  rm -rf "${TMP_DIR}"
}
trap cleanup EXIT

"${ROOT_DIR}/scripts/run-in-isolated-wayland.sh" \
  --log "${TMP_DIR}/ui.log" \
  --delay-secs 8 \
  -- bash -euo pipefail -c '
    BIN="$1"; SOCK="$2"; TMP_DIR="$3"

    ctl() {
      "${BIN}" --socket "${SOCK}" ctl "$@"
    }

    assert_overlay_layer() {
      local label="$1"
      local layers
      layers="$(niri msg layers)"
      if ! printf "%s\n" "${layers}" | awk "
        /Overlay layer:/ { in_ov=1; next }
        /layer:/ { in_ov=0 }
        in_ov && /Namespace: \"lynx-voice\"/ { found=1 }
        END { exit(found ? 0 : 1) }
      "; then
        echo "FAIL [${label}]: lynx-voice is NOT on Overlay layer!" >&2
        printf "%s\n" "${layers}" >&2
        exit 1
      fi
      echo "PASS [${label}]: Overlay layer verified"
    }

    mkdir -p "${TMP_DIR}/bin"
    cat > "${TMP_DIR}/bin/pw-record" <<'PY'
#!/usr/bin/env python3
import sys, time
chunk = bytes(640)
while True:
    sys.stdout.buffer.write(chunk)
    sys.stdout.buffer.flush()
    time.sleep(0.02)
PY
    chmod +x "${TMP_DIR}/bin/pw-record"
    PATH="${TMP_DIR}/bin:${PATH}" "${BIN}" --socket "${SOCK}" serve --engine mock --commit dry-run >"${TMP_DIR}/service.log" 2>&1 &
    UPID=$!
    trap "kill ${UPID} 2>/dev/null || true; wait ${UPID} 2>/dev/null || true" EXIT
    for _ in $(seq 1 60); do
      [[ -S "${SOCK}" ]] && break
      sleep 0.05
    done
    [[ -S "${SOCK}" ]] || { echo "service socket not created" >&2; exit 1; }

    sleep 0.8
    grim "${TMP_DIR}/00-hidden.png"
    assert_overlay_layer "initial-hidden"

    # Show 1
    ctl start >/dev/null
    sleep 0.8
    assert_overlay_layer "show-1"
    grim "${TMP_DIR}/01-show1.png"

    # Hide 1
    ctl stop >/dev/null
    sleep 0.8
    grim "${TMP_DIR}/02-hide1.png"
    # niri resets the layer while unmapped. Check pixels here and layer on remap.
    cmp "${TMP_DIR}/00-hidden.png" "${TMP_DIR}/02-hide1.png"

    # Rapid taps + 20ms too_short
    for _ in 1 2 3; do
      ctl start >/dev/null
      sleep 0.25
      ctl stop >/dev/null
      sleep 0.20
    done
    ctl start >/dev/null
    sleep 0.02
    ctl stop >/dev/null
    sleep 0.20

    # Show 2 after rapid hide/show cycles
    ctl start >/dev/null
    sleep 0.8
    assert_overlay_layer "show-2-after-rapid"
    grim "${TMP_DIR}/03-show2.png"

    # Interrupt the 150ms exit; the old timer must not hide Show 3.
    ctl cancel >/dev/null
    sleep 0.06
    assert_overlay_layer "during-exit"
    ctl start >/dev/null
    sleep 0.8
    assert_overlay_layer "show-3-after-cancel"
    grim "${TMP_DIR}/04-show3.png"
    ctl stop >/dev/null
    sleep 0.4

    if grep -Eq "panicked|fatal|\\[lynx-host\\]|thread .* panicked" "${TMP_DIR}/service.log"; then
      echo "FAIL: unexpected service errors:" >&2
      cat "${TMP_DIR}/service.log" >&2
      exit 1
    fi
    echo "PASS: service log has 0 protocol/runtime errors"

    h_bytes="$(wc -c < "${TMP_DIR}/00-hidden.png")"
    for f in 01-show1.png 03-show2.png 04-show3.png; do
      s_bytes="$(wc -c < "${TMP_DIR}/${f}")"
      if (( s_bytes <= h_bytes + 1500 )); then
        echo "FAIL: ${f} (${s_bytes}B) looks unrendered vs hidden (${h_bytes}B)" >&2
        exit 1
      fi
      echo "PASS: ${f} rendered (${s_bytes}B vs hidden ${h_bytes}B)"
    done

    "${BIN}" --socket "${SOCK}" stop >/dev/null
    wait "${UPID}"
    trap - EXIT
    test ! -e "${SOCK}"
    echo "PASS: unified service exited cleanly"
  ' _ "${BIN}" "${SOCK}" "${TMP_DIR}"

cat "${TMP_DIR}/ui.log" || true
echo "ALL OVERLAY LIFECYCLE CHECKS PASSED"
