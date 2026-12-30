# Look

Look is a read-only, borderless Windows x64 file viewer. It uses DX12 and one wgpu device. Gallery owns presentation exclusively during video playback.

The [Quest 3 app](#quest-3) shares the viewer and Grid, supports Touch and hands in two spatial windows, and plays flat, curved and stereo VR180 video on the OpenXR device.

## Windows build and run

Install Rust stable for x86_64-pc-windows-msvc, MSVC C++ tools, a Windows SDK with `fxc.exe`, Task, PowerShell 7, curl.exe and Windows tar.

```powershell
task deps
task build
task run -- "C:\Files\example.pdf"
dist\look.exe "C:\Files\example.mp4" --fullscreen
dist\look.exe D:\Documents
dist\look.exe D:\Documents --grid 3x3 --interval 1.5
dist\look.exe D:\Documents --grid 4x4
dist\look.exe D:\Documents --grid 2x2 --static
```

`task deps` verifies downloaded FFmpeg 9.1, PDFium chromium/8230 and libarchive (LibArchive.Net 0.3.2) packages by SHA-256 and prepares them under `target/`. For direct Cargo commands set `$env:FFMPEG_DIR = (Resolve-Path target/ffmpeg-9.1-full_build-shared).Path`.

Deploy the Windows files from `dist/`, including `look.exe`, the five FFmpeg DLLs, `pdfium.dll`, `archive.dll` and license files. Install the x64 MSVC runtime on the target machine. Review the bundled licenses before redistribution.

## Directory grid

A directory opens fullscreen with four cells. Use `--grid 3x3` for nine or `--grid 4x4` for sixteen. Every direct
entry has a cell, sorted by path. Folders combine up to four previews with the folder name. Unavailable previews show an icon and name. Drag vertically, use the wheel, arrows or Page Up/Down, then click a folder
or a loaded file. Q or Esc returns one level and exits at the root. F toggles
fullscreen. A file argument still opens the single-file viewer.

Videos use ten cached Gallery samples, cycling every three seconds. Set
`--interval` in positive seconds or use `--static` for one sample. Opening a
video starts at the displayed frame. Grid audio thumbnails are silent.
The viewer keeps a directory snapshot and checks visible files for changes in
size and modification time. Reopen the directory to refresh membership.

PDF and CBZ/CBR covers fill their cells with a top-centered crop, including
inside folder previews. Comics open as continuous pages in natural path order.
ZIP and RAR open as file lists. SRT, ASS, SSA, VTT, LRC, NFO and configuration
files use the text viewer. Unknown and extensionless files are checked for text
using a short header sample.

## Controls

In windowed or fullscreen previews, hold Ctrl and press + or = to zoom in
(including Shift+=), or - to zoom out. Hold to repeat. Ctrl+0 restores the
default zoom. Numpad +, - and 0 work too. These keys share wheel zoom settings
and apply to all zoomable previews, including audio covers, slides and archives.
Regular video is unchanged. In Grid, Ctrl+plus or Ctrl+wheel up shows fewer,
larger cells. Ctrl+minus or Ctrl+wheel down shows more, smaller cells.
Ctrl+0 restores 2×2. The selected entry or first visible entry stays in view.

Reset fits images and the current slide, restores height fit on the current
PDF or comic page, and restores default text and table sizing in place.
It keeps model orientation and restores the VR180 field of view to 1.465 radians
without changing the viewing direction or playback.

| View | Input |
| --- | --- |
| Single file | Q or Esc closes, F toggles fullscreen, R resets the view, Alt+Left/Right opens the previous or next file in name order |
| Images | Wheel zooms, drag pans, 1 selects original pixels |
| PDF and CBZ/CBR | H fits height (default), W fits width, drag pans, Ctrl+wheel zooms. W or H restores fit on the current page |
| Documents and tables | Wheel scrolls, Shift+wheel scrolls horizontally, Ctrl+wheel zooms, Page Up/Down and Home/End navigate |
| Sheets and slides | Tab or Shift+Tab and Ctrl+Page Up/Down change sheets, Left/Right changes slides |
| Archives | Click or use Up/Down to select, Enter previews a member, Backspace returns to the outer archive |
| Audio and video | Space pauses or resumes, Left/Right seeks, hold to skip video keyframes |
| VR180 | Drag to look around, wheel changes field of view |
| Models | Left drag orbits, right drag pans, wheel zooms |

Office rendering covers basic layouts. RAW preview prefers embedded JPEGs. Archive members open in memory with a 64 MiB limit per member and up to four levels of nesting. Encrypted members cannot be opened.

## Platform boundary

- `app::Viewer` owns navigation, jobs, input handling and playback state. It consumes `Input` and worker `Event` values and returns the next wake deadline from `tick`. Grid uses only the scale and redraw methods of `Ui`. The desktop implements `Host` with static dispatch. The platform's cloneable `Notifier` forwards worker events through the existing event loop.
- `gpu::Gpu::new(device, queue, target)` accepts an existing wgpu device and queue. `gpu::Target` specifies pixel dimensions, attachment format and color space. The current shaders and Gallery output encoded sRGB values, so use `PredefinedColorSpace::Srgb` with a compatible non-sRGB attachment such as `Bgra8Unorm` or `Rgba8Unorm`. Call `resize` for a size change. Format and color space stay fixed for the lifetime of the pipelines. `Gpu::draw` submits to a caller-supplied single-sample `TextureView` matching the target. The caller owns presentation.
- `desktop` owns winit, DX12 initialization, the Surface and frame scheduling. Device creation runs alongside window creation and initial loading. Grid uploads before frame acquisition and draws its overlays before presentation. During playback Gallery alone presents on the shared Surface. Look waits for the player to release it before recovery or resuming the viewer.

## Verify and benchmark

Run on an interactive Windows desktop. Benchmarks require uv. Use `task fixtures LARGE=1` to also generate a 500-page PDF, a 100,000-row XLSX, a 100,000-entry ZIP and 100 MiB and 1 GiB logs. Generated inputs and the instrumented Release build stay under `target/`.

```powershell
task test
task fixtures
task startup-bench -- --runs 20
task bench -- target/fixtures/1000000.csv --mode scroll --seconds 10
task bench -- target/fixtures/16000.jpg --mode drag --seconds 10
task bench -- target/fixtures/mixed/1.mp4 --mode play --frames 120 --fullscreen
task stress
task grid-bench -- target/fixtures/mixed
task grid-bench -- D:\Videos --grid 3x3 --drag 10 --mouse
```

`task startup-bench` generates its inputs and runs a separate Release process
for each JPEG, MP4, PDF, text, 2×2 and 4×4 sample. Each grid row of four
files repeats the same mix. Keep the desktop idle and close GPU-heavy apps.
The first JPEG launch is logged separately as `warmup` so a newly linked
executable's initial load does not skew the repeated runs. JSON lines include
each sample and per-case P50/P95/P99 arrays in milliseconds unless marked MiB.

* `loader`, `visible`, `content` and Grid `complete` start at Windows process
  creation. They end at Rust entry, first observed visible HWND (5 ms polling),
  first content Present and first fully populated page respectively. Blank
  frames are excluded. Video uses Gallery's first submission signal.
* `main_content` excludes the loader. `dx12` spans Instance creation through
  swap chain configuration. Adapter selection includes native DX12 device
  probing. Window creation overlaps GPU setup. File preparation starts once
  the window size is known and can include font discovery. Avoid adding
  overlapping stages. `first_decode` starts at window creation return.
* `ws_mib` is the process peak working set. `vram_mib` is sampled dedicated
  GPU memory (20 ms polling delay). Collection continues for 100 ms after
  content or the complete grid. Short memory spikes can escape sampling.

`task stress` drives 104 file changes through eight viewers. Playback sampling stops at end of stream, the frame limit or the requested duration. Use `--mode idle` to check redraws, `--software` to force software video decoding, and `--raw` for the event trace and resource samples. The last line is JSON. Run again with the same files to measure warm launches. The runner restricts PATH to Windows system directories and leaves the OS file cache intact.

`loader_ms`, `visible_ms` and `launch_to_content_ms` start at process launch. Internal milestones start at Rust entry. First content uses the first nonempty Present return or Gallery's first frame signal. Percentile arrays report P50, P95 and P99. Update timings start when Look handles an input update. Present intervals measure application calls and cannot determine physical display cadence. GPU timestamps cover up to 2,048 host render passes. Texture write times measure CPU work. Gallery reports video transfers and drops separately. CPU usage is normalized across logical processors. Samples contain working set and dedicated GPU memory in MiB, threads and handles.

`task grid-bench` runs an instrumented Release window on a nonempty directory.
Use at least two pages to measure cache hits, drag and rapid paging recovery.
The default ten-second sweep drives the same fractional page positions as
Gallery. `--mouse` posts Win32 mouse messages instead. Use `--static` to skip
animation. Benchmark builds accept `GRID_WORKERS` for concurrency comparisons
and `GRID_CACHE_MIB` to lower the cache budget.

JSON times for first tile, full page and warm cache include the process loader.
Warm includes adjacent first samples and visible animation batches. Decode times
are per worker batch (first sample alone, then up to three). Rates by extension
use summed worker time. The overall rate includes startup. Texture bytes cover
host image writes and Gallery uploads, excluding glyphs and GPU render targets.
Peak memory lists sampled working set and dedicated GPU memory. GPU utilization
uses the process's Windows 3D engine counters when available. Timings end at
application Present return. Physical scanout is unmeasured.

## Quest 3

The M3 Android demo embedded four test PNGs. The [M1 runtime](https://github.com/dsoyet/xr/commit/df5d896d17c87d250a9911489e3f141197b8d3b8) owns the OpenXR session, Vulkan device, queue, stereo swapchain and frame loop. Look decodes the images and draws the 1280×960 grid once using the shared layout, Canvas tile cache and WGSL. Each eye samples that texture using its predicted pose and asymmetric projection. The 2.4 × 1.8 m screen stays in LOCAL space two metres ahead of the initial binocular pose. M4–M10 below supersede the demo.

On CS64 use Task, PowerShell 7, curl.exe, Windows tar, a JDK, Rust stable with `aarch64-linux-android`, `ANDROID_HOME` with android-36 and build-tools 36.0.0, and `ANDROID_NDK_HOME` pointing to the NDK. Use one authorized Quest 3 or select it with `ANDROID_SERIAL`. The unattended test also uses uv and Meta VR CLI at `$env:XDG_DATA_HOME/metavr/bin/metavr.exe`.

| Command | Action |
| --- | --- |
| `task build:xr` | Build and sign the ARM64 Release APK at `dist/look-xr.apk` with the SHA-256 checked Khronos OpenXR loader 1.1.67. |
| `task install:xr` | Install or replace the APK via ADB. |
| `task run:xr` | Launch `com.dsoyet.look`. |
| `task test:xr` | Build, install, cold start, check focus and stereo logs, compare a MetaCam capture with all four source images, then stop Look. |

Keep `dist/local.p12` for replacement installs. This local test key uses a public password. Exclude it and Android build files from Windows deployments. The smoke test writes `dist/grid-YYYYMMDD-HHMMSS/`. For the historical M3 run see the [recorded result](evidence/m3/result.json) and [capture](evidence/m3/grid.png).

### Local files and Touch (M4–M5, M19)

On Quest 3, open **All files access** in Android's special app access settings and select **Look**. If the headset menus hide this page, use an authorized ADB connection to open it on the headset. Select the Quest with `ANDROID_SERIAL` if multiple devices are connected.

```sh
adb shell am start -a android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION -d package:com.dsoyet.look
```

Choose whether to enable access on the system page. The command only opens settings. Android 11+ grants broad read/write access with [MANAGE_EXTERNAL_STORAGE](https://developer.android.com/training/data-storage/manage-all-files). Look uses it only to list and read shared files, including non-media formats. Android's restrictions on other apps' private directories still apply. Revoke access on the same page. After either change, fully close and relaunch Look (`adb shell am force-stop com.dsoyet.look`, then `task run:xr`).

Press **A** in Grid to open the transparent tree. Select **sdcard** for `/sdcard/`, including Movies, Download, DCIM, Pictures and custom folders. Open originals in place without importing them. **files** is Look's own directory, normally `/sdcard/Android/data/com.dsoyet.look/files`. It works without a grant. A configured **SMB** folder still opens first. Otherwise Look starts at **sdcard** when available and **files** when unavailable. A second window follows the same local preference.

The right Touch ray focuses the nearest window. Pull Trigger to open, hold to drag, hold Grip while clicking for selection, use A for the directory tree and B to dismiss or go back. Stick Y scrolls or zooms a picture. Stick X changes Grid density or zooms. A opens a selected archive member.

For older fixture tests that expect to launch in **files**, use a package with no public grant or SMB startup profile. For M19 development tests only, use `adb shell appops set --uid com.dsoyet.look.test MANAGE_EXTERNAL_STORAGE allow` on the separate Operator package. Replace `allow` with `default` to restore the default and cold start after each change.

The Android entry shares Viewer, Grid, the Canvas and static readers with Windows. PDFium and libarchive ship as ARM64 libraries. Device image codecs and fonts supplement Rust decoding and glyphon. Use task build:xr, install:xr and run:xr as before. task test:xr expects an empty app files directory and removes only its four smoke fixtures. task test:xr-input uses a separate com.dsoyet.look.test package and its own sample directory, Meta XR Operator 207.0.1, Meta VR CLI and MetaCam. Only the test APK adds the Operator layer and experimental feature. Both builds use INTERNET for SMB. Inspect dist/quest-* for captures and logs.

### Shared Quest 3 test lock

Set `ANDROID_SERIAL` to the authorized Quest when multiple devices are connected. Existing Android commands use the [XR PowerShell 7.4+ tool](https://github.com/dsoyet/xr/blob/815aa071a15a1db4cf6b16393103cc629efc65bb/quest-test.ps1) automatically. [The launcher](android/quest.py) verifies the pinned SHA-256, preferring a matching sibling XR checkout and otherwise caching the exact GitHub version in `dist/`. This pin is independent of the Rust library.

Local builds and fixture preparation can run in parallel. Each device task holds `Global\Quest3-XR-Test` through setup and cleanup. A combined test removes its newly installed Look Test package after checking its identity. Explicit installation and existing profiles remain available for multi-step checks. Use `QUEST3_TEST_TIMEOUT_SECONDS` to change the 300-second wait. On an interrupted run, follow [XR recovery guidance](https://github.com/dsoyet/xr/blob/815aa071a15a1db4cf6b16393103cc629efc65bb/README.md#shared-quest-3-test-lock-on-cs64) before retrying. Keep MetaCam muted.

### Video and VR180 (M6–M7)

Open a local video from Grid. The right Trigger pauses and resumes. Move the stick horizontally to seek in Gallery's one-minute steps. The decoder prerolls from the preceding sync sample. B stops and returns to Grid. Press A to enter side-by-side VR180 with the left eye first, or hold Grip and press A from the window for right-first material. Press A again to return to the window. The user selects the layout. The front direction stays aligned with the initial spatial screen.

Gallery uses the NDK extractor and a Qualcomm hardware MediaCodec decoder. The Vulkan renderer imports PRIVATE buffers, converts YCbCr in the sampler and draws directly into both OpenXR targets through the shared wgpu encoder. The Quest player requires hardware video decoding. See the measured AVC, HEVC and AV1 combinations below. Container and codec availability depend on the headset.

| Command | Unattended Quest check |
| --- | --- |
| `task test:xr-lock` | Minimal cross-project lock check with the prebuilt test APK, an empty test slot, one Operator trigger and a muted MetaCam capture |
| `task test:xr-input` | Controller actions, navigation and 12 static previews |
| `task test:xr-stereo` | Static teal L and orange R pattern with per-eye projections |
| `task test:xr-video` | Local generated AVC samples, playback controls, VR180, window and swapped eye order |

Use the separate test package only for these checks. The scripts release simulated devices, remove their ADB forward, restore the prior experimental flag and stop the test activity. The test directory holds reproducible samples. The ordinary APK excludes Operator.

### Audio, thumbnails and high-resolution playback (M8–M10)

The first audio track uses MediaCodec and AAudio in both the window and VR180.
The playback clock follows the output timestamp or consumed frames. Silent
clips and unavailable or exhausted audio use XR frame deltas. Pause holds
the clock. Seek discards queued PCM and starts from the new video PTS.

The 2×2, 3×3 and 4×4 grids load visible covers first, then up to ten frames
per video. Tiles switch every three seconds. A folder can mix stills and
video covers. Selecting a video opens at the PTS of the displayed sample.
Sampling is silent and yields the single video decoder to playback. Gallery
scales imported buffers into the Canvas tile cache on the session GPU.
For a cold start, append `--ez static true` or `--ef interval 1.5` to
`adb shell am start -W -n com.dsoyet.look/android.app.NativeActivity`.

The [Quest 3 measurements](ACCEPTANCE.md#quest-m10) include both 8-bit and
10-bit buffers. The player handles visible crops, range and matrix selection
while sampling the native YCbCr image. M15 maps PQ and HLG to the sRGB eye targets on the GPU.

| Task | Purpose |
| --- | --- |
| `task codecs:xr` | Query regular hardware decoders, raw Android profile and level constants, color formats and size/rate support into `dist/media/codecs.json`. |
| `task fixtures:xr-media` | Reuse matching Gallery fixtures from `../gallery/target` or `GALLERY_TARGET`. Generate missing streams on CS64 using the FFmpeg SDK and NVIDIA NVENC, then verify the streams with ffprobe. |
| `task test:xr-media` | Build and install the Operator package and run M8, M9 and M10 serially. Append `-- m8`, `-- m9`, `-- m10` or a case such as `-- vr60` to select checks. |

Use an empty external files directory in the separate Look Test package.
Keep the headset connected to one runner. Each case removes the files it
deployed and restores temporary settings. Captures, logs, timing summaries
and memory samples are under `dist/quest-*`. The capability probe runs from
the ADB shell. Neither APK bundles it.

### Spatial display and mixed reality (M11–M12)

Grid, the tree and static previews start on a 2.4 × 1.8 m OpenXR Quad two metres ahead of the initial view. Canvas renders directly into a mutable view of the 1280 × 960 sRGB swapchain on Quest 3. A clean screen reuses the previous image. On a runtime without mutable views the retained Canvas is sampled into the sRGB target on changes. Flat and VR180 video use the projection layer.

VR starts with a black background. Press the right thumbstick to toggle passthrough. While watching video, A enters or leaves VR180. Immersive video suspends the MR background and restores the preference on return. The runtime falls back to VR when passthrough is unavailable. No camera permission, camera image API or room model is used.

### Read-only SMB on Quest (M14)

1. Use an existing SMB2/3 share on a trusted LAN. Give a dedicated account read access. The client requires signing and NTLMv2 authentication. Do not enable guest access, SMB1 or an Internet-facing port. Signing alone does not provide confidentiality.
2. Run `task build:xr` and `task install:xr`. Connect one authorized headset over USB. Run `task configure:smb` in an interactive terminal. Enter the server hostname or IPv4 address, share name, optional starting directory relative to the share (e.g. `Media/VR`), optional domain, username and password at the prompts. Use separate fields and forward slashes. The six UTF-8 fields and five separators must fit in 318 bytes. The helper restarts Look.
3. Grid starts at the configured folder. A shows the available local roots and SMB. Browse, select, scroll and preview as for local media. Click a rotating video tile to start from its displayed timestamp. Trigger pauses or resumes and stick X seeks. If the server stays offline, reopen the folder from the tree after connectivity returns.
4. Run `task configure:smb` again to replace the source or `task configure:smb -- --forget` to clear it and return to local startup. Append `-- --test` for the separate Operator build, or `-- --test --forget` to clear that profile. Clear test profiles before running local fixture commands.

The host encrypts the fields with the app's Android Keystore public key. ADB transfers only a public key and sealed data. The app imports the ciphertext into its private no-backup directory. Use a trusted host and USB connection. No password belongs in a command, URI or project file.

The ARM64 build compiles [libsmb2](https://github.com/sahlberg/libsmb2/tree/0c773fceb7371c59c3cbbf84183ce0aa15f02e37) as a separate LGPL-2.1-or-later shared library using the existing NDK and uv-managed CMake and Ninja. The APK includes the license. The build keeps the pinned library source in target/libsmb2. See android/smb_build.py to rebuild it. The Windows networking backend is unchanged.

Static parser staging is limited to 64 MiB per file and 128 MiB total. Each open compressed media input caches up to 32 × 256 KiB. Audio and video have separate bounded packet queues. A failed read can reconnect once to the same file version. Cancellation is checked between SMB calls, with a four-second SMB command timeout. Name resolution and reconnects can extend wall time. No complete video download is required.

### Quest video colour (M15)

The XR player reads the extractor's colour information and uses recognized MediaCodec output values for the actual decoded image. Vulkan resolves missing sampler information and performs one matrix and range conversion. Gallery keeps floating-point RGB through PQ or HLG decoding, conversion to Rec.709 and highlight compression. The sRGB attachment encodes the final result. The SDR path preserves the existing code values. This applies to video tiles, flat and curved video and both VR180 eyes.

This build presents **HDR mapped to SDR**. A ten-bit AHardwareBuffer, a wide-gamut colour space or a floating-point swapchain alone cannot establish native HDR output. Check the `XR color` and `XR output` lines in logcat for the session's advertised formats, colour spaces and selected output. See [acceptance](ACCEPTANCE.md#m15) for measurements and limits.

### Hands and spatial windows (M16–M18)

Start with an open hand. Aim with either hand, with the right hand preferred when both are idle. A valid right Touch aim takes priority. On tracking loss, release the controls or open the hand before continuing. A hand pinch means touching the thumb to the indicated finger. No toolbar is needed.

| Action | Right Touch | Hands |
|---|---|---|
| Point or focus | Aim at a window | Use the hand ray |
| Open, drag or scroll | Trigger, hold to drag | Index pinch, hold and move to drag |
| Select multiple files | Grip + Trigger | Left fist + right index pinch |
| Tree, open archive member, enter or leave VR180 | A | Right middle pinch |
| Back, clear selection, stop video | B | Left middle pinch |
| Pause or resume | Trigger | Index pinch |
| Enter right-first VR180 | Grip + A over video | Left fist + right middle pinch over video |
| Toggle passthrough | Click stick | Right ring pinch |
| Move and rotate the window | Hold Grip + stick click, move or turn the controller | Move two fists and rotate the line between them |
| Move closer or farther | Grip + stick Y | Move both fists toward or away from you |
| Resize the window | Grip + stick X | Pinch both index fingers and change their separation |
| Toggle flat or curved | Grip + short stick click without dragging | Left fist + short right ring pinch |
| Reset the window | Grip + B over the window | Left ring pinch with the pointer over the window |
| Create a local window | Grip + A with ray outside both windows | Left fist + right middle pinch outside both |
| Close the focused window | Grip + B with ray outside both windows | Left ring pinch outside both |

A short click takes less than 0.5 s. Move the controller over 25 mm or turn it over 2° during the chord to drag. Without Grip the stick still changes Grid density, scrolls, zooms content or seeks. Focus follows the nearest hit. A press stays with its original window until release or cancellation. Moving the ray outside all windows keeps the last focus. When both hands are available, left-hand modifiers use the right-hand ray.

The first window uses the configured SMB folder if present. The second starts at local storage, to the right. Use each window's tree to change its source. Each keeps its own folder, selection, preview, view and physical transform. The last window stays open. Two slots share the session, GPU, font atlas, pipelines, versioned covers and one thumbnail sampler. A single video owns playback and audio. Stop it before opening a second video. VR180 temporarily hides both windows and suspends passthrough. A returns to the same spatial video, B returns to Grid.

### Serial checks on Quest

Select the authorized Quest with `ANDROID_SERIAL`. Use `task build:xr-test` and `task install:xr-test` once with a clean Look Test profile. Each command locks the device for its full run. Output goes to `dist/quest-*`. Keep personal content out of the test profile and captured view.

| Check | Inputs and result |
|---|---|
| `task test:xr-hdr` | Generate and verify tagged HEVC charts, then compare window and VR180 MetaCam samples with the expected grey and colour values. |
| `task test:xr-hands` | Verify trackers and inject simulated joints with XR Operator. Physical hand quality requires separate assessment. |
| `task test:xr-spatial` | Measure transforms and ray hits, check curved browsing and MR/VR180 restoration. |
| `task test:xr-windows` | With the test SMB source configured, exercise both windows, decoder exclusion, restoration and close. |

For the final case only, `task fixtures:xr-windows` prepares `dist/xr-windows` with two test files. Expose just this fixture directory on an isolated read-only SMB share and point `task configure:smb -- --test` at it. The test supplies its own local subfolder. After the run, clear the test profile, remove the temporary share and uninstall `com.dsoyet.look.test`. Keep the ordinary APK separate.
