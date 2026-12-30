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
