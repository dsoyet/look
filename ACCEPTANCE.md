# Look · M3 Quest 3 原生静态 Grid 验收

2026-12-30 在 CS64 和 Quest 3 上通过。使用 [xr-runtime M1](https://github.com/dsoyet/xr/commit/df5d896d17c87d250a9911489e3f141197b8d3b8)、wgpu 31.0.1 和 Khronos Loader 1.1.67。

| 检查 | 结果 |
| --- | --- |
| 构建与部署 | `task test:xr` 调用 `build:xr`、`install:xr`、`run:xr`。Release APK 签名和 ADB 安装成功，NativeActivity 冷启动返回 ok。APK 原生库仅有 arm64-v8a 的 liblook_xr.so 和 libopenxr_loader.so。见 [APK SHA-256 与验收结果](evidence/m3/result.json)。 |
| 渲染路径 | [进程日志](evidence/m3/runtime.log)显示 Adreno (TM) 740、Vulkan、Session FOCUSED、1680×1760×2 交换链，双眼帧计数推进至 720。运行时在双眼 Projection Layer 提交成功后计数。未发现严重 Vulkan 或 OpenXR 错误。 |
| 共享核心 | [Android 入口](android/lib.rs)直接编译 Windows 同用的 scene、layout、gpu 模块及 canvas.wgsl。只克隆运行时设备与队列句柄，初始化时解码四图，走 Canvas 纹理缓存，日志仅记录一次 1280×960 合成。每帧只更新双眼变换并采样同一纹理，无 CPU 像素回读。 |
| Windows | `task build` Release 通过。`task test` 格式、Clippy 和 15 项单元测试全部通过，包括外部设备离屏绘制。Look、Gallery 和 glyphon 仍共用 wgpu 31.0.1。 |

[自动检查](android/test.py)从 MetaCam 黑色背景中定位屏幕，验证宽度、4∶3 比例及横纵分隔线。归一化至 320×240 后，按左上、右上、左下、右下与四张 PNG 逐格比对。为容纳重采样和颜色转换，8 位 RGB 平均绝对误差上限为 21，亮度均方根误差上限为 18。实测最大值分别为 15.60 和 12.35。截图检查排列、内容与颜色，双眼提交由运行时日志验证。

![Quest 3 MetaCam 实拍，日落、雪峰、帆船、月夜](evidence/m3/grid.png)

系统另报 oem_variant 文件缺失及 VolumetricWindowManager 的最低 HzOS SDK 版本元数据缺失，两项均未阻断本次验收。全程使用 ADB 和 Meta VR CLI，无需佩戴头显或 Operator，不改变设备设置。未重复历史 XR 专项、性能基准、长稳或全功能回归。

# Look · Windows wgpu 31 验收

2026-12-30，CS64，RTX 4080 Laptop GPU，2560×1600，175% 缩放，DX12，FFmpeg 9.1。基线为 `c8cdb2f`（wgpu 26.0.1）。升级后使用 [Gallery 63fa8983](https://github.com/dsoyet/gallery/commit/63fa898337c25134ae2e3b3305dee0b95dbcbe21) 和 [glyphon 8c1c2abd](https://github.com/grovesNL/glyphon/commit/8c1c2abdac42b08a4d835022809cd0be13d7fe06)。`cargo tree --locked --all-features -i wgpu` 确认三者共用 wgpu 31.0.1。

## 功能

- `task build`、`task bench-build` 和 `task test` 通过，包括格式检查、Clippy 和全部 14 个单元测试。
- 自动驱动 `dist/look.exe` 打开 `target/fixtures/mixed`。图片方向、文字、中文与 Emoji、Grid 及单文件返回正常。静态 Grid 单选和多选仅在选中格的四角出现浅蓝标记。右键打开目录树后，首次 Esc 恢复带选择的底图，再次 Esc 清空选择，两次均与对应截图逐像素一致。
- 动态 Grid 仅视频格随关键帧变化。实测播放、暂停、继续和返回。基准日志中点击第 4 个样本（PTS 15360），起播误差 0 ticks。Gallery 独占呈现，发出 `Stopped` 后 Look 才重新配置 Surface，恢复原页 4 格并成功打开图片。
- 独立于正常启动，外部自动化在建窗时立即强制置顶可令两个版本均报 `Invalid surface`。已列入 TODO。以上检查使用原生窗口层级。

## 性能

交替运行两版 Release 基准程序，使用同一组 `mixed` 样本。时间单位为毫秒，呈现计时截至应用提交或 Present 返回，未测屏幕扫描输出。

| 指标 | wgpu 26 | wgpu 31 |
| --- | ---: | ---: |
| JPEG / MP4 首帧 P50 | 321.1 / 319.9 | 296.4 / 315.1 |
| PDF / TXT 首帧 P50 | 301.2 / 311.9 | 292.1 / 308.8 |
| 2×2 / 4×4 首个有效格 P50 | 345.0 / 354.7 | 349.5 / 345.3 |
| 2×2 / 4×4 整页完成 P50 | 345.0 / 378.1 | 349.5 / 382.4 |
| Grid 拖动帧间隔 P50 / P95 / P99 | 4.168 / 4.387 / 6.188 | 4.168 / 4.406 / 6.505 |
| 图片拖动输入更新至 Present P50 / P95 / P99 | 4.127 / 8.351 / 8.490 | 4.122 / 8.371 / 8.526 |
| 1080p60 提交帧率（FPS） | 59.989 | 59.947 |
| 视频提交间隔 P50 / P95 / P99 | 16.660 / 17.144 / 18.535 | 16.670 / 17.458 / 18.004 |

`startup.py` 在 JPEG 预热后每项独立启动 5 次，首帧含进程加载。`gridbench.py --mouse --drag 3` 和 `bench.py --mode drag --seconds 3` 各取 3 轮分位数的中位数。Grid 无回退，两版纹理上传量均为 59.12 MiB。

`bench.py --mode play --frames 120 --fullscreen` 播放 H.264 样本。两版均为 D3D12VA 直接采样（`hw=1`、`direct_srv=1`），视频上传和 GPU 复制均为 0 字节，120 帧无丢帧或重复帧。本次短测未发现明显性能退化。

## 平台解耦 · CS64 Windows

2026-12-30，沿用上述机器、DX12 和 `mixed` 样本。基线为解耦前的 `e15c296`。依赖清单和锁文件未变，`cargo tree --locked --all-features -i wgpu` 显示 Look、Gallery 和 glyphon 共用 wgpu 31.0.1。

- `task build`、`task bench-build`、`task test` 通过。格式检查、全功能全目标 Clippy 和 15 项 Release 测试通过，其中 14 项为原有测试。
- 新增的 `draws_into_external_texture_without_a_window` 从桌面设备初始化取得外部 Device 和 Queue，无窗口、无 Surface。向 2×1 的 Rgba8Unorm 离屏视图绘制，读回的背景和色块 RGBA 分别为 `11 12 17 FF` 和 `37 81 C5 FF`。读回仅用于测试。
- 窗口自动化驱动 `dist/look.exe`。图片、文字、静态 Grid、单选及多选五组截图与上一轮 wgpu 31 基线逐像素一致。仅选中格的四角有标记。右键打开目录树后，首次 Esc 恢复多选画面，再次 Esc 恢复无选择画面。图片和文字均可打开并返回。
- 动态 Grid 仅视频格变化。播放、暂停、继续、返回通过。基准版点击第 4 个样本（PTS 15360），起播误差 0 ticks。Gallery 播放期间未见 Look 获取帧或重新配置 Surface。收到 `Stopped` 后依次重新配置、恢复原页 4 格、打开图片并呈现。

### 性能对比

首次单独测量新版时，四种单文件首帧比上述历史记录慢 38–85 ms。为排除跨时段波动，保留原 wgpu 31 基准程序，与新版交替运行。下表沿用上述脚本、样本、轮次和统计口径，单位为 ms，帧率除外。

| 指标 | 解耦前（同轮） | 解耦后（同轮） |
| --- | ---: | ---: |
| JPEG / MP4 首帧 P50 | 363.4 / 392.6 | 361.2 / 394.0 |
| PDF / TXT 首帧 P50 | 346.4 / 357.1 | 348.1 / 367.6 |
| 2×2 / 4×4 首个有效格 P50 | 400.6 / 398.1 | 402.4 / 383.1 |
| 2×2 / 4×4 整页完成 P50 | 400.6 / 423.2 | 402.4 / 426.3 |
| Grid 拖动帧间隔 P50 / P95 / P99 | 4.169 / 4.383 / 6.482 | 4.166 / 4.342 / 6.248 |
| 图片拖动输入更新至 Present P50 / P95 / P99 | 0.379 / 0.715 / 1.216 | 0.380 / 0.721 / 1.109 |
| 1080p60 提交帧率（FPS） | 59.985 | 59.981 |
| 视频提交间隔 P50 / P95 / P99 | 16.601 / 17.215 / 18.437 | 16.598 / 17.152 / 18.381 |

每版 30 次启动中，DX12 初始化 P50 从历史的 265.1 ms 变为同轮的 313.0 / 316.5 ms。TXT 首帧增加 10.5 ms，其中配置完成至首帧为 23.7 / 23.8 ms。Grid 拖动脚本附带的首屏耗时波动较大（400.2 / 453.0 ms），用 `startup.py` 对同一个 `mixed` 目录交替启动各 5 次，首屏为 384.6 / 385.7 ms。两版 Grid 均无回退，纹理上传均为 59.12 MiB。

两版 120 帧 H.264 播放均为 D3D12VA 直接采样（`hw=1`、`direct_srv=1`），上传和 GPU 复制均为 0 字节，无丢帧或重复帧。同轮短测未发现明显性能退化。

## M4 · 2026-12-30

CS64 与 Quest 3。XR 3fab2ba、Gallery 200cf9c、wgpu 31.0.1。普通 APK 的四格真实文件颜色与布局自动比对[通过](evidence/m4/normal.json)。独立 Operator 包在 FOCUSED 下模拟右手 Aim、Trigger、Grip、A/B 和摇杆。核对 [Grid](evidence/m4/grid.png)、[拖动缩放](evidence/m4/zoom.png)、[多选四角](evidence/m4/selection.png)、[目录树](evidence/m4/tree.png)、[命中与导航](evidence/m4/input.log)及[结果](evidence/m4/result.json)。两格命中分别为 0.png、1.png。应用完成返回、翻页、2/3/4 列切换并打开 4-docs。首次 ADB 部署的子目录缺少遍历权限，仅为该测试目录补足读取和遍历位后，12 个文件均可访问。未改系统安全设置。Operator 内置 MediaProjection 不可用，截图通过 MetaCam 取得。

## M5 · 2026-12-30

同一固定屏幕逐项打开 JPEG、TXT、Rust 高亮、Markdown、PDF、DOCX、XLSX、PPTX、ZIP、RAR、CBZ、OBJ。[十二张 MetaCam 原图](evidence/m5/)已分别对照[文件和渲染类型](evidence/m5/result.json)及[预览日志](evidence/m5/preview.log)。验证代表样本，不推断所有编码变体或设备字体可用。

Windows task build、task test（16 项，含 29 个格心与越界射线）、Clippy 通过。图片、文本、Grid、单选、多选与既有基线逐像素一致。树、动态缩略图、播放暂停继续、Stopped 后重新配置及恢复[通过](evidence/m4/windows.log)。沿用上节脚本与口径，JPEG/MP4/PDF/TXT 首帧中位 351.5/366.7/341.6/359.5 ms，2×2/4×4 整页 389.6/387.0 ms。Grid 拖动 P50/P95/P99 为 4.164/4.364/6.359 ms。图片输入到 Present 为 0.439/0.849/1.285 ms，较上节增加 0.059/0.128/0.176 ms。[1080p60 120 帧](evidence/m4/windows-play.json) 59.977 FPS，direct_srv=1，硬解，零上传、零复制、零丢帧。

## M6 · 2026-12-30

CS64、Quest 3 Adreno 740、Gallery 61ae444、XR cb25255、wgpu 31.0.1。以 task test:xr-video 生成本地 AVC MP4，使用右手射线打开普通窗口。[MetaCam 暂停画面](evidence/m6/paused.png)与[双眼合成画面](evidence/m6/flat.png)显示运动测试图。[日志](evidence/m6/play.log)中 c2.qti.avc.decoder 输出 PRIVATE AImage，AHB external=506，640×368 裁剪到 640×360。暂停和恢复位置同为 1,875,000 µs，Seek 前 3,125,000 µs，回到首个同步点后继续递增。停止时共 133 次采集和 1,078 次双眼绘制，成功返回 Grid。

核对 [Gallery 导入代码](https://github.com/dsoyet/gallery/blob/61ae44489c2341549a52c4e02f03658cb1aff324/src/xr.c)和 [XR 接口](https://github.com/dsoyet/xr/blob/cb25255233c37f0f736ffec585d719fc2c42a42d/src/lib.rs)。AImageReader 同步获取等待生产方 Fence。使用运行时设备的 Vulkan 专用内存导入和不可变 YCbCr 采样器，通过 wgpu 原生命令编码器直接绘制至两个眼层。FOREIGN 所有权转换后由运行时提交，下一次修改或销毁前等待该 GPU 提交完成。视频路径没有 CPU 像素回读、上传、软件解码或中间图像复制。结论限于应用可见路径，未测量驱动内部行为。

## M7 · 2026-12-30

- 静态图先在 CS64 DX12 离屏核对[非对称视锥、旋转和背面裁剪](evidence/m7/offline.log)。Quest 测试构建按同一预测时刻两眼姿态和不同视场角计算射线。[姿态记录](evidence/m7/static.log)、[静态双眼图](evidence/m7/static.png)和[分眼颜色](evidence/m7/static.json)确认左青 L、右橙 R 及朝上箭头。
- 1024×512 AVC 动态亮度 SBS 测试视频沿用 M6 硬解链，460 次采集、1,381 次双眼绘制。[沉浸](evidence/m7/stereo.png)、[返回窗口](evidence/m7/window.png)、[反向眼序](evidence/m7/swap.png)均有 ADB 双眼合成截图及[播放日志](evidence/m7/play.log)。[MetaCam](evidence/m7/vr180.png)仅作补充。[结构化结果](evidence/m7/result.json)包含每眼颜色和控制检查。未评估佩戴者立体感、真实物理转头或长时间性能。
- 用相同源码工作树通过设备测试后，固定到已推送的两个 Git 提交。最终 [Release APK](evidence/m7/normal.json) 已安装，FOCUSED、1680×1760×2 及四格像素核对通过。包内只有 OpenXR 两项权限，无 Operator。模拟设备已释放、临时转发已移除、实验属性恢复原值，已卸载本次新增的 Look 测试包。保留普通应用，测试目录样本不写入普通应用。

### 最终 Windows 复核

固定依赖后 Look Release、16 项单测、Clippy 及 Android ARM64 Release 和全特性 Clippy 通过。Gallery Release、10 项单测、Clippy、task check:xr 通过。XR 为 Android 专用库，完成 ARM64 workspace Clippy、Release 示例与真机集成，无 Windows 单测。

针对首轮图片拖动差异，使用既有 bench.py 在同一台 CS64 交替运行 c668381 和最终版各 3 次，每次 3 秒。[输入更新到 Present 各分位的三轮中位数](evidence/m7/windows-drag.json)分别为 0.365/0.703/1.122 ms 和 0.348/0.575/1.067 ms。首轮差异未复现。[最终版 1080p60](evidence/m7/windows-play.json) 提交 120 帧，59.978 FPS，P50/P95/P99 为 16.641/17.064/18.218 ms。D3D12VA 直接采样，零上传、零 GPU 复制、零丢帧及重复帧。结合 M4–M5 的 GUI、Surface 和短基准记录，未见明显退化。

## M8 · Quest 原生音频，2026-12-30

CS64 与 Quest 3，Gallery [87e2ae0](https://github.com/dsoyet/gallery/commit/87e2ae0ce61b56dea1a43c63325694d7fe66d5c3) 独立验收，随后集成 [31591e5](https://github.com/dsoyet/gallery/commit/31591e59ad9b47eb5b20d4f52324343f0b647d77) 复核。XR 沿用 cb25255，wgpu 31.0.1。使用[生成脚本](android/media_fixtures.py)制作 30 FPS AVC，每整秒对应约 50 ms 的白色横条和 1 kHz 短音，AAC 48 kHz 双声道。 [窗口](evidence/m8/flat.png)、[Seek 后](evidence/m8/seek.png)、[双眼 VR180](evidence/m8/vr.png)、[无音轨](evidence/m8/silent.png)为 ADB 合成截图，另有[首轮 MetaCam](evidence/m8/metacam.png)。

- [独立验收](evidence/m8/audio.json)中暂停与恢复 PTS 同为 3.200 s，向前跳转后从 65 s 同步帧重启音频。[日志](evidence/m8/audio.log)记录 c2.android.aac.decoder 解码、AAudio 时间戳、写入和播放进度。[AudioFlinger](evidence/m8/flinger.log)确认本进程有活动输出轨。VR180 排空前最后一个采样点报告一次 xrun，576,512 帧全部排空。
- [集成复测](evidence/m8/integrated-audio.log)以缩略图的实际 3.600 s 起播，暂停和恢复均为 6.733333 s。向后 Seek 重置到零，停止后回到 Grid。该交互段调度器丢弃了 4 帧。VR180 从 0.600 s 开始，547,712 个音频帧全部排空。无音轨样本预滚 8 帧，呈现 142 帧后正常结束。再次确认 [AudioFlinger 活动输出](evidence/m8/integrated-flinger.log)。
- 以下使用[集成结果](evidence/m8/integrated-audio.json)。按绘制时的视频 PTS 减去 AAudio 播放时间戳推算的媒体位置，仅取 timestamp 样本。漂移取末四分之一与首四分之一的有符号误差中位数之差。未将 XrTime 与单调时钟直接相减。结果覆盖输出通路及调度，未测物理发光与声压时差或主观听感。

| 阶段 | 样本数 | 绝对误差 P50/P95/P99，ms | 漂移，ms |
| --- | ---: | ---: | ---: |
| 窗口 | 29 | 12.916 / 30.187 / 32.708 | −1.376 |
| 恢复 | 19 | 20.771 / 30.854 / 31.146 | +8.813 |
| Seek 后 | 29 | 14.083 / 27.709 / 29.479 | +5.500 |
| VR180 | 103 | 14.104 / 25.729 / 27.812 | −2.271 |

## M9 · Quest 动态缩略图，2026-12-30

实际目录含 16 项，含图片、带音轨和静音视频、图文混合的文件夹组合预览。Meta XR Operator 切换布局，用 MetaCam 连续取图。对照首行两个格子内部的平均 RGB 绝对差，范围为 0–255。

| 布局 | 截图 | 视频 | 静态图片 |
| --- | --- | ---: | ---: |
| 2×2 | [前](evidence/m9/grid2-a.png) · [后](evidence/m9/grid2-b.png) | 170.204 | 0.594 |
| 3×3 | [前](evidence/m9/grid3-a.png) · [后](evidence/m9/grid3-b.png) | 131.258 | 0.725 |
| 4×4 | [前](evidence/m9/grid4-a.png) · [后](evidence/m9/grid4-b.png) | 182.420 | 0.881 |

[日志](evidence/m9/grid.log)中两项可见视频首张于 18:31:32.368、.454 入缓存，首批后续样本于 .931 到达。首个视频十张均已缓存，约三秒切换。4×4 填满后缓存维持 106 项，轮换期间未重新打开解码器。进入子目录时取消两项，滚动另取消两项。文件夹合成含一张视频。静音采样与播放互斥，按打开和关闭记录统计视频解码器峰值 1，停止后为 0。纹理缓存峰值 69,676,800 字节，预算 134,217,728 字节，未计驱动和解码器池。[结构化结果](evidence/m9/grid.json)

[点击](evidence/m9/selected.png)时，显示、选中和首帧均为 3.600 s，从 3 s 同步点预滚 18 帧。[静态模式](evidence/m9/fixed.log)只生成一张，起播于 9 s。[1.5 秒间隔](evidence/m9/rotate.log)点击第三张，显示与起播均为 18 s。[配置验证结果](evidence/m9/options.json)记录实际切换序列。首轮 NDK 缩略图线程报告未附加 JVM，修正后配置复测与[普通 APK](evidence/m9/normal.log)均无此错误。普通包已安装，FOCUSED，十张采样和轮换通过。包内仅 OPENXR、OPENXR_SYSTEM 权限，无 Operator。测试包已卸载，模拟输入、转发、日志级别和实验属性已恢复。

<a id="quest-m10"></a>

## M10 · Quest 硬解能力，2026-12-30

[设备能力查询](evidence/m10/codecs.json)来自 Quest 3 Android 14 API 34，系统构建 52270740038100520。常规 c2.qti.avc.decoder、c2.qti.hevc.decoder、c2.qti.av1.decoder 分别声明 AVC High L6.2、HEVC Main/Main10 High Tier L6.2、AV1 Main 8/10 L6.1，尺寸帧率查询均接受 4K 和 8K 的 30/60 FPS。三个 low_latency 变体均拒绝 8K60。仅下表九项做了播放实验，其他组合不能据此推定。

[样本](evidence/m10/samples.json)为 6–7 秒本地 MP4，复用 Gallery 的 AVC、AV1 8-bit 及两条 8K HEVC 码流，其余在 CS64 生成，均带 AAC。点击默认第一张，按其实际 PTS 播到 EOS。8 位对应 QTI NV12 UBWC 0x7fa30c06、Vulkan external 506；10 位对应 QTI TP10 UBWC 0x7fa30c09、external 654。硬件分配和裁剪分开记录，例如 4K HEVC 从 3840×2176 裁至 3840×2160。四组 HEVC 输出 Android 扩展色彩标准 77，复核后按 [AOSP ColorUtils](https://android.googlesource.com/platform/frameworks/av/+/master/media/module/foundation/ColorUtils.cpp) 分离矩阵系数，再测确认 Vulkan 709、窄范围。10 位精度证据限于解码到 GPU 采样，最终双眼目标是 sRGB。

| 样本与截图 | 首帧 ms | 出队 FPS | 视频 FPS | 稳态 FPS | 视频间隔 P50/P95/P99，ms | XR 复用帧 | 图形/PSS MiB | 音画绝对 P95 ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [AVC 8 1080p60](evidence/m10/avc.png) | 127.3 | 58.88 | 58.98 | 59.92 | 14.4/29.0/31.2 | 88 | 187.9/258.5 | 14.33 |
| [HEVC 8 4K60](evidence/m10/main.png) | 157.6 | 58.87 | 59.01 | 60.21 | 14.5/29.0/32.1 | 86 | 197.1/272.9 | 16.27 |
| [HEVC 10 4K60](evidence/m10/main10.png) | 156.6 | 58.87 | 59.00 | 60.05 | 14.5/28.8/30.4 | 88 | 201.7/278.5 | 16.21 |
| [HEVC 10 8K30](evidence/m10/eight30.png) | 255.0 | 29.45 | 29.44 | 30.05 | 29.4/45.7/51.3 | 247 | 249.3/317.5 | 32.88 |
| [HEVC 10 8K60](evidence/m10/eight60.png) | 403.8 | 58.77 | 58.84 | 60.20 | 14.3/29.9/31.2 | 88 | 249.5/292.2 | 15.77 |
| [AV1 8 4K60](evidence/m10/av1.png) | 175.1 | 58.99 | 59.03 | 60.05 | 14.2/29.0/30.7 | 88 | 197.7/268.1 | 15.08 |
| [AV1 10 4K60](evidence/m10/av1-10.png) | 156.9 | 58.89 | 59.00 | 60.05 | 14.4/29.0/30.9 | 88 | 201.6/273.2 | 15.81 |
| [HEVC 10 VR180 8K30](evidence/m10/vr30.png) | 270.7 | 29.54 | 29.47 | 29.99 | 28.6/44.5/45.8 | 286 | 241.3/315.9 | 32.29 |
| [HEVC 10 VR180 8K60](evidence/m10/vr60.png) | 318.9 | 58.88 | 59.01 | 60.17 | 14.2/29.0/30.7 | 87 | 241.8/321.1 | 15.67 |

- [完整矩阵](evidence/m10/matrix.json)含解码、视频、双眼绘制和预测显示时刻各自的间隔分位。首帧从 Gallery 打开视频到首次双眼命令录制，含预滚。全段 FPS 用首末事件间隔计算，稳态排除前 0.5 s 的音频起播。解码以应用取到非空输出为准。视频以不同 PTS 的双眼绘制为准，XR 重用上一张视频的次数单列，双眼成对计一次，实测 71.46–71.80 Hz。VR180 是 7680×3840 SBS，先以窗口启动，再按 A 进入双眼模式；另列 vr_video 统计沉浸部分。未测物理扫描输出。
- [各样本日志和内存快照](evidence/m10/)保留播放时的 dumpsys meminfo 与 KGSL。图形为 Graphics 归因，PSS 含共享内存分摊，不应相加。九组均正常结束，源帧计数与出队总数相符，预滚另列，零重复解码 PTS、零调度丢帧、零应呈现而未绘制的帧。根据 [Gallery 导入与绘制路径](https://github.com/dsoyet/gallery/blob/31591e59ad9b47eb5b20d4f52324343f0b647d77/src/xr.c)及日志核对，应用视频像素回读、上传和中间 GPU 复制均为零。未测驱动内部行为。
- 九组在最后一个 AV 采样点均有一次 xrun，PCM 此时已写完，最终播放数等于写入数。仅验证这些短样本的播放、时间戳和资源释放，未验收主观听感、HDR、任意码率或持续负载。

### CS64 Windows 回归

固定 Gallery 和 XR 提交后，Look 的 Windows Release、16 项测试、Clippy、Android ARM64 Release 和全特性 Clippy 通过。Gallery Windows Release、11 项测试、Clippy 及 task check:xr 通过。未改动 Windows 音频和 D3D12VA 后端。

- [界面回归](evidence/m10/accept.log)与同机历史图片、文本、四格、单选及多选截图逐像素一致。动态视频格发生变化，其余静态格保持不变。点击、暂停、继续及返回通过。[交接记录](evidence/m10/ui.log)含 direct_srv、Stopped、restore、重新配置和恢复 Grid。
- [既有短基准](evidence/m10/bench.log)五轮 JPEG/MP4/PDF/TXT 首帧中位 302.8/325.9/297.0/311.9 ms，2×2 和 4×4 整页 346.3/358.3 ms。三轮图片拖动到 Present 的分位中位数 0.354/0.591/1.091 ms，M7 为 0.348/0.575/1.067 ms。Grid 首轮汇总 P99 7.403 ms 高于 M5 的 6.359 ms。[同机交替复测](evidence/m10/paired-grid.json)使用原 gridbench.py，动态 2×2 鼠标拖动各 3 秒、每版三轮。1a2a23d 的 P50/P95/P99 中位数 4.167/4.345/7.538 ms，当前版 4.164/4.358/6.375 ms，未复现退化。
- [1080p60 120 帧](evidence/m10/31-paired-play.json)与 M7 同为 59.978 FPS，P50/P95/P99 为 16.686/17.225/18.140 ms。带音轨的 [30 FPS 样本](evidence/m10/audio.json)音画误差 P95 为 2.438 ms，包括 242 ms 音频启动等待的全段为 28.160 FPS。[Gallery 4K](evidence/m10/gallery-play.log)为 29.996 FPS，[8K VR180](evidence/m10/gallery-vr.log)为 59.952 FPS，均恢复预览。四条播放记录均为硬解直接采样，播放期间无上传、中间复制、丢帧或重复帧。

## M11、M12、M14 · 2026-12-30

CS64 从 Look 1ff25f9、Gallery 31591e5、XR cb25255 开始。集成测试用本地依赖，验收后锁定 [XR 4b4e2b9](https://github.com/dsoyet/xr/commit/4b4e2b9bc6d06ba1992658ba15ea9b1157bb7968) 和 [Gallery b3c1626](https://github.com/dsoyet/gallery/commit/b3c16264c2a17c93cea3fc04312b4bed6b438d91)，wgpu 31.0.1。[锁定构建](evidence/m14/locked.log)通过 Windows Release、16 项单测、Clippy、ARM64 普通和测试 APK、Android 全特性 Clippy。Gallery Windows Release、11 项测试、Clippy、check:xr 和 XR 的 M0 Release、workspace Clippy 通过。Quest 3 由单个执行者串行操作。

### M11 · Quad

- [实际提交](evidence/m11/quad.log)显示系统上限 8192×8192、32 层。1280×960 RGBA8 sRGB 交换链有 3 张图，使用可变 UNORM 视图直绘编码后的 Canvas。沿用一个 Vulkan 设备及队列、双眼 1680×1760 Projection。二维屏幕保持 2.4×1.8 米、距离 2 米。视频打开后改用 Projection，结束后重新提交 Quad。
- [静态结果](evidence/m11/result.json)中，第 180 到 1080 帧约 12.5 秒，Quad 更新累计保持 4，Canvas 新上传 0。每帧仍向合成器声明已有图像。移动光标、预览加载及动态缩略图会更新内容。
- Meta XR Operator 验证 [Grid](evidence/m11/grid.png)、[图片缩放拖动](evidence/m11/zoom.png)、[文字](evidence/m11/text.png)、[PDF](evidence/m11/pdf.png)、[树](evidence/m11/tree.png)、[进入目录](evidence/m11/docs.png)和 [VR180](evidence/m11/vr180.png)。图片放大至 1.14 后偏移从 (−33.0, −33.5) 变为 (−250.6, −148.7)。
- 锁定提交后普通包通过 [MetaCam 颜色及布局检查](evidence/m11/normal.json)。[四格](evidence/m11/normal.png)有效范围 732×549，四格 RGB 平均绝对误差为 9.10、13.34、15.25、3.65，均在原阈值内。未实测不支持可变交换链的回退设备。截图不代表光学清晰度。

### M12 · Passthrough

- [运行时记录](evidence/m12/layers.log)确认 XR_FB_passthrough 扩展和系统能力均可用。Operator 右摇杆按压由黑底切换至 MR，点击打开图片并返回，普通视频以透明背景 Projection 叠在透视层上。A 进入 VR180 时暂停并释放透视，视频结束回到 Quad 后恢复 MR，再按摇杆关闭。两次启动、两次暂停和释放。
- [状态及截图比较](evidence/m12/result.json)保留虚拟屏幕区域的平均差和顶部区域是否非黑。MetaCam 在 MR 中能捕获屏幕外背景，原始 MR 帧仅在 CS64 本地统计后删除，未上传现实环境图像。无法由此确认透视准确性、主观体验或其他系统的授权行为。[普通包清单](evidence/m12/permissions.log)只有两项 OpenXR 权限与联网权限，无相机、存储权限或 Operator 层。

### M14 · 只读 SMB

CS64 使用本轮创建的临时只读共享、独立限时账号和样本子目录。Quest 3 经局域网认证连接，协商 SMB 3.1.1，客户端强制签名。未修改防火墙或 SMB 安全策略。测试结束删除共享、账号、样本副本和测试包，释放模拟输入及本轮转发并恢复临时属性。普通包保留本地启动。

- [浏览日志](evidence/m14/browser.log)及 [Grid](evidence/m14/grid.png)、[图片](evidence/m14/image.png)、[PDF](evidence/m14/pdf.png)验证三种密度、树、子目录进退、静态预览及视频格。[动态格](evidence/m14/rotate.log)第 3 号样本显示、点击与首帧均为 2,450,000 µs。换页与打开视频会取消过期任务。
- [控制与中断](evidence/m14/browser.json)在 72 秒样本中暂停、继续后仅关闭临时账号的 SMB 会话。Seek 触发偏移 42,205,184 的读失败，重新认证并核对文件版本后继续至 70.2 秒，停止并返回 Grid。此段有 1 次视频队列耗尽、4 帧调度丢帧。未测试长期断网。取消不会抢占正在进行的 SMB 命令。
- [离线短读测试](evidence/m14/m14-source-check.log)使用临时模拟来源验证分段读取、Seek、EOF、取消、淘汰及静态临时文件限制和清理。每个流上限 32×256 KiB，静态解析单文件 64 MiB、总计 128 MiB。压缩包队列每轨最多 32 包，视频 12 MiB、音频 1 MiB，另各允许一个有上限的在途包。

| 网络 Main10 60 Hz | 打开至首帧 ms | 首帧读取 / 总字节 | 活跃读取 Mb/s | 全段 / 稳态 FPS | 音画绝对误差 P95 ms | 视频队列耗尽 / 丢帧 |
|---|---:|---:|---:|---:|---:|---:|
| [3840×2160](evidence/m14/main10.log) | 366.2 | 5,767,168 / 21,876,536 | 184.64 | 57.843 / 59.928 | 14.437 | 0 / 0 |
| [7680×3840 SBS VR180](evidence/m14/vr60.log) | 710.4 | 1,835,008 / 8,934,987 | 151.35 | 57.831 / 59.961 | 14.541 | 0 / 0 |

[完整数据](evidence/m14/streams.json)中 open_to_draw_ms 从 Look 发起打开算起，first_ms 从 Gallery 原生打开算起。活跃读取按压缩字节除以实际读调用耗时，不含鉴权、等待及空闲，不能外推链路峰值。全段按首末不同 PTS 的绘制时刻计，稳态排除首 0.5 秒。每段均从缩略图 883,333 µs 起播，420 帧全部解码，53 帧预滚，367 帧呈现，正常结束。均为 c2.qti.hevc.decoder、10 位 AHB 外部格式 654。两例未观察到持续网络或解码饥饿。4K 有一次音频 xrun，保留 M13 跟进。核对 SMB 只读路径和 Gallery 原生绘制路径，首帧无需完整下载，无服务端转码、应用 CPU 像素回读或中间 GPU 复制。未测驱动内部复制与物理扫描输出。

### CS64 Windows 短回归

[常规窗口](evidence/m14/windows/accept.log)通过 Grid、选择、树、图片、[PDF](evidence/m14/windows/pdf.png)、文字及动态格检查。[交接日志](evidence/m14/windows/ui.log)验证按显示 PTS 起播、暂停继续、Stopped、重新配置、恢复 Grid 和图片。外部强制 HWND_TOPMOST 时 [1ff25f9](evidence/m14/windows/1ff25f9-topmost.log) 与 [本版](evidence/m14/windows/M14-topmost.log) 均能复现 Invalid surface，仍属原 TODO。

[本轮短基准](evidence/m14/windows/windows.json)和历史运行的绝对耗时有差异。[同机三轮交替](evidence/m14/windows/paired-windows.json)中基线 → 本版中位数如下，单位 ms。四格首屏慢 29.2 ms，两组范围重叠，未见跨场景一致退化。

| 指标 | 1ff25f9 | M14 |
|---|---:|---:|
| JPEG / MP4 / PDF / TXT 首帧 | 399.8 / 386.0 / 346.0 / 361.3 | 374.6 / 389.1 / 353.7 / 360.4 |
| 四格 / 十六格整页 | 454.0 / 504.3 | 483.2 / 488.2 |
| Grid 帧间隔 P50 / P95 / P99 | 4.170 / 4.795 / 8.363 | 4.166 / 4.720 / 7.696 |
| 图片输入到 Present P50 / P95 / P99 | 4.100 / 8.355 / 8.580 | 4.108 / 8.344 / 8.589 |

[1080p60 的 120 帧](evidence/m14/windows/31-paired-play.json)为 59.987 FPS，间隔 16.667 / 17.125 / 17.353 ms。[WinMM 30 Hz 样本](evidence/m14/windows/audio.json)含启动为 28.928 FPS，音画误差 P95 为 2.437 ms。均为 D3D12VA 直接 SRV，播放上传、中间复制、重复与丢帧均为零。

## M15

2026-12-30 在 CS64 通过 Wi-Fi ADB 串行驱动 Quest 3，Android 14，系统 52270740038100520。使用 Look Test、Meta XR Operator 与 MetaCam，无需佩戴。基线 Look 966343d、Gallery b3c1626、XR 4b4e2b9。wgpu 保持 31.0.1。

`task test:xr-hdr` 的[样本定义](evidence/m15/charts.json)与[运行时记录](evidence/m15/hdr.log)覆盖四段 1024×512 HEVC。窗口和 VR180 分别捕获同一暂停帧，检查中性灰、灰阶顺序和六个彩条的主次通道。[采样数据及格式全集](evidence/m15/hdr.json)包括窗口八列以及 VR180 视野内的中间六列。下表为 MetaCam 8 位灰阶中值，HDR 参考亮度为 0、1、10、50、100、203、400、1000 cd/m²。

| 样本 | 窗口 | VR180 |
|---|---|---|
| BT.709 8 位限幅 | [0 36 73 109 146 182 219 255](evidence/m15/sdr709.png) | [36 73 109 146 182 219](evidence/m15/sdr709-vr.png) |
| BT.601 8 位全幅 | [0 36 74 109 146 182 219 255](evidence/m15/sdr601.png) | [36 73 109 146 182 219](evidence/m15/sdr601-vr.png) |
| BT.2020 PQ 10 位限幅 | [0 27 89 163 196 222 242 255](evidence/m15/hdr10.png) | [27 89 163 196 222 242](evidence/m15/hdr10-vr.png) |
| BT.2020 HLG 10 位全幅 | [0 27 89 163 196 222 242 255](evidence/m15/hlg.png) | [27 89 163 196 222 242](evidence/m15/hlg-vr.png) |

四例均用 c2.qti.hevc.decoder 硬解和 Vulkan 直接采样外部 AHB，8 位 external=506、10 位 external=654。PQ 静态元数据含 MaxCLL 1000、MaxFALL 400。应用只在采样时执行一次矩阵与范围转换，浮点着色至 sRGB 输出。测试截图由合成器外部采集。未测驱动内部复制。

**HDR 转 SDR 通过。原生 HDR 未验收。** 当前运行时列出 XR_FB_color_space、XR_KHR_composition_layer_color_scale_bias 和 XR_META_passthrough_color_lut。可用色域含 REC2020、REC709、P3、ADOBE_RGB、QUEST、RIFT_CV1、RIFT_S、UNMANAGED，交换链格式含 R16G16B16A16_SFLOAT。运行时未提供可确认的 PQ 或 HLG 显示传递函数，使用默认色域、R8G8B8A8_SRGB。截图无法测量物理亮度。

## M16

[运行时](evidence/m16/hands.log)启用 XR_EXT_hand_tracking、XR_FB_hand_tracking_aim，左右 tracker 创建成功，xrLocateHandJointsEXT 从非活跃切换为活跃。`task test:xr-hands` 在真机注入 [Operator 合成姿态](evidence/m16/hand-operator.jsonl)，[全部断言通过](evidence/m16/m16.json)。从[指向](evidence/m16/hand-aim.png)到[拖动翻页](evidence/m16/hand-scroll.png)，食指捏合仅一次命中 (319.9, 240.2) 的第 5 项，进入[图片](evidence/m16/hand-preview.png)。[双手捏合](evidence/m16/hand-pinch.png)将宽度从 2.4 m 调至 3.730 m，[双拳](evidence/m16/hand-fist.png)同时改变中心和旋转。

Operator 没有独立的中指和无名指捏合预设。这些组合、滞回、回中、追踪丢失、Touch 切换和双手互斥由确定性姿态单测覆盖。未使用真人手部，未测真实遮挡、舒适度或识别率。

## M17

`task test:xr-spatial` 通过。用 Operator 模拟右手控制器，在[平面](evidence/m17/flat.png)上标定一次 VIEW 与初始双眼中心的偏移。按住 Grip 与摇杆点击，平移并转动 0.13 rad，再用 Grip 与摇杆[缩小并移远](evidence/m17/transformed.png)。宽度从 2.400 调至 2.031 m，切换到 [1.2 rad 曲面](evidence/m17/curved.png)。运行时启用了 XR_KHR_composition_layer_cylinder，静止期间跨帧复用第 43 次更新的 Canvas。

[变换及命中记录](evidence/m17/m17.json)中，变换后平面左下格命中 (334.4,720.2)，曲面右上目录、其中的[图片](evidence/m17/picture.png)与右下视频分别命中 (963.4,240.4)、(330.6,240.4)、(963.3,720.5)。[图层日志](evidence/m17/m17.log)记录了 MR 中曲面、视频投影、[VR180](evidence/m17/vr180.png) 隐藏透视及普通窗口、恢复普通投影与透视、停止后返回曲面。往返前后中心、旋转、尺寸和曲率相同。未采集真实房间画面。

MetaCam 画面逐通道平均绝对差按 0–255 计。平面变换 27.055，切曲面 5.420，[返回](evidence/m17/returned.png)相对曲面 0.315，[复位](evidence/m17/reset.png)相对初始 0.609。单个 OpenXR Session 和 Vulkan 适配器。

另在临时测试构建中跳过申请 Cylinder 扩展，触发 [Projection 网格回退](evidence/m17/mesh/m17.log)。同一台头显的[控制器序列](evidence/m17/mesh/m17.json)通过，[曲面](evidence/m17/mesh/curved.png)和[返回](evidence/m17/mesh/returned.png)的平均差为 0.167，复位差为 0.458。普通构建仍按运行时能力选择原生层。未在缺少该扩展的其他机型上测试。

## M18

`task test:xr-windows` 通过。CS64 仅临时共享两个样本，Quest 协商签名 SMB 3.1.1。[双窗](evidence/m18/two-sources.png)分别浏览 SMB 根和本地 local 子目录。分别选择同名但内容不同的 0.png，独立改变[窗口位置与宽度](evidence/m18/selected.png)。一窗宽 2.400 → 2.118 m，另一窗 0.960 → 0.727 m，各上移 0.09 m。每步核对另一窗空间参数，并核对取消 SMB 选择后本地文件仍被选中。

[普通视频与本地 Grid](evidence/m18/video-and-local.png)进入 [VR180](evidence/m18/immersive.png) 时只提交视频 Projection。[返回](evidence/m18/restored.png)后两个窗口的几何状态不变。SMB 视频占用解码器时本地视频请求停留在 Grid。停止 SMB 视频后本地视频成功起播。播放中[关闭本地窗口](evidence/m18/closed-local.png)释放了 12 个导入图像对应的播放器和槽 1，随后只提交一个 Quad。关闭时 Grid 有 0 个在途任务、4,915,200 字节缓存待释放。取消活跃采样任务由确定性测试覆盖，未测 GPU 驱动回收延迟。

[状态记录](evidence/m18/m18.json)与[日志摘录](evidence/m18/m18.log)显示一个进程、一个 Session、一个 Adreno 740 适配器。两个 Browser 分别比较其 Device 和 Queue 与运行库句柄，均相同。使用一份共享 Canvas、字体和缩略图采样器。普通 APK 保留可选手部支持，无 Operator、实验功能或测试专用权限。真机测试只安装 Look Test，已释放模拟输入、转发、测试配置和包，删除临时只读共享、账号和样本。

### CS64 Windows 回归

Look、Gallery 的 Release 构建、Clippy 与测试通过。Look [25 项](evidence/m18/windows/tests.log)，Gallery 11 项。XR 原示例和 Look Android Release 构建与 Clippy 通过。三仓库 wgpu 31.0.1。Look 使用 Gallery `e7ed2fc31b667d9ef6c786c2fc9a6c526d034ca6` 和 XR `eb0d57b61a2520b2a01fd1f6486e852eb61a1106`。

[Windows 自动操作](evidence/m18/windows/accept.log)覆盖 GPU Grid、[多选](evidence/m18/windows/multi.png)、树、图片、PDF、文字和动态缩略图。Grid、单选、多选、图片、文字与基线截图逐像素一致。[事件记录](evidence/m18/windows/ui.log)核对非首帧 PTS 起播、暂停、继续、Stopped、Surface 交还与图片恢复。DX12、D3D12VA 直接 SRV、WinMM 路径沿用原实现。[1080p60](evidence/m18/windows/play.json)和[带音频的 540p30](evidence/m18/windows/audio.json)各提交 120 帧，分别 59.981 和 27.956 FPS，含启动。后者音画偏差 P95 为 2.271 ms。两例丢帧、重复、视频上传与 GPU 复制字节均为零。

[三轮交替短基准](evidence/m18/windows/paired-windows.json)中位数，单位 ms。Grid 间隔和图片提交延时列出 P50 / P95 / P99。

| 指标 | 966343d | M18 |
|---|---:|---:|
| JPEG / MP4 / PDF / TXT 首帧 | 348.352 / 415.056 / 370.954 / 393.290 | 358.530 / 398.283 / 356.024 / 386.356 |
| 四格 / 十六格首屏 | 412.952 / 418.549 | 410.478 / 419.417 |
| Grid 拖动帧间隔 | 4.168 / 4.358 / 6.259 | 4.167 / 4.363 / 6.931 |
| 图片更新到呈现 | 0.479 / 0.873 / 1.318 | 0.515 / 0.923 / 1.398 |

JPEG 首帧增加 10.178 ms，Grid 拖动 P99 增加 0.672 ms，图片更新 P95 增加 0.050 ms。其余首帧指标有升有降。短样本无法证明完全没有性能变化。本轮不重跑已验收的本地与 SMB 8K60 Main10 专项。M13、音频 xrun、长播、功耗与温度留在 [TODO](TODO.md)。

真机记录按阶段采集。手势序列完成后补充了跨窗按压期间的组合键保护、跳过渲染时的输入中断及后台任务收尾。M17、M18 使用包含这些调整的集成代码。依赖发布后以固定 SHA 重建并复查 Clippy、单元测试、[两种 APK 的清单与内容](evidence/m18/packages.json)。最终包未覆盖设备上原有的普通应用。

## M19 · Quest 3 本地公共存储（2026-12-31）

CS64 和 Quest 3（Android 14，API 34）常规验收通过。[结构化结果](evidence/m19/result.json) · [构建、正式包安装和启动](evidence/m19/release.log) · [授权说明](README.md#local-files-and-touch-m4m5-m19)

### 授权和来源

- 使用 `task build:xr-test` 构建两份 Release APK，核对 classes.dex 和 liblook_xr.so 逐字节相同。仅独立测试包包含 Operator。ADB 指定 Quest 3，Meta XR Operator 输入，Meta VR CLI 调用 MetaCam 截图。无人佩戴，未更改 Root、休眠或系统安全配置。
- 默认未授权时[树中仅有 files](evidence/m19/denied.png)，[应用专属 Grid](evidence/m19/denied.log) 正常。仅对 com.dsoyet.look.test 使用开发测试 AppOps 授权，冷启动进入[公共根](evidence/m19/public-root.png)。ADB 在 /sdcard 创建独立的 !LookM19-a793-0 至 -7，覆盖首屏和相邻预取页。只操作本轮样本。Movies、Download、DCIM 和 Pictures 已核对目录存在，未进入用户媒体目录。
- 临时只读 SMB 共享仅监听 CS64 回环地址，通过 ADB reverse 接入。授权后仍优先启动签名 SMB 2.0.2。[透明树](evidence/m19/sources.png)依次切到 files、sdcard，再按 B 逐级返回 files、SMB，[日志](evidence/m19/sources.log)确认路径和 Grid。恢复默认权限、冷启动后仍可[浏览 SMB 和 files](evidence/m19/smb-denied.png)，[公共根消失](evidence/m19/smb-denied.log)。此项验证来源切换与枚举，测试共享中的 PNG 显示通用文件图标，未复测 M14 的远程媒体播放。

### 公共文件

- 从首格进入 !LookM19-a793-0，再进入 Media。[Grid](evidence/m19/grid.png) 与[后续采样](evidence/m19/rotate.png)中的两个视频格均变化。打开[图片](evidence/m19/image.png)及两个视频。[路径与播放日志](evidence/m19/public.log)记录原始 /sdcard 路径。ADB 回读三份文件的 SHA-256 与部署源全部相同，测试包外部目录播放后占用 16 KiB。
- [本地入口](android/platform.rs)调用固定版本 Gallery 的 [Video::open](https://github.com/dsoyet/gallery/blob/e7ed2fc31b667d9ef6c786c2fc9a6c526d034ca6/src/android.rs)，直接把原文件描述符和长度交给音视频读取器。缩略图沿用本地 sample，未进入 SMB 暂存或流式缓存。代码和运行日志共同确认无需整文件复制或预下载。两段均为 c2.qti.avc.decoder hardware=1，Vulkan AHB → XR 双眼直接采样，分别导入 338、126 帧。零拷贝指应用视频路径，未测驱动内部复制。
- 普通视频按第 6 号缩略图 PTS 46.8 s 起播，[暂停](evidence/m19/paused.png)和继续均为 48.333333 s，摇杆[定位至开头](evidence/m19/seek.png)。第二段在 7.8 s 起播，切换 VR180 后记录 eye_order=0,1。首次截图时短片已结束，重新从较早样本起播，在 1.4 s 暂停取得 [VR180 画面](evidence/m19/vr.png)，[继续并返回](evidence/m19/vr.log)。首次两段播放中，非暂停 timestamp 音频时钟与画面 PTS 绝对差中位数分别为 15.948 和 13.666 ms。
- Windows `task build`、`task test`（格式、Clippy、25 项单测）通过。未修改 Gallery、XR 或依赖，未重复 HDR、高分辨率和性能专项。M13 保留。

清除模拟输入、端口映射、临时共享、测试包与公共样本，恢复实验属性。通过 `task install:xr` 安装正式包，核对设备与本地 APK SHA-256 相同。系统授权页可打开，正式包保持默认未授权。`task run:xr` 冷启动进入 FOCUSED，Adreno 740 Vulkan 双眼提交正常。

## Quest 3 全局测试锁 · 2026-12-31

CS64，Look f54e681 的现有测试 APK，公共工具固定到 [XR 815aa07](https://github.com/dsoyet/xr/blob/815aa071a15a1db4cf6b16393103cc629efc65bb/quest-test.ps1)。在独立进程持有 `Global\Quest3-XR-Test` 时，`install:xr`、`test:xr-hands`、`test:xr-lock` 的零等待验证均在设备操作前超时。

并发发起 Physics `task script` 与 Look `task test:xr-lock`。[主机时间线](https://github.com/dsoyet/xr/blob/815aa071a15a1db4cf6b16393103cc629efc65bb/ACCEPTANCE.md#shared-quest-3-lock--2026-12-31-cs64)显示 Look 等待 28,612 ms，于北京时间 02:59:50.674 获取锁，晚于 Physics 清理并释放。随后安装 Look Test、部署一张样图、冷启动，FOCUSED 后 Operator 右扳机命中 index=0，日志记录打开 0.png。静音 MetaCam 生成 1024×1024 PNG。释放输入、停止应用、移除转发、恢复临时属性、删除样图及卸载本次测试包后，于 03:00:07.314 释放。两项任务退出码均为 0。

`dist/quest-20261231-025954/` 本地保留 lock.log 与 lock.png。复查无新增测试包、进程、转发、设备样本或锁记录，MetaCam PLAY_AUDIO 保持 ignore，既有安装及缓存进程保留。未重复历史功能、媒体或性能验收。

## M20–M22 · 2026-12-31

CS64、Quest 3，基线 Look bdf2295 + Gallery e7ed2fc，仅给旧定位路径添加计时。候选固定 [Gallery 10765cc](https://github.com/dsoyet/gallery/commit/10765cc4666751cd3827c009a9b5baafb3b3ea41)。保留 wgpu 31.0.1 和 xr-runtime eb0d57b。XR main 815aa07 相对库版本只变更测试工具和文档，公共锁固定在 815aa07。所有真机事务使用该锁并明确选择 eureka。Operator 临时包只读访问已有 Movies 原件，结束后卸载。正式包复用原授权和 Keystore，未更改共享、权限、凭据或媒体。没有上传原始日志或截图。

### M20

正式配置存在，未发现待导入文件。Keystore 解密、解析、TCP 445、SMB 3.1.1、签名和 NTLMv2 均成功。原配置填写了共享名，起始目录为空。Tree Connect 返回 STATUS_BAD_NETWORK_NAME (0xc00000cc)，签名 IPC$ 枚举未找到该名称。改为显示服务器根，实测 1 个可见普通磁盘共享，进入共享和子目录后打开文件，首尾各读一字节。诊断只关闭自己建立的 TCP 连接，复现 libsmb2 同步层返回 -1 被误判为 EPERM。失效套接字且无服务端拒绝状态时重开相同版本文件并重读成功。最终安装时整次诊断 505 ms。命令超时配置 4 s，未人为制造网络黑洞。

临时插桩通过 Grid 的目录树点击入口完成 SMB → 本地公共根 → SMB，三次枚举分别为 1、10、1 项。另一次临时插桩打开实际共享已有 AVC 1280×720p30，第一帧 241 ms，累计读 1.25 MiB。投影切换后连续前进、片尾限界、反向，三次新帧 55、42、56 ms，最后精确定位 250 ms，停止时共绘制 1064 帧，解码器记录 0 丢帧。插桩仅用于触发操作，已从正式构建移除。共享中本次未验证 8K60 Main10 或原生 VR180 素材。

### M21

[脱敏统计](evidence/m20-m22/seek.json)以毫秒记录样本数、中位数、P95 和最大值。两次均使用相同原件和 Operator 输入序列，每片前进 4 次、后退 4 次、交替 4 次、暂停定位 1 次并继续。测量起点为播放器控制调用，终点为双眼命令录制完成、队列提交前。XR 间隔为相邻绘制的 OpenXR 预测显示时间差。未测控制器物理延迟或光子到眼时间。

| 真实长片 | 请求 / 执行 / 新画面 | 输入到新画面 P50 / P95 | 预测间隔 P95 / 最大 | 大于 30 ms |
| --- | --- | --- | --- | --- |
| 1080p30 AVC 窗口，原版 | 13 / 13 / 13 | 168.3 / 234.6 | 13.90 / 41.67 | 2 |
| 同片，候选 | 13 / 13 / 13 | 28.3 / 83.9 | 13.90 / 13.91 | 0 |
| 8192×4096p60 HEVC VR180，原版 | 13 / 13 / 1 | 仅一次 3256.2 | 13.89 / 83.32 | 4 |
| 同片，候选 | 13 / 13 / 13 | 84.1 / 98.1 | 13.89 / 13.90 | 0 |

旧版 8K 前四次目标相同。候选按 60 秒递增为四个不同目标，反向累计回原目标。此输入频率下各请求均有时间开始执行，实际收益来自异步预览、放弃过期精确解码和减少音频重置。候选 XR 逐帧记录限于各次输入后一秒内，基线从首次输入到停止。候选两片双眼命令录制的实际间隔最大 23.8 / 16.3 ms。GPU 等待中位数均低于 0.1 ms，保留提交 Fence 和 AImage 租期。

8K 原版唯一完成的定位中，首个可解码帧 57 ms，后续参考帧 3166 ms。候选首个同步帧中位 54 ms，最终精确追帧仍需 3106 ms。最后一条输入到精确帧和 PCM 就绪约 3264 ms，再过 31 ms 输出时钟前进。整轮只重置一次音频，从重置到恢复的 10.44 s 含持续操作和暂停。候选输出时钟与画面 PTS 绝对偏差 P95 为 32.3 / 16.5 ms，8K 恢复段仅 4 个时钟样点，未测长稳或听感。

另以实际 4096×2048p60 AVC 和 8192×4096p60 HEVC Main10 VR180 复核。中点相邻同步帧间距分别约 0.50 和 5.005 s。两片均 13 次请求、13 次执行、13 次预览，暂停时收敛并恢复。后者为 c2.qti.hevc.decoder、硬解、10 位 AHardwareBuffer 0x7fa30c09，原 Vulkan YCbCr 双眼直接采样，无应用视频像素回读或中间复制。头显 Movies 顶层 MP4 未发现 AV1、PQ 或 HLG 标记，未生成补充样本。

### M22

几何单测覆盖 2×3、3×5 和 4×7 全部 49 个位置，检查 2 m 半径、朝向、统一尺寸、边角及偏心射线、缝隙、正向距离和双眼视差。真机默认 3×5，边长约 0.706 m。左右眼各用自己的姿态与非对称投影，按可见页和邻页安排现有缓存。每眼一个可复用 render bundle，按实例索引绑定缓存视图，静态标题按页生成，退出时释放页面、方片表和两眼 bundle。没有逐片创建 Device、Queue、Session、交换链或合成层。

真机 Operator 验证多处控制器命中、模拟手部瞄准与捏合进入目录、不同 PTS 动态缩略图、Grip 标记、透明树、翻页及三档密度、Quad → Cylinder → Sphere、新建和关闭第二窗口、透视开关及 VR180 往返、返回时保留选择。静置 MetaCam 证据仅本地，未进行佩戴者主观评价或真实手部舒适度测量。

### Windows 与交付

Windows Release、格式、Clippy、27 项测试通过，Gallery Release、Clippy 和 12 项测试通过，Android ARM64 Release 与 Clippy 通过。现有混合 Grid 短回归 0 回退。D3D12VA 直接 SRV 短播 1080p60 AVC、4K24 AV1 和带 WinMM 音频的 540p30 各 48 帧，重复、丢帧、视频上传和中间复制均为零，音画偏差 P95 5.96 ms。Windows 播放和 Surface 交接实现未改，未重复完整历史交接测试。M13 留在 TODO。

正式 APK 安装后核对设备端 SHA-256 为 370b7edb66fb1ab0c579a35e3efa9b181ed74bb0ff2f9b4cebe24a5c682d1bf9，与本地构建一致。测试包和 Operator 转发已清理，公共存储授权仍为 allow，MetaCam PLAY_AUDIO 仍为 ignore。

## M23–M26 · 2026-12-31

CS64，wgpu 31.0.1。Look 固定 [Gallery 5b66496](https://github.com/dsoyet/gallery/commit/5b66496c96dc5b14d6188e70ba2e9cdf1c44bfe3) 和 [XR 5edcca1](https://github.com/dsoyet/xr/commit/5edcca15d619b6a71e313f774531c0a1976318f2)。Windows Release、Clippy、Look 27 项和 Gallery 17 项测试通过。普通 Android 和 Quest 3 ARM64 Release、Clippy 通过。Quest 构建时 XR 为 a3e3bf2，之后仅更新部署工具、文档及证据，已核对两个版本的运行库源码和依赖一致。Gallery 独立 Android 构建及测试通过，本轮未部署独立应用。M13 保留在 TODO。

### 手机和平板

两台 Android 15 设备分别持有按物理序列号区分的全局锁。只读使用 Download 下 Favorites 的 1080p 普通视频和 Copy 的 4096×2048 VR180 原件。前者配同主干 SRT，后者配真实 WhisperJAV 长后缀中文字幕。下表的字幕计数为落在相应字幕时间窗内的布局事件数 / 全部布局事件数。音画偏差为未暂停时 AAudio 时钟与视频 PTS 绝对差的中位数。

| 设备与脱敏记录 | 竖屏 → 横屏列数 | 普通视频字幕 | VR180 字幕 | 普通视频 / VR180 音画偏差 |
| --- | --- | --- | --- | --- |
| [手机 25053RT47C](evidence/m26-phone.json) · Adreno 825 · c2.qti | 2 → 3 | 12/12 | 5/5 | 15.50 / 9.45 ms |
| [平板 25053RP5CC](evidence/m26-tablet.json) · Mali-G925 · c2.xring | 3 → 4 | 11/11 | 6/6 | 19.63 / 8.54 ms |

两机均出现动态缩略图，长按选择、滑动滚动和旋转后选择保留通过。按索引触发 Grid 点击路径，四次首帧与所选缩略图 PTS 差均为 0 µs。MediaCodec 硬解，经 AHardwareBuffer 在宿主 Vulkan 设备直接采样到 Surface。暂停后旋转均只打开一次视频，恢复时位置未变。横竖屏截图在内存中统计底部黑白边缘，未做 OCR。两机均在 VR180 中拖动视角、连续定位并返回 Grid，普通视频经连续快进到达真实片尾后返回 Grid。定位请求可以合并，记录中的请求数不代表逐个呈现的画面数。

另一个 8192×4096 HEVC60 样本未达到流畅同步播放。手机在 AMediaCodec_configure 返回 -10000，平板可以解码，但该轮音画偏差中位数 224.984 ms，旋转后恢复播放峰值约 608 ms。没有改用软件解码或 CPU 复制视频。

### HyperOS 无人值守部署

两机并行执行独立安装验收，自动亮屏，全程无需人工确认。正式包和独立测试包各自首装并覆盖，8 次 Root 预检均返回 UID 0。检查清单后通过唯一临时路径执行 pm install -r，独立测试包附加 -t。4 次初始授权均由普通 Shell 完成，4 次覆盖检测到已有 UID 授权，跳过写入。Root 授权回退、安装失败及取消清理由离线测试覆盖。

正式应用分别读取 Favorites 并播放已有视频至少 60 帧，退回 Grid 后停止。两台测试包各启动两次，专属标记跨升级保留，检查后清理标记并卸载。重新获取两把锁确认临时 APK 和测试包均无残留，正式包保留 MANAGE_EXTERNAL_STORAGE 的 allow 状态。两机正式包均与 `dist/look-android.apk` 的 SHA-256 `58d244f3f2ea362c33a7f1f9deebdbfa031ba405847a53971678aab2d76b62c7` 一致。详见两机记录中的 `unattended_install`。

### Quest 3

[脱敏记录](evidence/m26-quest.json)分开保存真实 SRT 和内存探针。使用原 Global\Quest3-XR-Test 锁、ADB 安装与 Meta XR Operator。普通窗口真实 SRT 测试中，1080p AVC 硬解并通过 Vulkan AHardwareBuffer 双眼绘制。缩略图、首帧和唯一一次字幕布局的 PTS 相同，位于起播字幕时间窗内。暂停期间 7 个绘制采样保持同一 PTS，继续后前进并返回 3×5 球面墙。共绘制 497 次，解码器报告 4 帧丢弃。静音 MetaCam 截图用后删除，测试包清理和锁释放成功。

未找到匹配的 VR180 外挂字幕。另用独立 Operator 构建在真实 1080p AVC 窗口和 8192×4096 HEVC VR180 上注入内存文字，两片各 13 次定位都记录到与新画面 PTS 一致的字幕层更新，分别丢弃 0 / 1 帧。均完成暂停、继续及返回球面墙。探针仅用于验证 GPU 合成与定位同步，未计入真实字幕自动发现。未进行佩戴者阅读评价。

### Windows

[短基准与交互数据](evidence/m26-windows.json)以 Look 1311657 为基线，同片各运行一次。D3D12VA 直接 SRV、WinMM，视频上传和中间复制均为 0。两组各版本都未丢帧。

| 样本 | 提交帧数，基线 → 当前 | 提交间隔 P95 | 音画偏差 P95 |
| --- | --- | --- | --- |
| 6 s VR180，真实 WhisperJAV 长后缀中文字幕 | 354 → 354 | 17.331 → 17.242 ms | 2.133 → 2.113 ms |
| 3 s，未匹配字幕 | 82 → 81 | 34.997 → 35.595 ms | 2.533 → 3.492 ms |

上述短测包含启动和音频等待，未测长时间稳定性。首句从 2.600 s 开始，首次字幕布局对应 2.6026 s。暂停 1.6 s 后描边采样不变，继续至字幕间隔后消失。双向定位共 7 次，其中 2 次落入字幕区间，均更新布局。播放期间 Gallery 独占 Surface，停止回调后 Look 恢复配置并绘制 Grid。片尾清除用第 210 帧上限触发，Look VR180 和 Gallery 示例强制平面投影在结束后描边计数均归零。

本轮未对在线 SMB 共享的字幕进行端到端实测，也未逐项复测全部文件预览、触摸手势或历史专项。仅保存匿名指标，未上传私人文件名、原始字幕、缩略图或截图。

## M26.1 · Redmi Turbo 4 Pro · 2026-12-31

唯一真机通过 ADB 核对为 REDMI Turbo 4 Pro，25053RT47C，SM8735（骁龙 8s Gen 4），Android 15 / API 35。使用 XR 的物理设备锁和安装工具。只读使用 Download/Favorites、Copy 中的代表片。基线为 Look 1745e47、Gallery 5b66496，交付版本固定 [Gallery 1407127](https://github.com/dsoyet/gallery/commit/14071278f3e98dfef627168fdc3a2449c404113f)。参见[脱敏记录](evidence/m26-1-redmi.json)。

### 两种故障及修复

1. Copy 首页的 8192×4096 HEVC Main 60 fps 源能被 MediaExtractor 识别。系统列出的常规及低延迟高通 HEVC 硬解器均声明支持 Main 和 Main10，宽度上限均为 7680，均拒绝该轨道格式。缩略图和播放使用同一打开路径，实际选择 c2.qti.hevc.decoder，AMediaCodec_configure 均返回 -10000。解码、AHB 导入及绘制均为零，未进入投影、裁剪或颜色转换。没有可接受该尺寸的其他硬件候选。保留系统按 MIME 选择硬解及 PRIVATE 输出协商，不硬编码型号或全局宽度限制。

   Gallery 现在将配置拒绝的尺寸和状态码传给调用方。Look 在格内标明解码器拒绝及尺寸，点击可独立尝试播放。播放被拒绝时显示错误页，Back 可返回。两处提示区都有文字亮度信号。失败任务释放解码器，回到原页未观察到该格自动重试，同一会话随后成功打开 4K VR180。单次配置错误不作为其他视频的禁用依据。

2. 对 4096×2048 AVC60 VR180，旧版滑动停在约 7.16 页时，已完成解码、8 位 AHB 采样和封面缓存，4.4 秒后仍只有样本 0，格内截图差值为零。点击可正常起播。原分页计划仅在整页请求动态批次，手机连续滚动停在小数页时缺少这些请求。现在松手后为可见行补排第 1、4、7 批，沿用原封面优先、缓存及取消逻辑。相同滚动位置实测轮换到样本 1，格内 RGB 平均绝对变化 27.638（0–255）。截图只在内存做统计，未做 OCR。

### 实测边界

| 场景 | 轨道 | 位深与硬件组件 | 实测结果 |
| --- | --- | --- | --- |
| 普通 | 1920×1080 AVC Main 30 fps | 8 位，c2.qti.avc.decoder | 轮换到样本 1，点击起播 PTS 差 0 µs |
| 普通 4K | 3840×2160 AVC Main 60 fps | 8 位，c2.qti.avc.decoder | 封面及起播通过，PTS 差 0 µs |
| VR180 4K | 4096×2048 AVC High 60 fps | 8 位，c2.qti.avc.decoder | 样本 1 起播 PTS 差 0 µs，暂停位置保持，继续、Seek 预览与收敛、返回通过。1 次中文字幕布局落在真实时间窗内 |
| 6K | 两目录媒体索引中无此尺寸 | 未实测 | HEVC 能力查询报告支持 5760×2880@60，6144×3072 可接受尺寸但未声明支持 60 fps |
| VR180 8K | 8192×4096 HEVC Main 60 fps | 输入 Main 8 位，c2.qti.hevc.decoder | 配置拒绝，无输出缓冲区。未验证 Main10 实片，也未验证其他 8K 尺寸 |

三段成功播放均使用 0x7fa30c06 外部缓冲区，Vulkan 直接采样至 Surface，至少呈现 60 帧。未改动视频采样、着色器、同步和零拷贝路径，没有软件回退、转码或视频像素回读。Windows、手机和平板共用的 Android APK、XR 的 Release 构建及相关 Clippy 检查通过，Look 28 项及 Gallery 17 项测试通过。未操作平板或 Quest 3，未执行 M13。

### 正式安装

独立测试包通过 Root 安装、普通 Shell 自动授权，结束后卸载。正式包通过 pm install -r 覆盖 M26，前后 UID、首次安装时间一致，原 MANAGE_EXTERNAL_STORAGE 授权有效，未重复写入。设备端和本地正式 APK 的 SHA-256 均为 `55a6ccad4cbb880745d139102a89df17d332489d248d8725e0f337d5b37b4136`。正式包再次从 4K VR180 封面精确起播，呈现至少 60 帧并返回 Grid。未遗留测试包或本轮临时 APK，设备锁已释放。

## M26.2 · Redmi Turbo 4 Pro HEVC 硬解边界 · 2026-12-31

**结论为 Codec2 或更下层仍有限制。** 改动 XML 后，框架把常规解码器的最大宽度从 7680 提高到 8192，但两种 8192×4096@60 真实轨道仍在配置时失败。直接证据止于高通 Codec2 的宽度检查，无法判断其依据来自组件内置表、其他配置、驱动查询、固件还是硬件。未证明 8192 低帧率可用，也未证明 7680 实片可以解码。

唯一设备为 Redmi Turbo 4 Pro，25053RT47C、SM8735、sun、Android 15。使用 M26.1 的独立测试包和 [脱敏实测数据](evidence/m26-2-hevc.json)。媒体取自手机 Download/Favorites 与 Copy，顶层视频按 MediaExtractor 首个视频轨道分组，HEVC 亮度位深由 csd-0 的 SPS 取得。选取代表片对照，未生成、修改、转码或复制媒体。未运行 AVC 回归或操作其他设备。

### 生效配置与临时变更

通用 media_codecs.xml 的常规 HEVC 上限确为 4096×2176。ro.media.xml_variant.codecs 和 vendor.media.target_variant 都返回 _tuna_v0。媒体服务先解析变体路径，再根据 onyx 选择 **/vendor/etc/media_codecs_tuna_v0_without_dvenc.xml**。带与不带 without_dvenc 后缀的两份配置 SHA-256 相同。以新 mediaserver64 进程的 MediaCodecsXmlParser 解析日志、dumpsys media.player 的实际限制及新 app_process 查询共同确认选择，未根据平台名推断。

参考 media_codecs_sun_vendor.xml，只在临时副本中修改 c2.qti.hevc.decoder 的 size、block-count、blocks-per-second、7680×4320 性能点并新增 8192×4320 性能点。未整体替换参考文件，未改低延迟或安全解码器、音频、编码器、码率及其他性能点。会话内对单个文件作 bind mount，重载 media 服务，未重启 media.hwcodec，未写入 Vendor 分区。下表 XML 数值指实际被读取的文件。

| 项目 | 原始配置 | 临时覆盖后 |
| --- | --- | --- |
| XML 最大尺寸 | 7680×7680 | 8192×8192 |
| 常规 MediaCodec 宽 / 高范围 | 96–7680 / 96–7680 | 96–8192 / 96–8192 |
| 16×16 块数范围 | 36–129600 | 36–138240 |
| 服务报告的块/秒范围 | 36–3888000 | 36–7776000 |
| 常规性能点 | 7680×4320@30、4096×2160@60、3840×2160@120、1920×1088@240 | 7680×4320 改为 60，新增 8192×4320@48，其余保持 |
| 低延迟解码器 | 同原尺寸、块数与吞吐，另有 1280×720@480 性能点 | 服务记录、接口查询均与基线相同 |
| 7680 HEVC30 / HEVC60 | 两种高度均只报告支持 30，无实片 | 查询不变，无实片 |
| 8192 HEVC30 | 两种高度均拒绝，无实片 | 两种高度均报告支持，无实片 |
| 8192 HEVC60 | 查询拒绝，4096 高度实片配置失败 | 查询仍拒绝，相同实片仍失败 |
| Main10 | 8192×4096@60，SPS 10 位，配置拒绝 | 同片仍拒绝，无 10 位输出 |
| AHB 零拷贝 | 两个 4K HEVC 样本直采成功，8K 无输出 | 相同 |

两款组件均为硬件、codec2::default，Profile 为 Main、MainStill、Main10、Main10HDR10、Main10HDR10Plus，均报告 High Tier Level 6（2097152）。变更未提升 Level。常规 / 低延迟最大码率分别为 160 / 70 Mbps。以下是 VideoCapabilities.areSizeAndRateSupported 实测，低延迟组件两轮均与原始常规组件相同。最高 fps 为 getSupportedFrameRatesFor 上界，保留三位小数。

| 尺寸 | 每帧块数 | 原始查询支持的测试帧率 / 最高 fps | 覆盖后常规查询支持的测试帧率 / 最高 fps |
| --- | ---: | --- | --- |
| 4096×2048 | 32768 | 30、60 / 118.652 | 30、60 / 127.500 |
| 7680×3840 | 115200 | 30 / 33.750 | 30 / 36.267 |
| 7680×4320 | 129600 | 30 / 30.000 | 30 / 32.237 |
| 8192×4096 | 131072 | 尺寸不支持 | 30 / 31.875 |
| 8192×4320 | 138240 | 尺寸不支持 | 30 / 30.222 |

各行查询 30、60 fps，最后一行还查询 48 fps，两次均不支持 48。以每帧块数乘查询上界可得框架有效上界约 3888000 → 4177920 块/秒，明显低于覆盖后的 XML 吞吐声明。8192×4096@60 需要 7864320 块/秒，甚至高于参考 XML 的 7776000。性能点不能替代尺寸帧率查询，更不能证明输出。没有低帧率 8192 对照，无法将失败单独归因于吞吐。

### 实片与失败阶段

- 8192×4096 VR180 Main 8 位与 Main10 10 位，均为 60 fps、Main Tier Level 6.1。两轮均由 Look 实际调用 c2.qti.hevc.decoder，未被应用能力预检截断。CCodec 报告 failed to configure c2 params，MediaCodec 在 CONFIGURING 返回 0xffffffea/BAD_VALUE，NDK AMediaCodec_configure 返回 -10000。解码、导入、绘制均为零，解码器已关闭，未进入可验证的帧输出或 Vulkan 投影。两轮 vendor 日志均观察到 StandardCaps 的 requested width is not supported 与 QC2Interface 参数配置失败。厂商进程日志也含相邻格封面尝试，JSON 中的窗口计数不作为单次播放的失败次数。未取得驱动或固件独立拒绝的证据。
- 4096×2048@60 VR180 和 3840×2160@30 普通 HEVC Main 8 位，两轮均成功。实际 AHardwareBuffer 分别为 4096×2048 和 3840×2176，格式均为 0x7fa30c06、8 位；后者高度含对齐。MediaCodec → PRIVATE AHB → Vulkan 直接采样到 Surface，至少记录至第 60 帧且 PTS 前进。暂停位置保持、继续、Seek 预览和收敛、返回 Grid、轮换至样本 1 并点击再起播均通过，封面和动态样本的首帧 PTS 差均为 0 µs。沿用原渲染路径，无软件解码或新增像素复制。
- 未发现宽 7680、8192×4320 或 8192@30 的实片。另无可验证的低分辨率 Main10 输出。未测持续吞吐或长时间稳定性。

### 复现与恢复

在 CS64 保留已签名的 M26.1 dist/look-android-test.apk，使用 task research:hevc 仅测基线，task research:hevc OVERLAY=1 才允许临时覆盖。先保证手机空闲，覆盖实验会暂时重启 Android 的 media 服务。两个命令均固定 USB 47301e5 和 XR 物理设备锁。输出为 dist/m26-2-hevc.json。脚本校验机型、变体、原件哈希和环境，拒绝覆盖已有测试包。仅在基线真实 8192 配置失败、设备空闲且离线回滚演练通过时启动覆盖。若系统更新导致哈希不符应停止并重新核对，不能直接套用旧参数。

原件在设备端的私有临时目录备份。第一次空载演练的临时挂载已自动撤销，但文件监听辅助进程未按时退出，清理后改用服务解析日志。重新演练时启动 ADB 命令已退出，主动停止心跳，手机端独立进程自行卸载测试挂载并重载原配置，复核通过才进入实验。采用 5 秒心跳失效及 90 秒总时限，并监测服务进程和驱动异常。验证了停心跳，未主动制造驱动崩溃或切断 USB。

实验结束后自动卸载并重载原配置。恢复前后原件 SHA-256 为 2192253e796a06fb79fb85ff3e028a2474fcc941c9afd932bf8d0976c2fdf891，权限 0644、属主 0:0、上下文 u:object_r:vendor_configs_file:s0 一致。新服务解析原路径，两个组件的服务记录和接口查询与基线一致。恢复后 4096×2048 HEVC60 再次正常硬解、AHB 直采并呈现至少 60 帧。设备上可见的进程挂载表未发现残留，SELinux 保持 Enforcing，正式应用授权保留，备份、副本、测试包、探针和临时 APK 已清理，手机锁已释放。

## M26.3 · K80 Ultra 硬解

在 CS64 按 XR 物理锁核验 25060RK16C、dali、MT6991、Android 15。基线缩略图与播放都以 MIME 选出 c2.mtk.hevc.decoder，Gallery 组件筛选记录 hardware=0，在 configure 前退出，解码、导入、呈现均为零。系统将常规 MediaTek AVC、HEVC 和 AV1 均标记为硬件加速。改动仅增加这三个准确名称，保留软解排除、原厂配置和系统格式协商。输入层、配置、资源、忙、AHB 和 Vulkan 的错误分类见 Gallery。未人为制造资源枯竭或 GPU 故障。

[逐轨脱敏数据](evidence/m26-3-mtk.json)中四段 HEVC 都由独立探针指定 c2.mtk.hevc.decoder，以标准 Surface 收到真实帧回调。3840×2160 的轨道格式查询为否，实际播放通过。两段 8192×4096@60 的 SPS 分别为 Main 8 位及 Main10 10 位，均为 Main Tier Level 6.1，无 operating-rate 或额外厂商参数。Gallery 在 PRIVATE 输出上使用 GPU sampled 用途，按有效裁剪区及外部 YCbCr 格式直接采样。两种 8K 片的 AHB 格式分别为 0x7f000010 和 0x7f000030，Vulkan externalFormat 分别为 238 和 265。私有格式的 stride 报 0，未单独确认实际输出位深。

| 实片 | 动态封面及播放 | 命中字幕时间窗 / 布局 |
| --- | --- | --- |
| 1080p AVC / AV1 30 | 均通过 | 无布局 / 2/2 |
| 3840×2160 HEVC 30 | 通过 | 无布局 |
| 4096×2048 HEVC VR180 60 | 通过 | 无布局 |
| 8192×4096 HEVC VR180 60 Main / Main10 | 均通过 | 分别 1/1 |

六段分别从第一张及轮换后的真实缩略图起播，12 次 PTS 差均为 0 µs，均观察到至少 60 帧、暂停继续、定位及返回。VR180 启用投影并发送拖动输入。含手势和定位的两段 8K 首次播放分别记录丢弃 10 和 11 帧，未验证持续 60 fps。所查目录缺 6K 和 7680 宽样本。未改动用户媒体、厂商文件或系统保护。未操作 Turbo 4 Pro 或平板。

## M29 · 手机和平板公共存储

[K80 独立包](evidence/m29.json)使用 XR 工具 Root 安装且显式跳过预授权。普通应用启动后保持未授权，显示专属 files。点击应用入口，确认系统当前 Intent 为该测试包的所有文件访问设置。第一次返回未开启，仍在 files；第二次在系统界面打开开关，返回后同一 PID 自动扫描 Favorites，点击真实视频并呈现至少 60 帧，返回 Grid。带授权重新冷启动进入 Download，未重复打开设置。未撤销或更改正式包权限。清理独立包和本轮 UI 树文件，锁已释放。设备支持应用专属页面，未在缺少该页面的厂商系统上实测回退。

## M28 · 双轴球面网格

[网格与五视角测量](evidence/m28.json)。2×3、3×5、4×7 三档分别使用 19×17、12×11、8×9 细分，共 7,020 个顶点及 11,868 个三角形。最大角边含对角线为 2.926°，顶点半径最大误差 2.385×10⁻⁷ m 以内。测试覆盖每个顶点、双轴弓高、绕序、UV 逆变换、0.4° 缝隙、中央和偏心边缘射线以及非对称双眼投影。墙体和指向都使用相同经纬边界。只有透明树仍用原平面。

Quest 3 上 Meta XR Operator v207.0.1 无法覆盖物理头姿。独立测试构建使用模拟输入同步偏移两眼各 0.4 m，中央及左右上下共五个位置由头显渲染。首轮因 MetaCam 光心偏移漏检一个角标，经本地校准和复测五处均通过，七条 192–194 px 弦的实测弓高 2.5–5.5 px，拟合最大残差 1.281 px。独立复核首轮原图的八条轮廓，每条取 181 列，直线拟合 RMS 1.034–1.570 px，二次曲线 0.287–0.385 px，弓高 3.202–5.108 px。结合实际索引、双轴网格和轮廓，确认片内存在平滑曲率。未上传或保留原图。

五处控制器命中、模拟手部捏合、四角多选、10 格动态变化、拖动翻页、三档密度、透明树、三种布局、两窗口和透视恢复通过。普通及 VR180 往返各一次，封面 PTS 与首帧一致，返回保留五项选择。本轮首屏无汉字文件名，未验证该屏中文效果。未进行真人手势、真实头动或佩戴舒适度检查。

## M27、M27.1 · Quest 3

[逐次起播与阶段数据](evidence/m27-startup.json)和[缩略图与缓存对照](evidence/m27-grid.json)。基线 Look 80c145e、Gallery 1407127。使用相同物理锁、设备 Movies 原片及操作序列，两段普通 4K AVC60、两段 8192×4096 HEVC Main10 VR180 60。中点 GOP 分别约 2.002、1.001、5.005、5.005 秒。每版 3×5、4×7 各冷启动一次进程，包含翻页后立即打开、反复切换、加载中取消再选、暂停继续和定位。未清理系统文件缓存。计时使用分阶段的独立 Operator 包；M28 合入后另做正式原生库短回归，未重复整轮计时。

### 起播

下表单位为毫秒。每版每类 10 次打开，P95 用最近秩，样本量下等于最大值。起点为控制器释放命中，终点为真实视频双眼绘制后，运行时成功返回 xrEndFrame 的前景投影记录。计时包含调度、资源交接、打开和索引、解码器配置、定位、首个解码输出、AHB 导入及提交。保留等待时选中的格，但不算视频首帧。首先以普通空间窗口提交双眼视频，立体样本再按 A 切入 VR180。未测物理按键到光子延迟。精确收敛包含 PCM 准备，时钟推进为首次观测，受日志采样间隔影响。

| 视频和版本 | 首次提交 P50 / P95 / 最大 | 精确收敛 P50 / P95 | 音频时钟推进 P50 / P95 | 失败 / 超时 |
| --- | --- | --- | --- | --- |
| 4K 基线 | 296.883 / 962.582 / 962.582 | 297.132 / 1099.651 | 421.683 / 1220.101 | 0/10，0 |
| 4K 候选 | 281.730 / 636.155 / 636.155 | 462.311 / 662.332 | 586.456 / 783.250 | 0/10，0 |
| 8K 基线 | 752.905 / 2464.273 / 2464.273 | 753.972 / 2473.341 | 863.282 / 2590.981 | 0/10，0 |
| 8K 候选 | 232.479 / 469.072 / 469.072 | 236.448 / 472.884 | 350.529 / 585.777 | 0/10，0 |

两版各 20 次正常打开均进入真实视频、时钟推进及至少 60 次双眼绘制，未见卡死。未复现用户报告的分钟级等待，基线可复现主帧阻塞及 8K 超目标。候选 4K 有 5 次先显示早 767434 µs 的真实同步帧，其他首次画面均精确。所有请求最终误差 0 µs。动态采样启用，定时点击均命中第 0 张。优化后缩略图可在同一时间段内选取真实同步帧，因此相同格的实际点击时间戳不保证与基线相同。4K 精确收敛及音频推进中位数上升，尾部下降。计时不涵盖完整视频长稳。

另各两次故意取消。Back 到 Grid 重新录制的最大值由 40.056 降到 0.613 ms，四次均有独立关闭记录、零输出、零提交，没有过期画面。候选命中后选中格反馈到下一次渲染回调上界最大 14.358 ms。8K 从命中到取得解码器的最大值由 70.831 增至 224.340 ms，含交接前的调度和文件打开，不等于纯互斥等待。后台清理异步完成。实际打开文件和两套轨道提取器的工作从 XR 线程移到专用工作线程，音视频分别由有界压缩包队列供给。全部操作期间 CPU 渲染回调最大间隔由 491.055 降至 55.455 ms，正常请求命中到首张双眼提交期间观测的最大回调间隔由 491.055 降至 14.483 ms。预测显示间隔单列，未由预测推算实际可见帧率。

### 浏览与缓存

| 指标 | 基线 | 候选 |
| --- | ---: | ---: |
| 3×5 计划至首格可用 / 首屏完整，ms | 59.707 / 15179.688 | 45.254 / 2945.035 |
| 进入目录命中至首张视频缩略图入缓存，ms | 401.328 | 386.110 |
| 相邻页首次完整，ms | 11708.155 | 2930.935 |
| 六次热翻页下一回调上界 P50 / P95，ms | 13.952 / 14.322 | 13.617 / 13.873 |
| 浏览 CPU 回调间隔 P50 / P95 / P99，ms | 13.891 / 14.112 / 14.314 | 13.898 / 14.228 / 14.695 |
| 预测显示间隔 P50 / P95 / P99，ms | 13.888 / 13.889 / 13.898 | 13.888 / 13.893 / 13.899 |
| 视频缓存插入数 / 每秒插入数 | 59 / 1.145 | 92 / 4.914 |
| 缩略图解码器创建 / 配置 / Flush / 关闭记录数 | 58 / 58 / 21 / 57 | 71 / 71 / 46 / 70 |
| 关闭记录累计解码帧数 | 5839 | 131 |
| 缩略图解码器等待 P95，ms | 2534.225 | 4.186 |
| 提交后 GPU 等待 P95，ms | 0.642 | 0.580 |
| 足够清晰的封面命中 / 查询 | 222 / 272 | 222 / 272 |
| 单窗口缓存峰值，MiB | 41.11 | 41.77 |

计数从进入 Movies 至采集结束，最后在途作业未必有关闭记录。插入含封面，不能视作纯动态解码速率。相邻页初次命中为 0/15 和 1/15。快速翻页期间主动放弃一个中间页。2×3 可在高分辨率升级前使用已有纹理；4×7 可复用已有封面。观测到动态第 1、2、3 张及第 9 张生成，未等待十张全部轮播。主序列两版均未观察到已满足尺寸的球面缓存被重复解码、同键重复插入或预算淘汰。未人为施压。单窗基线低于 64 MiB，不能把固定配额判为本次瓶颈。主要差异在长 GOP 预滚和竞争。候选同一操作序列生成了更多样本，初始化总次数也有增加。

[逐会话与逐样本记录](evidence/m27-samples.json)每版各 72 次采样请求、78 / 110 次可见 Seek。按实现每次本地采样请求打开一次文件，未另追踪系统调用。14 / 1 次未记录提取器创建。相同 480 像素宽视频格的十个分段，基线会话 42、51、54、57 共解码 265 帧，候选会话 41、44、53 共解码 10 帧，末两批在一次会话内完成。能够匹配取消和 close 的后台作业有 5 / 7 次，取消到关闭最大 30.976 / 236.423 ms。后者反映后台在途清理长尾，应用已在清理完成前返回浏览。无 close 的取消未填零。导入到提交确认还含管线准备和录制，未将它当成单独的 Vulkan 驱动耗时。

候选两窗共享 128 MiB，主序列联合去重缓存峰值 47,479,040 B；另一次同目录双窗中第二窗复用 15 个封面及 18 张动态纹理，去重峰值 24,311,040 B。缓存与在途资源分开。候选单窗最多两个活动作业和一个待上传批次，单个 AHB 最大记录 67,928,064 B，播放视频和音频压缩队列观测峰值 4,045,995 和 27,108 B。未直接测量驱动分配总量或待销毁资源字节。未注入 GPU 丢失、系统锁死或内存耗尽。Movies 未发现汉字文件名。

### 集成和发布

[固定依赖、包校验及安装记录](evidence/m27-release.json)。Gallery 5dc22b0、XR 3ebcedf。Windows Release、格式、Clippy、Look 29 项和 Gallery 18 项测试、Android 与 Quest ARM64 Release 和 Clippy 通过。[Windows 短回归](evidence/m27-windows.json)使用相同已有混合 2×2 Grid。两版各四次，首屏中位 421.913 → 411.928 ms，前翻 1.624 → 2.426 ms，回翻 22.226 → 7.283 ms，各次十张样本、零回退。原 1080p AVC 5 fps 视频短播提交 6 帧，D3D12VA 直接 SRV，视频上传及额外 GPU 复制字节为零。停止后 Gallery 归还 Surface，Look 重新配置并呈现 Grid。短测有波动，未做长稳。

Quest 以相同 Release 原生库的独立 Operator 包完成球面目录、4K 普通、8K Main10、VR180、暂停继续和两次返回，正式包直接启动后确认公共目录和双眼 Grid。交互回归使用的原生库与正式包逐字节相同。K80 正式包启动后扫描 Favorites、播放至少 60 帧并返回。两个正式 APK 均验证签名、未包含测试层及本轮探针，设备端 SHA-256 匹配，UID、首次安装时间和既有授权保留。临时包、原图、测试输入、转发及安装暂存已清理，锁已释放。未做 M13 或 SM8735 实验。

## M30 · 沉浸式浏览、惯性滚动和两级缓存

2026-12-31，CS64。以下为同机短测，时间单位 ms。对照使用既有媒体，应用冷缓存使用独立包或临时目录，系统文件缓存保持原状。移动端和 Quest 的定量测试使用分阶段的独立 Release 包，最后另验正式包安装、真实启动和关键路径。未上传媒体、文件名、字幕、截图、共享信息或凭据。

### 平板 8K 默认图标

[四段实片和指定格复测](evidence/m30-tablet.json)。25053RP5CC 的 c2.xring.hevc.decoder 在 8192×4096 HEVC60 上已有输出。旧采样要求预滚到时间段中点，曾解出 180 帧仍未到达目标，超过 4 秒后该格回退。三段 Main 和一段 Main10 改用段内真实同步帧后均出现封面、继续轮换，点击进入 VR180 至少绘制 60 帧，再返回 Grid。四次首帧 PTS 偏差均为 0。十个时间段和输出尺寸保持不变。

其中 Main10 的首播仍耗时 6209.023。请求 116583133 µs 时，MediaExtractor 返回上一 GOP 的 113630183 µs。首次本地索引查找向后偏移 1 µs 后恰好返回原目标，复测首帧 381.779，PTS 差 0。该偏移不改变播放目标。

用户指出的第四格在独立包从点击到首帧为 310.451。正式包首轮从启动到检测出封面为 729.5，重启为 348.8。最后更新后再启动两次为 461.3 和 396.0，两次在封面出现前整个 Grid 的缩略图解码器创建数皆为 0。封面和下一帧 PTS 分别为 60.176783 s、185.435250 s。两次在本机内存中比较该格中心 80% 范围的画面，RGB 平均绝对变化均为 71.705/255，未见默认图标停留。时间包括启动和采集轮询。

### M30.1–M30.5 · 手机和平板

[逐设备、目录和阶段数据](evidence/m30-mobile.json)。两部手机竖屏渲染由 1280×2640 扩至 1280×2772，包含顶部 132 px 挖孔区。平板为 2136×3200。窗口、Surface、系统栏可见性与截图变化交叉核验。横竖屏、后台恢复、系统设置返回后均恢复全屏，临时呼出系统栏未改变 Surface 大小。平板明确确认两栏隐藏。两部手机未单列导航栏源，记录为空。两部手机从 shell 直接打开设置未回原界面，改由未授权的独立包实际点击应用内入口，返回时同一进程恢复全屏。平板从系统设置返回保留授权。

ADB 慢拖约 1250 ms，快划约 110 ms，向前约 0.64 页。基线松手位移均为零。下表为快划后的惯性距离及 Favorites 快划期间计时。首尾、连续反向和中途再触均实测，再触后最大漂移 0 px，无误打开或选择。

| 设备 | Favorites / Copy 松手页数 | 应用提交 fps | 提交间隔 P50 / P95 / P99 | FrameTimeline 显示 fps | Surface 获取 P95 | 取消数，两目录 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Turbo 4 Pro | 3.679 / 3.602 | 119.85 | 8.232 / 9.867 / 10.518 | 118.60 | 8.147 | 13 / 12 |
| Pad 7S Pro | 5.063 / 4.720 | 120.49 | 8.335 / 8.616 / 9.970 | 120.00 | 0.297 | 33 / 39 |
| K80 Ultra | 3.640 / 3.741 | 121.44 | 8.180 / 10.307 / 11.595 | 120.41 | 9.045 | 11 / 21 |

FrameTimeline 统计同时间窗系统显示帧，可能含其他图层。获取时间含交换链节拍等待，无法单独归因给解码器。Turbo 早期一轮因事件合并丢失释放速度，修正后仍有最大 51.014 ms 的应用提交间隔。三机 Favorites 停稳后均有动态变化。平板 Copy 滚动测量早于上述超时修复，轮换以四段复测为准。Turbo 的 Copy 首屏缺可用视频缩略图。

### M30.6–M30.8 · 进程重启

初始 L1 / L2 分别为两部手机及平板 2 / 16 GiB、Quest 512 MiB / 8 GiB、Windows 2 / 32 GiB。手机和平板从目录扫描到首屏完整的单次观察如下。A 冷，C 同进程回翻，B 重启。右栏仅比较首屏已完成持久化的视频采样。

| 设备 | Favorites A → B | Copy A → B | B 对应 PTS 命中，Favorites / Copy |
| --- | ---: | ---: | ---: |
| Turbo 4 Pro | 516.698 → 92.593 | 144.192 → 134.452 | 20/20，Copy 无合格采样 |
| Pad 7S Pro | 1149.208 → 82.541 | 415.799 → 98.923 | 30/30，20/20 |
| K80 Ultra | 530.540 → 60.217 | 225.107 → 117.828 | 20/20，10/10 |

上述完整样本均无重新请求解码。覆盖两目录 96 和 176 项，包含非视频。每机 Favorites 冷扫和重启均有一个索引失败。Turbo 的 Copy 各有 33 个失败索引，首屏还有两次解码请求，保留原有 8192 宽兼容性限制。跨页时部分动态批次尚未生成或被取消，三机整目录重启均有解码，不能将首屏结论外推。K80 的 Copy 另行完成。三机驻留纹理峰值分别为 1,151,778,816、924,183,488、1,638,818,304 B。可用内存影响动态目标，现有样本未触发超过初始值的实机扩容。

三机均验证 1080p AV1 和 4096×2048 AVC VR180 硬解、字幕时间窗、暂停及返回。另测平板 8K Main 首帧 149.797，K80 Main / Main10 为 125.849 / 198.929。九次短播从点击到首个 Surface 绘制，PTS 差均为 0。未验证持续 8K60。

[Quest 3 实测](evidence/m30-quest.json)。3×5 球面墙，进入 Movies 后首张封面就绪基线 / A / B 为 59.721 / 59.498 / 14.117，完整首屏 2973.009 / 3028.204 / 191.632。A、B 热回翻到下一次渲染 P95 为 14.632 / 13.884。浏览 CPU 回调间隔 P50/P95/P99 分别为 13.889/14.199/14.439 和 13.890/14.046/14.172，预测间隔另列。一次 8K Main10 控制器命中至真实双眼提交为 170.936 / 178.776 / 185.431，PTS 差 0。单次数据不代替 M27 的分位数。返回目录通过。

A 写入 317 张共 129,868,560 B。B 复核 32 张封面及 285 张动态帧全部命中，PTS 逐张相同，恢复上传入队共 70.273 ms。31 段各十张，另一段仅七张。A 和 B 均在该片最后一批 Flush、Seek 后失败，B 仅请求缺失的第 8–10 张，点击前创建缩略图解码器 118 → 1。目录计时 58.330 → 41.761 s 含不完整页等待上限 38 s，基线只等封面，不直接比较总时长。第二窗实测复用 13 张封面，本次未观察到直接共享动态帧。单窗 331 张驻留纹理峰值 138,289,152 B。未进行佩戴体验检查。

[正式 Quest 包 SMB 复测](evidence/m30-release.json)。独立包无法访问正式配置。诊断别名未继承原生库名，补齐后仍停在 VISIBLE，未提交投影。改为受 DUMP 权限保护的一次性请求，再由正常入口取得焦点。在已配置共享中选一段真实视频，初次四次打开流、四次首读、四次创建解码器。重启后同一组十张 PTS 全匹配，上述计数全部为零。两次均观察到双眼投影提交及缩略图轮换。仍需访问目录元数据。

### M30.6–M30.9 · Windows

[Windows A–F、损坏恢复及视频](evidence/m30-windows.json)。RTX 4080 Laptop，2560×1600 Fifo。八段原片，4K 和 8K 各四段，两页 2×2，每段十张。下表从 Rust 入口到首屏完整的应用 present，未计入系统装载、合成和面板延迟。拖动约 1 s，每种条件一次。

| 应用 | 基线 / A 冷 / B 重启 | 基线拖动 P50/P95/P99 | B 拖动 P50/P95/P99 |
| --- | ---: | ---: | ---: |
| Look | 573.151 / 519.038 / 438.958 | 4.168/4.446/4.680 | 4.170/4.499/4.931 |
| Gallery | 644.600 / 503.140 / 453.380 | 4.155/4.554/6.043 | 4.168/4.312/4.436 |

两端均为 240–241 次提交。Look 拖动尾部略增。Gallery 新版等待第二页空闲及轮换后拖动，基线可在加载时开始，负载不完全相同。A 各解 80 张，B 均恢复 8 张封面及 72 张动态帧。C 同进程回翻和拖动无新解码、上传，Look A/B 回翻为 2.527/2.975。D Gallery 写 Look 读为 445.383，E 反向为 491.380，均命中 80/80 且时间戳一致，解码 0。F 并发冷启两进程分别生成 12 和 68 张。损坏一条仅重建该条。中断后保留两条，恢复其余 78 条。

两进程 L1 分开计量，峰值各 345,856,000 B，共享 L2 占 345,862,400 B。本机 DXGI 本地预算 11,772,362,752 B，非本地段、物理内存另计。未引入 CPU 像素缓存。[独立格式对照](https://github.com/dsoyet/gallery/blob/7baa8f6ceb68792d1b259455a53c8937e7b1de9d/evidence/m30-format.json)的 16 张缩略图，原始 RGBA8 / Zstd 热读还原中位为 95.386 / 134.009，压缩后仅占 34.7%。默认保留原始 RGBA8。格式对照不含 GPU 上传，实际恢复入队另记。移动端四张一组的读写结果有差异，未断言所有设备原始格式均更快。

Look 4K / 8K 从播放器打开到首次提交为 220.853 / 112.141，提交速率 59.389 / 58.888 fps。Gallery 为 205.356 / 113.681，57.274 / 59.312 fps。各 120 帧，源 59.94 fps。D3D12VA 直接采样，音频开启，PTS 偏差、丢帧、视频上传及额外 GPU 复制计数为 0，Surface 归还并恢复 Grid。Look 8K 提交间隔 P99 40.655，最晚 23.352。Gallery 切换预览清晰度另解 12 / 5 张，4K 有一次后台写入被放弃。正式视频没有增加 CPU 像素回读，缓存传输单独统计。

### 集成和限制

[包校验、固定依赖及设备记录](evidence/m30-release.json)。Look 34 项、Gallery 23 项测试，格式、Clippy、Windows 和 ARM64 Release 均通过。两款 Windows 压缩包核对完整性和可执行文件摘要。普通 Android 及 Quest APK 验签并排查测试层和计时探针。三台 HyperOS 设备由既有 Root 工具覆盖安装，头显使用保留数据的 ADB 安装。全部核实设备 SHA-256、原有身份、首次安装时间及公共存储授权。仅诊断入口使用正式配置，不导出认证材料。独立测试包、设备临时文件、转发及输入已清理，各物理锁均释放。

移动端 Vulkan 堆预算不可用，记录中的零表示缺测。未强制耗尽内存、显存或磁盘，扩容、压力、滞回与恢复由 Gallery 注入测试覆盖。未确认四机均可在重启后无人值守恢复 ADB 和应用访问，未强制重启。未清理任何正式用户缓存。未执行 M13 或 SM8735 解锁研究。

## M31 · Quest 3 末批采样

2026-12-31，CS64。基线 Look 6a63bec、Gallery 7baa8f6、XR 3ebcedf。仅使用已有原片，保留原始时间轴。使用原排序位置、分辨率、HEVC Main10 Profile 及 819285133 µs 轨道时长复核同一部片，新排序由索引 25 移到 24。以下索引从零开始。[分段目标、前后同步点、解码和重启记录](evidence/m31-quest.json)。

**故障分为两层。** 文件实际 3,011,526,644 B。MP4 mdat 从 793,318 B 开始，声明长度 3,711,836,096 B，末尾缺 701,102,770 B。容器时长 819.328 s，视频轨道从 0 开始。NDK 用有界索引查找最后可读 GOP，在 647.730416 s 的关键帧后前进 176 次，最后可读 PTS 为 650.716733 s。第九段从 655.428106 s 开始。第九、十段的前向、后向和最近同步点查询都不可用。未扫描全片。

旧版一次仅发到第七张，另一次合并批次已在 612.695416 s 完成第八张解码、AHB 导入及 GPU 绘制，随后 Flush 成功、Seek 返回 −10006，尚未送入新压缩包。整批返回错误使同批已成功槽丢失，后一次只留下前四张。两次自动化等待未达预期，均保留在 earlier_checks。硬件可解码可读部分，未把文件尾部问题归因给解码器能力。

| 同一目标 | 有效槽 | 恢复 | 创建 / 解码帧 / 定位 / Flush | 工作者合计 ms | 命中至真实双眼提交 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| M30 独立包 | 7 | 本进程有回收后重取 | 3 / 7 / 7 / 4 | 988.079 | 180.410 |
| 同包覆盖升级后 | 8 | 7 | 1 / 1 / 3 / 1 | 267.634 | 246.101 |
| 保护可见轮换批次后冷启动 | 8 | 0 | 4 / 8 / 10 / 5 | 1218.460 | 244.654 |
| 同包进程重启 | 8 | 8 | 0 / 0 / 0 / 0 | 0 | 189.384 |

定位列按逻辑槽统计，底层索引查询逐次单列。覆盖升级只补一张，原七张 PTS 均保留。首个补槽目标 614.463849 s，实际 612.695416 s，解码输出及 AHB 导入 103.090 ms，提交排队 5.614 ms，GPU 等待 0.366 ms。末两槽各试三个有界候选并记为 Seek，首轮退避 120 秒。重启时剩余 109 秒，均跳过。可用的八张时间戳互不重复。四次真实视频点击和精确收敛 PTS 一致。冷启动时有后台采样取消。视频仍由 MediaCodec 输出 AHB 并直接采样，未新增播放像素回读上传或中间复制。未使用驱动级复制计数器。

首次升级后重启曾因内存压力在轮换前淘汰动态批次，等待第八张的脚本超时。修正可见批次保护和预算恢复时的重规划后，再次观测到软预算降到零，仍恢复八张并正常轮换。最终冷 / 热从 Movies 扫描到目标页首张可见为 644.767 / 518.662 ms，15 个封面全部就绪为 3389.571 / 711.701 ms，原故障片最后一张可用采样到达为 24651.839 / 1360.851 ms。背景完成包含三秒轮换节奏和其他视频调度，不阻塞浏览。冷测点击打断其他在途作业，全页未等全部完成。CPU 回调间隔 P50/P95/P99 为 13.895/14.331/15.271 与 13.881/14.467/19.267 ms。预测显示间隔另列。目标是确认故障处理，单次起播数据不代替 M27 大样本性能验收。

## M32–M32.2 · 类型顺序、子封面与组合复用

公共目录层按扩展名和类型元数据一次排序，视频、图片、文件夹及其余六组均保留。单测覆盖中文、大小写、前导零、长数字、同名异类目录、版本变化、选择和缓存槽重映射。预览使用直接子项的已有索引或有限枚举。组合标识与 Grid 显示位置无关。单测覆盖候选变化、无版本、非法子路径、失败图标的再验证、缓存替换和子记录保留。依赖清单保留必要的本地单段名称用于直接检查版本，SMB 清单不含原名。名称叠加仍在最终纹理内，目录改名可能重建组合。

[Windows 实测](evidence/m32-windows.json)。现有 Favorites 96 项中前 48 项为视频，Copy 176 项中前 58 项为视频。另测原有八项混合目录和通过临时链接组成的九类目录。输入和画面差分在 CS64 本机完成。四个文件夹分别显示一至四格，视频数为 1、1、2、4，四角多选反馈及目录往返通过。A–C 从 Rust 入口到应用 present，D 从返回操作开始，均为短测。

| 组 | 首个可用 / 首屏可用 / 组合完成 ms | 子目录枚举 | 组合依赖新视频帧 | 渐进组合次数 |
| --- | ---: | ---: | ---: | ---: |
| A 冷 | 580.810 / 878.455 / 1331.655 | 4 | 8 | 10 |
| B 只清独立测试组合 | 358.131 / 412.110 / 420.671 | 4 | 0 | 10 |
| C 重启、组合已持久化 | 327.322 / 339.956 / 339.956 | 0 | 0 | 0 |
| D 内存返回 | 32.026 | 0 | 0 | 0 |

B 十个子图全部命中。C 仅恢复四张组合，四次后台确认不变，未重新合成。组合次数为每次添加有效子图更新布局的计数，不等同 GPU draw call 数。C 首屏与 A 灰度差为零。混合页热回翻 0.617 ms，80 次输入得到 81 次应用提交，间隔 P50/P95/P99 为 5.491/5.787/6.175 ms。原始尝试有一次等待超时、一次拖动后未进入子目录、一次 8K 测试提前退出，分别独立复核成功，未用重跑覆盖失败记录。

Look 4K / 8K 短播从播放器打开到提交为 161.891 / 103.647 ms，提交 59.420 / 55.483 fps。Gallery 为 158.704 / 119.784 ms，54.287 / 59.405 fps。各 120 帧，硬解、直接 SRV、音频、时间戳及 Surface 归还正常，丢帧及额外视频上传和复制计数为零。4K Gallery 写 Look 读、8K 反向的十个 PTS 各自匹配。两次各复用七个磁盘条目，未完成和更高分辨率的请求需要补采。

[手机和平板实测](evidence/m32-mobile.json)。三台设备的 Download、Favorites 和 Copy 实际次序均与比较器一致，按预期位置命中目录。两组组合各四个视频，重启均直接加载一张最终纹理，确认前后子目录枚举、重复视频解码和合成均为零。下表为组合工作耗时，含渐进构建等待，不含滚动到目标项之前的时间。另存从父目录扫描开始的时间、截图差和提交分布。

| 设备 | Copy A → C，ms | Favorites A → C，ms | D 返回提交，ms |
| --- | ---: | ---: | ---: |
| Turbo 4 Pro | 2861.377 → 22.390 | 1588.988 → 15.702 | 2.271 / 2.492 |
| K80 Ultra | 1312.702 → 20.701 | 1504.614 → 9.548 | 1.500 / 0.886 |
| Pad 7S Pro | 3120.050 → 14.525 | 3632.724 → 10.814 | 4.775 / 1.851 |

Turbo 的首次 Copy 复测仅恢复子图，前序不支持的候选导致最终组合未持久化。已允许保存有效选择并设置复核期限，复测磁盘直接命中。早期 D 计时可能夹入返回前的帧，修正为只取 Back 之后的提交后重测。B 组使用 Windows 独立缓存，未清理任何正式应用缓存。

Quest Movies 实测 36 项中前 32 项为视频，首个四视频组合生成 1159.249 ms，重启 66.425 ms，未重新枚举、解码或合成。[SMB 正式包](evidence/m32-smb.json)的实际父目录有 12 个目录项，顺序异常为零。选中组合是四个非视频预览，首次 643.352 ms，第二次 9.546 ms，恢复前无子目录枚举，约 65.053 ms 的一次后台枚举确认未变。另在现有共享的单部视频上两次恢复十张、PTS 一致，视频流打开、首读和编解码器创建皆为零。未在同一个远端组合里验证视频和图片混排，未主动断开用户网络。

## M33 · 普通 Android 双指缩放

[M33 各机数据](evidence/m33-mobile.json)。winit 已提供独立触点。旧移动手势在播放中直接跳过了双指移动，Surface 仅接收方向。现在平面用相对双指中心的连续变换，VR180 调整射线视场角。用临时 shell 输入工具发送 ID 3、7 的真实 MotionEvent，应用检查两个不同的触点及抬指后存续的 ID。暂停同一 PTS 时比较缩放、平移、单指接续与收缩前后的本机画面。平面 1 → 2.3 → 1.6 倍，横向锚点和双指中心平移参数误差均为 0 px。VR180 垂直视场角 1.465 → 0.74555 → 1.02424 rad，抬起第一指后方向连续。参数误差由输入和变换计算，画面变化另以像素差核验。

下表为各机最终短测数据。更新率只计播放中不同 PTS。输入到提交从最近一次改变变换的 winit 事件到应用 present 返回。丢帧及音画偏差为该次会话的统计，含手势以外的播放时段。原始数据另列应用提交间隔和视频更新间隔 P50/P95/P99。SurfaceFlinger 未提供可配对的实际屏幕时序，未推断物理显示延迟。

| 设备及视频 | 缩放时视频更新 fps | 输入到提交 P95，ms | 会话丢帧 | 音画时钟绝对差 P95，ms |
| --- | ---: | ---: | ---: | ---: |
| Turbo 1080p | 29.87 | 11.501 | 0 | 31.679 |
| Turbo 4K VR180 | 58.07 | 9.596 | 3 | 15.711 |
| K80 1080p | 30.17 | 8.740 | 0 | 32.820 |
| K80 4K VR180 | 59.72 | 10.481 | 1 | 16.379 |
| K80 8K Main | 60.04 | 11.581 | 0 | 16.366 |
| K80 8K Main10 | 59.87 | 14.342 | 0 | 16.312 |
| 平板 1080p | 29.96 | 8.814 | 0 | 29.483 |
| 平板 4K VR180 | 59.28 | 16.138 | 4 | 15.466 |
| 平板 8K Main | 32.40 | 22.126 | 61 | 1917.492 |
| 平板 8K Main10 | 22.36 | 27.408 | 54 | 3579.641 |

十个最终用例均从真实视频 PTS 起播，偏差 0 µs，暂停、缩放、显式定位一次、恢复和返回成功。每次打开一个播放器和一个视频解码器，手势未触发额外 Seek 或 Flush，暂停静置 350 ms 观察到零额外绘制。原始硬解缓冲由现有图形管线直接采样，着色前改变变换矩阵，未增加视频读回、上传或 GPU 中间复制。未使用硬件总线计数器。未复跑字幕专项。Turbo 不测已知受限的 8192 宽视频。

K80 8K Main / Main10 的无触摸对照为 59.89 / 60.10 fps。平板为 31.90 / 22.01 fps。**平板 8K60 的流畅度和音画同步未达标**，无触摸时也存在明显的吞吐不足。平板 A 为初测，B 为补充无触摸对照，C 为调整后复测。B 的 Main10 在缩放完成后主动快进，从 180647133 µs 预滚到 185458666 µs 时触发旧 12 秒定位上限。仅本地普通 Surface 在实际参考帧持续输出时可短时延至最多 18 秒，停滞仍有界。C 两段定位分别耗时 8075.177 / 13033.423 ms，变换均保留。定位偏慢和持续播放质量留在 TODO。未以手势通过推定 8K 性能通过。

### M31–M33 集成

[固定依赖、构建和安装摘要](evidence/m31-release.json)。Windows Look 45 项、Gallery 26 项单测通过，Rust 格式、Clippy、ARM64 Release 与 Windows Release 通过。各阶段用独立测试构建采集必要数据，测量包与正式 APK 不同。正式包检查签名、SHA-256、原有身份、首次安装时间和公共授权，排除 Operator 和测试探针。Turbo、K80、平板均启动 Download Grid，Quest 正式包启动双眼 Grid 并读取既有 SMB 配置。K80 首次安全锁屏时未操作界面，恢复可用后完成实际测试。按物理锁串行操作同一设备，独立包、注入程序、临时探测、转发及模拟输入均清理，未修改用户媒体或其他项目。未执行 M13、解锁、长稳或大容量压力测试。
