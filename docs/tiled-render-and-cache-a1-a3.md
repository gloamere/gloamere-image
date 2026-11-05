# A 组改造落地跟踪（借鉴 GuoheView）

来源分析：[`analysis/GuoheView/REPORT.md`](../analysis/GuoheView/REPORT.md)
范围：A1 瓦片金字塔 / A2 块压缩缓存 / A3 预览阶梯 / A4 UI 手感 / A5 Shell 集成 / A6 PDF 子进程 / A7 UI 探针

---

## 0. 与原始建议的偏离（先说清楚）

GuoheView 的瓦片金字塔是为**任意尺寸**图片服务的（它没有像素上限）。本仓库有硬性边界：
`MAX_PIXELS = 16_000_000`、`MAX_DIMENSION = 32768`（`src/pipeline.rs`），并且已有 2048 px 的显示瓦片切分
（`memory::DISPLAY_TILE_EDGE`）。

所以这里**不做解码侧多分辨率解码器**，那是给千兆像素图片用的，对本项目是纯开销。落地的是同一套思想的
可移植部分：

| GuoheView 的做法 | 本仓库的等价物 | 理由 |
| --- | --- | --- |
| 多级金字塔 + `pick_pyramid_level` | `pyramid::Pyramid::pick_level` / `pick_level_stable` | 缩放选级的判据一致，但不要求解码器支持降采样 |
| 每文件 BC6H 磁盘缓存 | `pixel_cache` + `cache_format`（原始 RGBA 记录） | 我们没有 D3D 纹理直通路径；省的是**解码时间**，不是显存 |
| 策略 tag（`libraw-thumb` 等） | `decode_plan::{sniff, plan}` | 先分类再决定第一帧路径，可测、可日志 |
| `on_tile_evicted` 回调 | 暂未接线（见 A1 后续） | 需要与 `app::upload_pixels` 的预算模型一起改 |

---

## A1 等级几何：`src/pyramid.rs` + `src/resample.rs`（已落地，待接线）

`pyramid.rs` 只有几何，无 crate 依赖：

```rust
let pyramid = Pyramid::new(width, height);      // 默认 2048 瓦片边
let level  = pyramid.pick_level(zoom);          // 2^-level >= zoom，永不放大纹理
let level  = pyramid.pick_level_stable(level, zoom); // 1.25 倍滞回，避免缩放抖动
let grid   = pyramid.grid(level).unwrap();
let tiles  = grid.covering(view_in_level_space, /*margin*/ 1); // 视口裁剪
```

`resample.rs` 负责像素：`halve` / `downsample_rgba` / `fit_to_edge`，逐级折半以守住内存预算，
奇数边复制末行末列以保持权重均匀。

**尚未接线**：`app::upload_pixels` 仍然只上传 0 级全分辨率瓦片。接入点是：

1. `upload_pixels` 增加 `level` 参数，按 `pick_level_stable` 选择；
2. `Tile` 增加 `scale: f32`，绘制处 `min = top + tile_pos * scale * zoom / ppp`；
3. 缩放跨过滞回带时重新 `prepare_display_level(level)`（`Pixels` 目前用 `OnceLock` 缓存单级，
   需要改成按级缓存，容量上限 3 级）。

第 3 步要先给 `memory::Pixels` 换上按级缓存，动的是预算模型；在没有编译验证的环境里不改。

## A2 持久化解码缓存：`src/pixel_cache.rs` + `src/cache_format.rs`（已落地并接线）

**记录格式**（`cache_format`，纯 std、可独立类型检查）：

```
0..8    magic "GLMEPIX1"     8..10  version=1      10  flags(alpha|color)
11      format tag           12     orientation    14..16 header_len=64
16..24  width/height         24..32 source_bytes   32..40 decode_ms
40..48  created_unix         48..56 pixel_bytes    56..60 pixel_crc
60..64  meta_crc             then  color_status / source_digest / source_path
                                   / variant(u32) / warnings(count+strs) / RGBA
```

**策略**（`pixel_cache`）：

- 键 = 路径 + 文件字节数 + mtime(ns) + variant，文件名是 FNV-1a 的 16 位十六进制；
- 记录里再存一份 `source_path` 与 `variant`，哈希碰撞时**拒绝**而不是返回别人的像素；
- 临时文件写完再 rename（Windows 先删后改名），崩溃只留孤儿 temp，下次扫描清掉；
- 读时校验 header 与 payload 双 CRC，坏记录**删除**而不是重试；
- 双上限（字节 + 条目数），按文件 mtime 做最旧优先淘汰；
- 默认根目录 `%LOCALAPPDATA%\LightImageTool\pixel-cache`，默认 2 GB / 512 条。

**接线**（`src/worker.rs`，`load_recent`）：

- 内存缓存 miss 后，先按 `FileStamp` 生成键查磁盘；命中前用打开的文件句柄**重新校验**
  `matches_current`，防 A→B→A 路径替换；
- 解码耗时 ≥ 350 ms 才写盘（快的解码写盘比再解一次更贵）；
- 只缓存**单一静态图**：`animation/icon/tiff/raw` 任一非空就跳过，因为这些侧结构不落盘；
- 恢复时通过 `pipeline::cache_tag` / `input_format_from_cache_tag` 还原格式标签，标签 0 表示
  "不可还原"，既不写也不读。

## A3 第一帧阶梯：`src/decode_plan.rs`（只落地分类器）

`sniff(header)` 只看前 64 字节判别容器（JPEG/PNG/GIF/WebP/TIFF/DNG/**CR2**/富士 RAW/HEIF/AVIF/
PSD/EPS/AI/EXR/JXL/BMP/ICO），`plan()` 给出 `FastPath`（EmbeddedPreview / ReducedImage /
SubsampledDecode / ScaledDecode / FullDecode）+ 相对成本 + 是否需要在之后升级为全质量。

**尚未接线**：`pipeline::load_open_file_selected` 可以先用它打一行诊断日志（`decode_path=jpeg
fast=scaled cost=low`），UI 的「图片信息」面板再读出来。这条改动很小，但需要编译验证后才敢动
`pipeline` 的主路径。

---

## 待办（按顺序）
| 项 | 状态 | 触点 | 备注 |
| --- | --- | --- | --- |
| A1 接线（按级上传 + `Tile.scale`） | 待做 | `app::upload_pixels`、`memory::Pixels` | 需要先改预算模型，风险中 |
| A3 接线（诊断 + 信息面板） | 待做 | `pipeline::load_open_file_selected`、`app_inspector` | 低风险 |
| A4 三态 + 延迟加载 + 缩放锚点 | 待做 | `app_chrome`、`app::canvas` | 现状：加载提示已有 200 ms 阈值、缩放百分比已有；缺「以光标为锚点缩放」 |
| A5 Shell 缩略图 + 关联管理 | 待做 | 新 `crates/shell-thumb` | COM `IThumbnailProvider` + `DllRegisterServer` |
| A6 PDF 子进程 | 待做 | 新 `crates/pdf-worker` | WinRT `Windows.Data.Pdf`，复用现有 JobObject |
| A7 UI 自动化探针 | 待做 | 新 `tools/ui-probe` | JSON over named pipe，配合 egui 事件注入 |

---

## 验证状态（重要）

本机最初没有 C++ 链接器：Build Tools 曾装在已被删除的路径但产品注册残留，安装器因此一直报"已安装"退出。
改装箱到 `C:\Users\Administrator\BuildTools` 后解决。当前状态：

- `cargo check --workspace --all-targets` → 0 error；
- `cargo clippy --workspace --all-targets -- -D warnings` → 0；
- `cargo test --lib` → 335 passed / 290 s（其中 `retention_crash_*` 单条 212 s，是 ACL 校验开销，不是死锁）。

在有 MSVC 的机器上按顺序跑：

```powershell
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --lib pyramid resample cache_format decode_plan pixel_cache
cargo test --lib worker::
cargo run --release -- <一张耗时 >350 ms 的大图>   # 第二次打开应走 pixel-cache 命中
```

---

## 2026-11-05 状态更新

工具链已就位（`C:\Users\Administrator\BuildTools`，MSVC 14.44，经 `vcvars64.bat` 调用），
全量 `cargo test --lib` = **335 passed / 290 s**；`cargo clippy --workspace --all-targets -- -D warnings` = 0。

| 项 | 状态 |
| --- | --- |
| A1 等级几何 | 已接线：`Pixels::prepare_display_level` + `Tile.scale` + `App::sync_display_level`（≥8 MP 才换级，1.25 倍滞回） |
| A2 解码缓存 | 完成并接入 `worker::load_recent` |
| A3 首帧决策 | 分类器 + 诊断日志；`Container::Pdf` 已分流 |
| A4 UI 手感 | 既有实现，已复核 |
| A5 Shell | 关联/注册表完成（16 测试）；COM 提供者：DLL 可加载、4 个导出齐全、CLSID/IID 已用 SDK 实测校正，但 `DllGetClassObject` 创建对象后仍有 0xC0000005，待调试器定位 |
| A6 PDF | 契约层 + 子进程超时控制完成（8 测试）；WinRT 实现待做 |
| A7 探针 | 协议层完成（8 测试）；管道与 egui 注入待做 |

已知遗留：`retention_crash_before_and_after_each_delete_resumes_without_rollback` 单测耗时约 212 s（40 轮
ACL 校验），不是死锁；`pipeline` 的全局预算断言已改为"等待水位回落"（`memory::assert_no_leak`）。
