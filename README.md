# Look

Look is a read-only file viewer for Windows x64, [Android phones and tablets](#android-phones-and-tablets-m23m24) and Quest 3. All three platforms support [automatic Chinese subtitles](#automatic-chinese-subtitles-m25m26). The borderless Windows app uses DX12 and one wgpu device. Gallery owns presentation exclusively during video playback.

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
entry has a cell. Videos come first, followed by images, folders, documents, text and code, audio, archives and comics, 3D models, then subtitles and other files. Within each group, names sort in case-insensitive natural order with deterministic ties. Folders combine up to four previews with the folder name. Unavailable previews show an icon and name. Drag vertically, use the wheel, arrows or Page Up/Down, then click a folder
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

The default Grid is a spherical wall fixed in LOCAL space. Look shares one OpenXR session, Vulkan device, queue and stereo projection swapchain across browsing and playback.

On CS64 use Task, PowerShell 7, curl.exe, Windows tar, a JDK, Rust stable with `aarch64-linux-android`, `ANDROID_HOME` with android-36 and build-tools 36.0.0, and `ANDROID_NDK_HOME` pointing to the NDK. Use one authorized Quest 3 or select it with `ANDROID_SERIAL`. The unattended test also uses uv and Meta VR CLI at `$env:XDG_DATA_HOME/metavr/bin/metavr.exe`.

| Command | Action |
| --- | --- |
| `task build:xr` | Build and sign the ARM64 Release APK at `dist/look-xr.apk` with the SHA-256 checked Khronos OpenXR loader 1.1.67. |
| `task install:xr` | Install or replace the APK via ADB. |
| `task run:xr` | Launch `com.dsoyet.look`. |
| `task test:xr` | Cold-start the independent Operator build and open the existing Movies folder. |
| `task diagnose:smb` | Check the installed production profile, signed connection, read access and recovery. |

Keep `dist/local.p12` for replacement installs. This local key uses a public password. Exclude it and Android files from Windows deployments.

### Spherical browsing (M28)

The wall spans a 120° × 70° envelope at 2 metres. Move stick X to change density between 2×3, **3×5** and 4×7 (rows × columns). Use stick Y or drag to scroll. Each tile follows the same sphere in longitude and latitude. Tiles have a 0.4° gap. Touch and hand rays intersect the sphere and use the same angular bounds as the mesh. Turning your head changes the eye matrices while the anchor stays fixed. Aim with Touch or a hand, then pull Trigger or pinch to open. Grip + Trigger marks multiple items with light blue corners. On the sphere you can open an item with the selection intact. B returns to the previous page.

`task test:xr-spatial` uses the isolated Operator APK with the `sphere-test` feature, a muted MetaCam and a full 15-tile first page of Movies with playable video. Operator on the headset cannot override the tracked head pose. The test offsets both rendered eyes together by 0.4 m to the left, right, up and down and compares them with the centre view. It checks parallax and latitude curvature from local captures, removes the images and fails if a view has no measurable arc. This does not measure wearer comfort.

Grip + a short stick click cycles **Sphere → Quad → Cylinder → Sphere** in a single Grid. The tree is a transparent overlay. Ordinary previews keep their aspect ratio in a window. Opening a second window temporarily uses the window layouts. Close that window to restore the wall. Window transforms apply to panels.

### Local files and Touch (M4–M5, M19)

On Quest 3, open **All files access** in Android's special app access settings and select **Look**. If the headset menus hide this page, set `$env:ANDROID_SERIAL` to the authorized Quest's ADB ID and open the page in PowerShell under the shared lock.

```powershell
$lock = uv run --no-project python android/quest.py --lock
& $lock -Project Look -Device $env:ANDROID_SERIAL -Action {
    adb -s $env:ANDROID_SERIAL shell am start -a android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION -d package:com.dsoyet.look
}
```

Choose whether to enable access on the system page. The command only opens settings. Android 11+ grants broad read/write access with [MANAGE_EXTERNAL_STORAGE](https://developer.android.com/training/data-storage/manage-all-files). Look uses it only to list and read shared files, including non-media formats. Android's restrictions on other apps' private directories still apply. Revoke access on the same page. After either change, fully close Look on the headset and relaunch with `task run:xr`.

Press **A** in Grid to open the transparent tree. Select **sdcard** for `/sdcard/`, including Movies, Download, DCIM, Pictures and custom folders. Open originals in place without importing them. **files** is Look's own directory, normally `/sdcard/Android/data/com.dsoyet.look/files`. It works without a grant. A configured **SMB** folder still opens first. Otherwise Look starts at **sdcard** when available and **files** when unavailable. A second window follows the same local preference.

The right Touch ray focuses the nearest window. Pull Trigger to open, hold to drag, hold Grip while clicking for selection, use A for the directory tree and B to dismiss or go back. Stick Y scrolls or zooms a picture. Stick X changes Grid density or zooms. A opens a selected archive member.

Only the separate test APK includes the Operator layer. Look shares Viewer, Grid, Canvas and static readers with Windows. PDFium and libarchive ship as ARM64 libraries.

### Shared Quest 3 test lock

Set `ANDROID_SERIAL` to the authorized Quest when multiple devices are connected. Device tasks use the [XR PowerShell 7.4+ tool](https://github.com/dsoyet/xr/blob/5edcca15d619b6a71e313f774531c0a1976318f2/quest-test.ps1) at the same commit as the XR library. [The launcher](android/quest.py) verifies the pinned SHA-256, preferring a matching sibling XR checkout and otherwise caching the exact GitHub version in `dist/`.

Local builds and offline checks can run in parallel. Each Quest task holds `Global\Quest3-XR-Test` through setup and cleanup. Phones and tablets each use `Global\Android-<physical-serial>-Test` across USB and Wi-Fi. A combined test removes its newly installed Look Test package after checking its identity. Explicit installation and existing profiles remain available for multi-step checks. Use `QUEST3_TEST_TIMEOUT_SECONDS` to change the 300-second wait. On an interrupted run, follow [XR recovery guidance](https://github.com/dsoyet/xr/blob/5edcca15d619b6a71e313f774531c0a1976318f2/README.md#shared-quest-3-test-lock-on-cs64) before retrying. Keep MetaCam muted.

### Video and VR180 (M6–M7)

Open a local video from Grid. The right Trigger pauses and resumes. Move the stick horizontally to seek in Gallery's one-minute steps. Hold the stick to preview sync samples near cumulative targets. On release, the decoder catches up to the final timestamp and primes audio. Long GOPs can take several seconds to settle. The previous valid image remains available to both eyes throughout the seek. B stops and returns to Grid. Press A to enter side-by-side VR180 with the left eye first, or hold Grip and press A from the window for right-first material. Press A again to return to the window. The user selects the layout. The front direction stays aligned with the initial spatial screen.

Gallery uses the NDK extractor and a Qualcomm hardware MediaCodec decoder. The Vulkan renderer imports PRIVATE buffers, converts YCbCr in the sampler and draws directly into both OpenXR targets through the shared wgpu encoder. The Quest player requires hardware video decoding. See the measured AVC, HEVC and AV1 combinations below. Container and codec availability depend on the headset.

### Audio, thumbnails and high-resolution playback (M8–M10)

The first audio track uses MediaCodec and AAudio in both the window and VR180.
The playback clock follows the output timestamp or consumed frames. Silent
clips and unavailable or exhausted audio use XR frame deltas. Pause holds
the clock. Seek discards queued PCM and starts from the new video PTS.

Both spherical and panel grids load visible covers first, then up to ten frames
per video. Tiles switch every three seconds. A folder can mix stills and
video covers. Selecting a video opens at the PTS of the displayed sample.
Sampling is silent and yields the single video decoder to playback. Gallery
scales imported buffers into the Canvas tile cache on the session GPU.
For a cold start inside the locked PowerShell action above, append `--ez static true` or `--ef interval 1.5` to
`adb -s $env:ANDROID_SERIAL shell am start -W -n com.dsoyet.look/android.app.NativeActivity`.

The [Quest 3 measurements](ACCEPTANCE.md#quest-m10) include both 8-bit and
10-bit buffers. The player handles visible crops, range and matrix selection
while sampling the native YCbCr image. M15 maps PQ and HLG to the sRGB eye targets on the GPU.

| Task | Purpose |
| --- | --- |
| `task codecs:xr` | Query regular hardware decoders, raw Android profile and level constants, color formats and size/rate support into `dist/media/codecs.json`. |
| `task fixtures:xr-media` | Count existing candidates in public media folders without generating or transferring any files. |

### Playback startup and thumbnail scheduling (M27 and M27.1)

Selecting a tile on the Quest wall immediately isolates it while the player opens. Press **B** during loading to cancel and choose another file. A real nearby video sync frame may appear first. Playback and audio then settle at the timestamp shown by the selected thumbnail. The loading tile is excluded from video startup measurements.

The Gallery planner prioritizes visible covers, the current and upcoming rotation, then adjacent covers in scroll order. Look keeps ten samples at the default three-second interval. On Android and Quest a sync sample near the midpoint is usable only inside the same time slice. Two low-priority batches can share a local decoder session. A click preempts sampling. Compatible views reuse versioned GPU tiles and their actual timestamps. Both windows share a GPU budget, a disk store and a decoder. See [thumbnail caching](#thumbnail-caching-m304m309).

Build the host comparator once with `task bench-build`. Use `task test:xr-startup -- all --clips A B C D` with four zero-based Movies positions including folders. Choose two ordinary 4K videos and two 8K Main10 VR180 videos in the current sorted directory. The test expects at least three 3×5 pages. Use `grid`, `shared` or `play` instead of `all` for one suite. Only `play` and `all` need the four positions. Use the same positions and files for comparisons. The isolated package enables timing. Local results under `dist/quest-*` distinguish application callbacks, predictions, the first two-eye video submission, exact convergence and the advancing audio clock. See [measurements and limitations](ACCEPTANCE.md). For a short check of the actual Release native library in an Operator wrapper, use `task test:xr-media -- --quick`.

### Spatial display and mixed reality (M11–M12)

In flat mode the Grid, tree and static previews use a 2.4 × 1.8 m OpenXR Quad two metres ahead of the initial view. Canvas renders directly into a mutable view of the 1280 × 960 sRGB swapchain on Quest 3. A clean screen reuses the previous image. On a runtime without mutable views the retained Canvas is sampled into the sRGB target on changes. Flat and VR180 video use the projection layer.

VR starts with a black background. Press the right thumbstick to toggle passthrough. While watching video, A enters or leaves VR180. Immersive video suspends the MR background and restores the preference on return. The runtime falls back to VR when passthrough is unavailable. No camera permission, camera image API or room model is used.

### Read-only SMB on Quest (M14, M20)

1. Use an existing SMB2/3 share on a trusted LAN. Give a dedicated account read access. The client requires signing and NTLMv2 authentication. Do not enable guest access, SMB1 or an Internet-facing port. Signing alone does not provide confidentiality.
2. Run `task build:xr` and `task install:xr`. Connect one authorized headset over USB. Run `task configure:smb` in an interactive terminal. Enter the server hostname or IPv4 address, optional share, optional domain, username and password at the prompts. **Leave Share blank** to list visible disk shares. No starting folder is needed. For a named share you can enter a folder relative to it, using forward slashes (e.g. `Media/VR`). The six UTF-8 fields and five separators must fit in 318 bytes. The helper restarts Look.
3. Grid starts at the configured folder. A shows the available local roots and SMB. Browse, select, scroll and preview as for local media. Click a rotating video tile to start from its displayed timestamp. Trigger pauses or resumes and stick X seeks. If the server stays offline, reopen the folder from the tree after connectivity returns.
4. Run `task configure:smb` again to replace the source or `task configure:smb -- --forget` to clear it and return to local startup. Append `-- --test` for the separate Operator build, or `-- --test --forget` to clear that profile.

After installing the current release, run `task diagnose:smb` to inspect the saved profile without re-entering credentials. It restarts Look, reports Keystore state, DNS, TCP 445, negotiation, authentication, signing, listing, first/last byte reads and one forced reconnect on its own socket. File discovery is bounded to 12 directory visits. A missing eligible file leaves access unverified.

An older profile that receives `BAD_NETWORK_NAME` for a share without a start folder falls back to signed server-root enumeration. This keeps the saved profile and server settings intact. A server that blocks IPC$ share enumeration needs a valid explicit share. Other connection failures display a reason and keep local browsing available.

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
| Cycle Grid layout or toggle panel curvature | Grip + short stick click without dragging | Left fist + short right ring pinch |
| Reset the window | Grip + B over the window | Left ring pinch with the pointer over the window |
| Create a local window | Grip + A with ray outside both windows | Left fist + right middle pinch outside both |
| Close the focused window | Grip + B with ray outside both windows | Left ring pinch outside both |

A short click takes less than 0.5 s. Move the controller over 25 mm or turn it over 2° during the chord to drag. Without Grip the stick still changes Grid density, scrolls, zooms content or seeks. Focus follows the nearest hit. A press stays with its original window until release or cancellation. Moving the ray outside all windows keeps the last focus. When both hands are available, left-hand modifiers use the right-hand ray.

The first window uses the configured SMB folder if present. The second starts at local storage, to the right. Use each window's tree to change its source. Each keeps its own folder, selection, preview, view and physical transform. The last window stays open. Two slots share the session, GPU, font atlas, pipelines, versioned covers and one thumbnail sampler. A single video owns playback and audio. Stop it before opening a second video. VR180 temporarily hides both windows and suspends passthrough. A returns to the same spatial video, B returns to Grid.

### Serial checks on Quest

Run on an authorized Quest 3. The launcher selects a single eureka headset or honors `ANDROID_SERIAL`. Use a clean Look Test slot. The test applies development storage access to the temporary package and removes it on exit. The production grant is unchanged. Tests use originals in Movies, read-only. Keep media, filenames and any required captures local. Missing formats remain uncovered. No dedicated samples, uploads, test accounts or temporary shares.

| Task | Current coverage |
| --- | --- |
| `task test:xr-media` (also `test:xr-video`, `test:xr-stereo`, `test:xr-hdr`) | Playback, VR180, repeated and alternating seeks, paused convergence and resume. The aliases use existing material and do not assert chart calibration or HDR coverage. |
| `task test:xr-spatial` (also `test:xr-input`, `test:xr-windows`) | Dynamic covers, marking, tree, densities, paging, three layouts, second window and MR/VR180 transitions. |
| `task test:xr-hands` | Simulated hand aim and pinch into Movies. |
| `task test:xr-lock` | One Operator navigation and muted local MetaCam capture using the prebuilt test APK. |
| `task fixtures:xr-hdr`, `task fixtures:xr-windows` | Same read-only inventory as `fixtures:xr-media`. |

Playback infers candidates from the presence of 180 and 8K in names. To select known real clips append `-- --window-index N --stereo-index M` to the media task. Indices are zero-based positions in the sorted Movies Grid, including folders. The wall test needs a video on the first page. Summaries and numeric traces stay under `dist/quest-*`. Only publish reviewed, anonymous aggregates. See [acceptance](ACCEPTANCE.md) for measured codecs and gaps.

## Android phones and tablets (M23–M24)

Use the same Rust ARM64, Android SDK, NDK, JDK, Task, PowerShell 7 and uv setup as the Quest build. The mobile APK is `dist/look-android.apk`, package `com.dsoyet.look.mobile`. It contains no OpenXR loader or Meta SDK. Build once, then set `$serial` to the authorized phone or tablet's USB or Wi-Fi transport from `adb devices -l`. Use a separate PowerShell process for each device.

```powershell
task build:android
$serial = '<phone-or-tablet-adb-id>'
task install:android DEVICE=$serial
task run:android DEVICE=$serial
```

On the authorized Android 15 HyperOS devices, including the K80 Ultra, `install:android` verifies the device and APK manifest, wakes the display, stages a unique temporary APK and runs `pm install -r` via authorized shell Root. It checks the UID's `MANAGE_EXTERNAL_STORAGE` AppOp, granting it only when missing, first via shell and via Root only on failure. Existing data and authorization survive replacement. Look itself runs as an ordinary app. Other devices can use the signed APK directly.

On a phone or tablet, install the signed APK and tap **Allow access to all files** on the app's files screen. Enable the switch for Look and go back. Look refreshes immediately and opens Download when available. If the device opens a list, select Look. If it only opens Settings, search for **All files access**. You can decline and keep using app files, then tap the same link later. Once granted, the link disappears. Look only reads files. No computer, ADB or Root is needed for this flow.

For development, `task storage:android DEVICE=$serial` still opens the system settings page. On the authorized K80 Ultra, run `task test:android-storage` after building to exercise denial, grant and playback on a fresh isolated package. The tree exposes public storage, app files and any configured share. Use `task configure:android-smb DEVICE=$serial` to provision a separate app-private SMB profile via the existing sealed transfer. Append `-- --forget` to remove that profile. Media access is read-only.

### Immersive browsing (M30.1–M30.3)

Grid, images, flat video and VR180 fill the display. Swipe in from a system edge to reveal the bars temporarily. Immersive mode returns after rotation, resume or a trip to Android settings.

Drag slowly for direct control. Flick to coast across pages. Touch the screen to stop and flick again in the same direction to accelerate. The Grid can stop between pages. Fast motion favors cached tiles, visible covers and limited prefetch in the direction of travel. Dynamic sampling resumes as motion slows. Video playback preempts background sampling.

Tap to open, swipe vertically to scroll, pinch to change density or image zoom, and hold to select. Tap with two fingers to toggle the directory tree. System Back dismisses the current view or moves up. In video, tap the centre to pause or resume. The outer 30% on either side steps backward or forward by one minute. Hold a side to scan through keyframes, then release to refine. Hold the centre to switch between flat and VR180, and drag to look around. VR180 and 180_LR / 180_SBS filename hints start in the projected view.

`task test:android-install DEVICE=$serial` installs and upgrades the release and test APKs. It keeps the authorized release installation, checks actual Favorites playback and exit, verifies a temporary test-only data marker across replacement, then removes the test instance. Both packages must have the same signing key as any version being replaced. It refuses to overwrite an existing test installation.

`task test:android DEVICE=$serial` installs a separate signed test package, grants it temporary public access, and drives the existing Favorites and Copy directories in Download. It restores rotation and removes its own test installation. It leaves existing installations alone. The JSON under `dist/` contains status and metrics. The hardware path uses the same MediaCodec, AHardwareBuffer, AAudio and Vulkan YCbCr code as Quest. Unsupported streams fail without CPU video fallback.

### Redmi Turbo 4 Pro compatibility (M26.1)

After a swipe, visible video tiles can rotate even when the Grid stops between pages. Tap a tile to play from its displayed frame. The tile and player distinguish unsupported video, decoder initialization, insufficient resources, a busy decoder, hardware-buffer output, Vulkan and file read failures. Tapping it makes a separate playback attempt. Back returns to Grid and other videos can continue loading.

On the tested Snapdragon 8s Gen 4 phone, 4096×2048 AVC60 VR180 worked. The device's HEVC decoders advertised a maximum width of 7680 and rejected the 8192×4096 HEVC60 sample before decoding. This limit is device-specific. A rejected track also can indicate temporary resource pressure. See the [device measurements](evidence/m26-1-redmi.json).

### Redmi K80 Ultra compatibility (M26.3)

The shared Android player recognizes the regular MediaTek AVC, HEVC and AV1 hardware components. It keeps the codec-selected PRIVATE format for direct Vulkan sampling. After `task build:android`, run `task test:k80-media` with the authorized K80 attached. The test compares a named HEVC decoder on a standard Surface with Gallery thumbnails and playback. It uses existing files and a separate app. See [the measured formats](evidence/m26-3-mtk.json).

### Xiaomi Pad 7S Pro sampling

A long run of interdependent frames can exhaust the thumbnail deadline even when hardware decoding works. Look now reports a thumbnail timeout separately. A dynamic tile uses a real sync frame inside its time slice when available and stores the actual timestamp for playback. The [four 8K checks](evidence/m30-tablet.json) include Main and Main10.

## Thumbnail caching (M30.4–M30.9)

| Platform | Initial GPU target | Initial disk target |
| --- | ---: | ---: |
| Windows Look or Gallery | 2 GiB per process | 32 GiB shared |
| Android phones and tablets | 2 GiB | 16 GiB |
| Quest 3 | 512 MiB across windows | 8 GiB |

These targets allocate nothing up front. The Gallery policy grows the working set when there is headroom, reserves resources for playback and trims under pressure. Windows tracks the rendering adapter's local and nonlocal DXGI segments separately from system RAM. Android combines memory callbacks, available RAM and Vulkan heap information where supported.

Look reuses GPU tiles first. A worker can restore a compatible image or video thumbnail from disk, including the original timestamp, without opening a video decoder. The key accounts for source, file version, time slice, resolution and render policy. Only missing samples need generating. A changed file or an unknown version can require fresh decoding. A network listing is still needed to check the remote identity. Background writes can be skipped under load. A disk error leaves the GPU cache usable.

The default records contain lossless RGBA8 thumbnails after scaling and projection. Treat this local store as sensitive. The thumbnails can remain after the original media is no longer available. Only final thumbnail textures are read back asynchronously and restored. Full video still goes directly from hardware decoder surfaces to GPU sampling.

Windows Look and Gallery share `$env:XDG_CACHE_HOME\gallery\thumbnails` or `$env:LOCALAPPDATA\gallery\thumbnails` when XDG is unset. Use `look.exe --clear-thumbnail-cache` or `gallery.exe --clear-thumbnail-cache` to clear the shared store. Android uses the app's private no-backup directory. The shell-only maintenance entry is `com.dsoyet.look.ClearThumbnails` in the installed app package. Launch it with `am start -S -W -n <package>/com.dsoyet.look.ClearThumbnails` on the selected device under its test lock. The app can repopulate visible items immediately. Clearing leaves original media and connection settings intact.

For a fresh, separate Android test installation run `task build:android-scroll-test`, then `task test:android-scroll DEVICE=$serial -- --phase after --suite scroll`. Choose `disk`, `tablet` or `settings` instead for the other checks. Use `task test:xr-startup -- cache --disk` for Quest. Use `task diagnose:smb-cache` to check two launches against one video in the installed Quest profile. This uses a short-lived request guarded by the Android DUMP permission and does not export the connection profile. The Windows comparison script takes folders of existing real videos and instrumented Release builds. Run `uv run --script windows_cache.py --help` for its arguments. The script isolates the disk cache and preserves the system file cache. See [measured results](ACCEPTANCE.md).

## Automatic Chinese subtitles (M25–M26)

Place sidecars next to the video on local storage or in the configured SMB folder. For `clip-2_180_LR.mp4`, use e.g. `clip-2_180_LR.ja.whisperjav.chinese.srt`. Keep the whole stem, including the segment. Case and Unicode canonical differences are accepted. Separate trailing tags with dots, underscores, hyphens or spaces. An independent `chinese` token wins even after `ja`. Next come zh-CN, zh-Hans or chs, then zh-TW, zh-Hant or cht. Unmarked tracks require Chinese language evidence. Japanese originals, other segments and subtrans intermediates are skipped. Within a language rank, the player tries SRT, ASS, SSA and VTT in that order, breaking ties by normalized and original filename.

The player reads SRT, ASS, SSA and WebVTT up to 8 MiB per file, including UTF-8, UTF-16, GBK, GB18030 and Big5. It supports line breaks, overlapping cues and basic text styles. There is no online lookup, embedded or picture subtitle decoding, karaoke or language picker. The text follows the accepted frame PTS during seeks. Windows draws within Gallery's Surface ownership. Phones and tablets overlay the final Surface. Quest uses a retained transparent layer near the bottom of the window or a head-relative stereo-visible quad in VR180.

For a real sidecar on the headset, `task test:xr-media -- --window-index N --capture-caption` limits playback to the selected flat video, requires muted MetaCam and removes its temporary capture immediately. The optional `task build:xr-test CAPTIONS=1` builds an Operator-only text probe in `dist/look-test.apk` for devices without suitable sidecars. It uses synthetic text in memory over real video. Report such runs separately from automatic discovery. The regular Quest Release APK never enables the probe.

## Sparse samples and folder previews (M31–M32.2)

The Grid uses the same order on Windows, Android, Quest and SMB. Sorting uses direct directory entries and filename extensions only. A directory can contain text or an ambiguous extension such as TS. Look avoids probing the payload to decide its position. The navigation tree keeps its original order.

On Android and Quest each video sample is independently usable. A long GOP or unreadable tail can leave fewer than ten pictures. The tile cycles through the available timestamps while lower-priority work fills gaps. Play starts at the displayed timestamp. Reopening the directory can reuse earlier pictures even if an adjacent seek failed. Failed slots have their own bounded cooldown. A new file version gets a fresh attempt.

A folder progressively shows up to four direct children, with videos first. Each video contributes just the cover slot. A complete directory index takes precedence over a limited listing. Without one Look inspects up to 64 entries and limits candidate work. A very large folder can therefore show a different selection after the first visit. A compatible child texture can also serve the open Grid.

The final labeled image has a separate, checksummed record in the existing Gallery store. The worker displays a stored image before validating the folder and selected child versions. A temporarily stale preview can remain visible during validation or a network outage. Open operations still use the real source. The local store can contain the selected children's basenames for metadata checks along with the final image. SMB records use opaque source identifiers. Treat both stores as private. The existing thumbnail cleanup entry removes these records as well.

## Mobile video gestures (M33)

Spread two fingers to zoom in and pinch to zoom out. Flat video fits the display at 1× and supports up to 8×. Move the midpoint to pan or lift one finger and continue dragging. In VR180 the same gesture changes the vertical field of view from the default 1.465 radians within 30–120 degrees. Drag with one finger to turn. Pause, resume and seek preserve the transform. A paused image redraws in response to input.

### Focused checks

Run `task bench-build` before automated device checks that target a cell. The scripts use the test-only Windows comparator to map device metadata to the same Grid positions. Directory names stay on the host. The released executable has no comparator command.

- `task test:xr-index` checks the M30 regression track without copying media. `task test:xr-startup -- original` measures it on the wall across process restarts. Add `--baseline` only with the matching signed, instrumented M30 test APK at `target/m31-baseline.apk` for an in-place test upgrade.
- `task diagnose:smb-folders` checks folder reuse with the installed Quest profile. It uses the same permission guard as the remote sample check.
- `task build:android-scroll-test` followed by `task test:android-scroll DEVICE=$serial -- --phase after --suite integrated` checks folder previews and injects independent MotionEvent contacts into a fresh test package. The suites `folders` and `pinch` can also run separately.
- `uv run --script windows_folders.py --help` lists inputs for isolated Windows folder measurements. See [the acceptance record](ACCEPTANCE.md) for timing boundaries and limitations.
