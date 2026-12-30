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
