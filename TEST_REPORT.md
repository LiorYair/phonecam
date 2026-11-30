# 🧪 Test Report: PhoneCam 2.0

[← Back to README](README.md)

## Windows USB / preview fork verification — November 30, 2026

Base: upstream `563daa5db6fdba400041f6c2753dfd5505933187`. Branch: `fix/windows-usb-preview-controls` in `LiorYair/phonecam`.

### Automated checks in this change

| Check | Result |
|:--|:--|
| `cargo test --locked --manifest-path server/Cargo.toml` | 19 passed: ADB parser/selection/ownership/reprobe/failures, real subprocess timeout, H.264/HEVC keyframe CSD, existing protocol/TLS and NV12 tests |
| `cargo test --locked --manifest-path desktop/src-tauri/Cargo.toml` | 2 passed: event snapshot retention and clearing old session state |
| `cd desktop; npm test` (Node 24) | 4 passed: preview packets, event sequence/startup races, UTF-8 sources |
| `npm run check` | 0 errors, 0 warnings |
| `npm run build` | Passed |
| `vcam/build.bat`, `tests/native.bat` | DLL built; 1,000 COM lifetime/format/validation/unload cycles passed |
| `cargo build --locked --release --manifest-path desktop/src-tauri/Cargo.toml` | Windows production executable compiled |

Chromium browser checks used mocked Tauri events, not a phone: unauthorized USB instructions, automatic-connect invoking `{address: null}`, controls appearing with HELLO and recovering after disconnect, queued controls cancelled on disconnect, failed control sends displayed, and missing WebCodecs displayed after a keyframe. At 980×640 after fonts loaded, the preview stayed at 586×466 across checked reconnect/error states; opening/closing Settings at 1180×760 preserved its 786×586 rectangle. Test tabs were closed after each check.

The preview fix is supported by source and byte-level regression tests: native decoding added CONFIG codec setup bytes to keyframes, while the old WebCodecs route omitted them. Both routes now share preparation. This does **not** establish that the user's black preview had only this cause. RTSS injection and HEVC/WebView2 support remain possible runtime causes. Controls recovery fixes retained event history, startup ordering and stale state; individual controls still depend on phone capabilities.

### Not verified / follow-up

- No physical phone, USB cable, Samsung camera, OBS capture or real WebView2 playback was exercised. Test initial authorization, revoke/reauthorize, unplug/replug, Wi-Fi fallback/return to USB, and manual address pins on the actual setup.
- Confirm H.264/HEVC preview after hide/show, lens/resolution changes, and RTSS exclusion where applicable. Compare OBS and preview orientation separately; upstream issue #2 is not claimed fixed.
- CLI console-close cleanup is best effort. Forced termination/crashes can leave an ADB forward until ADB/device restart; normal desktop Exit removes the app-owned rule. ADB is not bundled.
- Architecture graph refresh was attempted with `scripts/graft-build.ps1 -NoPrune`; Docker Desktop's Linux engine was unavailable. No generated graph was published.
- `npm audit` reports two pre-existing high-severity dependency findings (`vite` and `source-map-js`). Dependency versions were not changed by this fix.
- No Android source was changed, and the APK was not rebuilt.

## Historical upstream hardware report (not rerun for this fork)

**Date:** September 23, 2026
**Phone:** Nothing Phone (1) (A063), Snapdragon 778G+, Android 15
**PC:** Windows 11 x64, NVIDIA GPU

All results below were measured on this real hardware.

## Stream quality

| Check | Result |
|:--|:--|
| 1080p30 H.264, USB | ✅ 30.01 fps, frame intervals 33.3 ms, 20 Mbps |
| 1080p60 (120 fps sensor, every 2nd frame kept) | ✅ 60.00 fps, every interval exactly 16.7 ms, 0 skips in 10 s |
| 1080p60 over Wi-Fi with TLS, 22 s | ✅ 58.3–61.3 fps per second (avg 59.9), 0 congestion drops |
| PC decoding, Media Foundation on the GPU | ✅ ~2.5 ms decode, ~5–6 ms including rotation and publish (software decode was ~10 ms) |
| DirectShow capture (ffmpeg as the client) at 1920×1080 NV12 60 fps | ✅ 480 frames in 8 s (59.88 fps), timestamps in 16.7 ms steps |
| Desktop app live preview (WebCodecs) | ✅ 29–30 fps at 1080p30, including after reconnects and lens switches |

## Connection & security

| Check | Result |
|:--|:--|
| TLS 1.3 handshake with certificates on both sides | ✅ |
| First pairing: same code on phone and PC, approval on phone | ✅ |
| Reconnect after pairing: no prompt, no code | ✅ |
| Discovery over Wi-Fi (subnet broadcast) | ✅ |
| Fallback to last known address (USB forward) | ✅ |

## Robustness

| Check | Result |
|:--|:--|
| Camera taken by another app, then released | ✅ Reopened automatically after 2 s |
| Camera HAL thermal shutdown (observed after ~35 min at 60 fps while charging) | ✅ Root cause found; protection added (see below) |
| Preview after reconnect / lens change | ✅ Fixed (it used to stay black) |
| Front camera orientation | ✅ Fixed (was upside down); rotation derived from the camera's own transform |
| Rotating the phone in Auto mode | ✅ Confirmed by the user in all positions |
| OBS running as administrator | ✅ Root cause found (per-user registration invisible to elevated apps); one-click system registration added and used |

## Automated tests

| Suite | Result |
|:--|:--|
| Rust (`phonecam_core`) | ✅ 8 / 8 |
| Android JVM (rotation) | ✅ 4 / 4 |
| Native filter (COM lifetime ×1000, formats, pixels) | ✅ Pass |
| Svelte type check | ✅ 0 errors |

## ❌ Not verified yet

- Automatic step-down to 1080p30 at thermal status SEVERE: the code path is in place, but it was not triggered on purpose.
- HEVC end to end in OBS.
- Streaming for hours at 1080p30.
- Other phone models: the rotation logic reads the framework transform to stay portable, but only one phone was tested.
- The minified release APK: it builds (2 MB), but was not run on the phone yet.
