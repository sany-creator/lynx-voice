# fcitx5-lynxvoice

Minimal C++20 `fcitx5` Module addon that connects to the resident `lynx-voice` app over a non-blocking Unix domain socket inside `fcitx::Instance::eventLoop()` (no extra threads, no Qt/DBus/curl/onnx dependencies).

## Behavior

- **TriggerKey** (default `F8`, configurable in `~/.config/fcitx5/conf/lynxvoice.conf`): avoids conflicting with `fcitx5-vinput`'s `Control_R` and Pinyin's `Shift`.
- **TriggerMode**: `Hold` (default: press = `start`, release = `stop`) or `Toggle` (press toggles `start`/`stop`). `Escape` while recording sends `cancel` and clears preedit.
- **SocketPath**: empty by default → `$XDG_RUNTIME_DIR/lynx-voice.sock` (fallback `/tmp/lynx-voice.sock`). Auto-reconnects on EOF/error with bounded backoff (0.5s → 5s). The plugin calls `lynx-voice ensure` to start the resident app when needed.
- **Engine**: default `doubao`.
- **ShowPreedit**: default `true`. Uses `setClientPreedit` with `TextFormatFlag::Underline` when the focused app supports `CapabilityFlag::Preedit`, otherwise falls back to panel `setPreedit`.
- **Final commit**: clears preedit and calls `ic->commitString(text)` once — zero backspace hacks, handles two-pass rewrites cleanly.
- **Non-fatal fallback notices** (`ev: "error"` with non-empty `fallback`) are logged without aborting the active session. Fatal errors, `FocusOut`, `Deactivate`, and disconnect clear preedit and release the `TrackableObjectReference<InputContext>`.

## Build & Test

```bash
cmake -S . -B build -G Ninja
cmake --build build
ctest --test-dir build --output-on-failure
```

- `test_ndjson`: unit tests for command encoding, all NDJSON event types, UTF-8/CJK/`\uXXXX`/surrogate pairs, malformed lines, and `LineBuffer` partial reads.
- `test_e2e`: isolated headless `fcitx::Instance` E2E test loading `fcitx5-lynxvoice.so`, `testfrontend`, and `testim` against a local NDJSON socket (client preedit, panel fallback, Escape cancel, final commit, and non-fatal fallback notice).

## Install (User-Local)

```bash
./install-user.sh
```

Installs:
- `~/.local/lib/fcitx5/fcitx5-lynxvoice.so`
- `~/.local/share/fcitx5/addon/lynxvoice.conf`
- starter `~/.config/fcitx5/conf/lynxvoice.conf` (if absent)

Then start the resident app with `--commit dry-run` (so the `fcitx5` addon owns text commitment and your clipboard stays untouched) and reload `fcitx5`:

```bash
# Background service; Linux defaults to dry-run commit mode.
../target/release/lynx-voice
fcitx5 -r
```

To debug the resident process in the foreground instead:

```bash
../target/release/lynx-voice serve --engine doubao --commit dry-run
```

To switch from `F8` to `Control_R` later, disable `fcitx5-vinput`'s `Control_R` hotkey first, then set:

```ini
[TriggerKey]
0=Control_R
```

in `~/.config/fcitx5/conf/lynxvoice.conf` and run `fcitx5 -r`.
