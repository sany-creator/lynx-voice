# `voice-daemon` End-to-End Verification Results

> 历史记录：以下数据来自早期三二进制结构（`voice-daemon` / `voice-cli` / `lynx-voice-ui`）。现行 Linux/macOS 入口为统一的 `lynx-voice`。

**Date:** 2026-12-19  
**Host:** Linux, AMD Ryzen 7 5800X, PipeWire 1.6.11  
**Runtime:** `libsherpa-onnx-c-api.so` **1.13.8** (`sha1=11afbd00`), `num_threads=2`, `tail_pad_ms=800` (12,800 zero `f32` samples before `InputFinished()`)  
**Model:** `x-asr-960ms-streaming-zipformer-transducer-zh-en-punct-int8`  
**Commit Router:** `dry-run` (desktop clipboard untouched; zero GUI windows opened)

## Release Binaries

| Binary | Path | Size |
| :--- | :--- | ---: |
| `voice-daemon` | `target/release/voice-daemon` | `722,656` bytes (~706 KB) |
| `voice-cli` | `target/release/voice-cli` | `571,072` bytes (~558 KB) |

Dependencies (offline-locked, 14 total crates in `Cargo.lock`): `libloading 0.8.9`, `serde 1.0`, `serde_json 1.0` + `std`.

## Build & Check Summary

- `cargo test --offline`: **15 passed, 0 failed** (pre-roll 2s wrap-around, SPSC threaded zero-loss, protocol serde, mock 2-pass timeline, WAV metadata-chunk loader & padding, RMS/VAD, cloud pool state machine, commit dry-run).
- `cargo clippy --offline --all-targets -- -D warnings`: **0 warnings**.
- `cargo build --offline --release`: succeeded in **4.43s**.
- ABI layout verified via `gcc` probe against `asr-bench/sherpa-c-api-1.13.8.h` and locked with compile-time `size_of` / `offset_of!` assertions in `src/asr/xasr.rs`.

## Real `x-asr-960ms` E2E Results (Resident Pre-warm: `1,958.2ms`)

### 1. Fast-Feed All 4 WAVs (`pace=0.0`, `tail_pad_ms=800`)

| WAV | Audio Dur | Cold Start | End→Final | RTF | Partials | Untruncated Check | Final Text |
| :--- | ---: | ---: | ---: | ---: | ---: | :---: | :--- |
| `0.wav` | 10,053ms | `0.48ms` | `26.88ms` | `0.0294` | 8 | PASS (`是星期三`) | `昨天是 Monday， today is 礼拜二， the day after tomorrow 是星期三` |
| `1.wav` | 5,100ms | `0.38ms` | `27.20ms` | `0.0317` | 4 | PASS (`什么意思啊`) | `这是第一种， 第二种叫呃与 always， always 什么意思啊` |
| `2.wav` | 4,690ms | `0.38ms` | `26.91ms` | `0.0284` | 4 | PASS (`平凡的`) | `就是平凡的啊， 不认识记下来， frequently 平凡的` |
| `3.wav` | 8,830ms | `0.38ms` | `0.76ms` | `0.0268` | 6 | PASS (`写上去`) | `第一句是个什么时态？ 加了 e s 是一般现代时， 对， 我们把它食材写上去` |

### 2. Real-Time 1.0× Pacing (`2.wav`, `chunk_ms=20`, `lead=100ms`, `trail=200ms`, `tail_pad=800ms`)

- **Wall time:** `5,004.0ms` (exact 1.0× pace over 4,990ms padded audio)
- **Cold start:** `0.37ms` (resident reused)
- **TTFP:** `1,127.2ms`
- **End→Final:** `1.03ms`
- **Partials / Audio levels:** `5` partials, `250` `audio_level` events
- **Untruncated:** PASS (`就是平凡的啊， 不认识记下来， frequently 平凡的`)

### 3. Back-to-Back Burst (3× `2.wav`, Resident Reuse)

| Iteration | Cold Start | End→Final | Wall Time | Untruncated |
| :---: | ---: | ---: | ---: | :---: |
| 1 | `0.500ms` | `29.97ms` | `155.2ms` | PASS |
| 2 | `0.413ms` | `27.95ms` | `149.9ms` | PASS |
| 3 | `0.361ms` | `27.11ms` | `156.4ms` | PASS |

Total start overhead across 3 consecutive calls: **`1.274ms`** (target: `<5ms` per call; baseline VInput was `757.8ms`).

### 4. Mock 2-Pass Replay & Multi-Client Broadcast Stress Check

- `mock` replay of `2.wav`: `4` pass-1 partials → pass-2 final `"这个是频繁的啊，不认识记下来，frequently，频繁的。"`.
- Passive healthy `voice-cli watch` client received **9/9** `final` events (`ff-0.wav` .. `mock-check`).
- A deliberately stalled `voice-cli watch` client (stdout pipe never drained) was attached simultaneously throughout the entire run and caused **zero** blocking of the ASR worker or healthy clients.
- Daemon shut down cleanly (`exit_code=0`, socket removed, no lingering processes).

## Defect Caught & Fixed During E2E

The initial synchronous `Broadcaster::broadcast` blocked the ASR worker thread once a passive `watch` client's 64 KB OS pipe buffer filled up (`audio_level` events). Replaced with per-client bounded `mpsc::sync_channel(4096)` + writer thread in `src/daemon.rs` using non-blocking `try_send` (dropping `audio_level` telemetry when a slow client backs up, never stalling capture/ASR).

## Raw Logs

- `e2e_results.json` (captured during initial scratch E2E run)
- `e2e_daemon.log` (captured during initial scratch E2E run)
