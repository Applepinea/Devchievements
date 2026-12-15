# ADR-0024：导入的 MP3 / Ogg 在导入时转成 WAV

- **状态**：Accepted（2026-12-14 实现）
- **日期**：2026-12-14
- **相关规范章节**：§16.6（一次一个声音）、§19（音效）、§20（资源导入）
- **影响**：`crates/sound` 新增依赖 `symphonia` 0.5（纯 Rust，`default-features = false`，只开 mp3 / ogg / vorbis / wav / pcm）。
  许可证 MPL-2.0，与本项目的 GPL-3.0-or-later 兼容（MPL-2.0 §3.3）。

## 背景

STATUS 记录的缺口是「播放闸门的时长只认 WAV 头」。排查后发现问题更大：播放路径只解析 `<id>.wav`，`PlaySoundW` 也只播 PCM，所以**导入的 MP3 / Ogg 既不会出现在可选音效里，也从来不会响**；资源校验器接受了它们，用户却得不到任何反馈。

## 决定

1. 导入时转码：`import_sound` 遇到 MP3 / Ogg，用 `devchievements_sound::transcode::to_wav` 解码为 16 位 PCM WAV，以同一文件名主干保存为 `<stem>.wav`，并按 WAV 的实际大小重新过一遍配额校验。原有播放路径与闸门不需要改。
2. 超过 30 秒的声音拒绝转码（通知音不该这么长，也避免把一小时的 MP3 展开成 GB 级文件）。
3. 时长读取独立成 `duration` 模块：WAV 读头、MP3 逐帧累加（兼容 VBR 与 ID3v2）、Ogg 读最后一页的 granule（Vorbis 用 id 头采样率，Opus 固定 48 kHz 并减去 pre-skip）。不解码，读不了就返回 `None`（等于不设闸门，绝不挂起）。

## 备选方案

| 方案 | 结论 |
| --- | --- |
| 播放时用 Media Foundation / MCI 解码 | 只能在 Windows 验证，本环境无法测试；且要改动已实测过的闸门 | 否 |
| 只补时长解析 | 解决不了「根本不响」 | 否 |
| 导入时转码（纯 Rust） | 可在任何平台用真实文件测试；播放路径不变 | **采用** |

## 验证

`crates/sound`：用 ffmpeg 生成的真实 MP3（0.5 s，单声道）与 Ogg Vorbis（0.5 s，立体声）夹具测试转码与时长，误差在 80 ms 内；另有构造 WAV、MP3 帧、Ogg/Opus 页的单元测试。**未验证**：Windows 上导入后的实际播放。
