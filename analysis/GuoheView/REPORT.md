# GuoheView（果核看图）逆向解剖 & 可复用点筛选

> 目标：`D:\Program Files\GuoheView`（15.78 MB / 45 文件 / ghde 3.0.4 build 20260428）
> 方法：纯静态——PE 头/导入导出表解析、RTTI 与符号还原、字符串考古、资源段内嵌 `.uix` 源码切割
> 对照：本仓库 `gloamere-image`（Rust + eframe/egui + wgpu，v0.7.0）
> 结论立场：**能复用的是"设计与协议"，不是二进制**。下面的每一项都给了证据位置，可复现。

---

## 0. 一分钟结论

1. **它不是"一个看图软件"，是三层可拆的工程**：
   `GuoheView.exe`（1.0 MB 外壳）→ `core-ui.dll`（3.19 MB 自研 UI 框架 + 全部窗口）→ `ghde.dll`（5.44 MB 解码引擎，257 个 C 导出）。
   三层之间**没有环形依赖**：exe 导入 core-ui 115 个符号 + ghde 34 个符号；**core-ui 完全不导入 ghde**——视图控件只接受"别人喂进来的瓦片指针"。这条边界是整套设计里最值钱的一条。
2. **手感来自"便宜的第一帧"**：引擎内置一条**降级预览阶梯**（内嵌缩略图 → 降采样 IFD → 条带/瓦片子采样 → 全解），每个请求走哪条路径都有名字（`libraw-thumb` / `tiff-subifd-reduced` / `ai-xmp-jpeg-preview` / `psd-1036-jpeg` / `bc6h-direct` …）。
3. **最硬的工程点是磁盘缓存**：解码结果不是存 PNG/JPEG，而是压成 **BC6H 块压缩纹理**落盘（HDR 也能装），写临时文件再 rename，`is_fresh` 按源路径+mtime 校验，容量上限由设置页直连引擎（2/5/10/20 GB），后台 build job 带 CancelToken，统计/诊断/驱逐接口齐全。缩放平移因此变成"读缓存 + 上显存"，而不是"重新解码"。
4. **它有内建的 UI 自动化服务器**：`ui_debug_server_start` 起命名管道，50+ 条 JSON 命令（`click` / `drag` / `wheel` / `menu_click_path` / `screenshot_widget` / `gh_state` / `gh_level`…）。这是把原生 GPU UI 变成可回归测试对象的完整答案，对我们 QA 的直接价值最大。
5. **二进制没有加壳、没有混淆、没有授权校验逻辑**（免费软件）；RTTI 完整、源码绝对路径（`E:\code\c\gh-img-decode\build\_deps\libtiff-src\...`）和中文设计注释原样留在 `.rdata` 里，`app.uix` / `settings.uix` / `image_info.uix` / `zh-CN.ini` 是明文。所以"破解"这一步没有对抗面，全部信息一次拿完。

**给我们的一句话建议**：抄 **A 组 7 项**（金字塔+瓦片、块压缩缓存、预览阶梯、加载体验、Shell 集成、子进程解码、UI 自动化），先做 A1+A3+A4（手感），再做 A2（性能），A5/A6/A7 并行。

---

## 1. 目标画像（证据）

| 项 | 值 | 证据 |
| --- | --- | --- |
| 架构 | x64 (machine=8664)，PE32+，子系统 GUI | PE 头 |
| 编译器 | MSVC 2022 + `/std:c++20`，CMake FetchContent（`build/_deps/*-src`） | 字符串 `_deps\libtiff-src` |
| 引擎版本 | `ghde version 3.0.4 (build 20260428)` | ghde `.rdata` 字符串 |
| 静态链接库 | libheif + libde265、libavif + **AOM 3.13.3**、libjpeg-turbo、libtiff（≥4.5.1）、LibRaw、libwebp、zlib、OpenMP(`VCOMP140`) | 版本串 + 导入表 + TIFF 报错原文 |
| UI 图形栈 | **Direct2D + Direct3D11 + DirectComposition + DirectWrite + GDI+**（没 Qt、没 Chromium、没 Electron） | core-ui 导入 `d2d1/d3d11/dcomp/DWrite/gdiplus` |
| 脚本层 | **内嵌 QuickJS**（页面 `<script>` 跑 Vue3 Options API 风格组件） | core-ui 字符串 `QuickJS path`、`export default`、`eval is not supported` |
| 模块 | exe / core-ui.dll / ghde.dll / guohe-view-thumb.dll（Shell 缩略图）/ pdfdecode.exe（子进程）/ GuoheView-Updater.exe / plugins\decoder\*.dll / resources\icc + icons | 目录清单 |
| 保护 | 无壳、无 VM、无 license 校验 | 节表正常、RTTI 未剥离 |

各模块导出/导入规模：

```
GuoheView.exe        0.99 MB  .text 0xaa1e6   → 导入 core-ui(115) + ghde(34)
core-ui.dll          3.19 MB  .text 0x27f926  → 1598 导出，其中 443 个 ui_* 纯 C API
ghde.dll             5.44 MB  .text 0x382057  → 257 导出（61 个 ghde_* + 196 个 heif_* 泄漏）
guohe-view-thumb.dll 31 KB                 → DllCanUnloadNow/GetClassObject/RegisterServer/UnregisterServer
pdfdecode.exe        83 KB                 → WinRT（Windows.Data.Pdf），零第三方依赖
```

> 注意 `ghde.dll` 把 statically-linked libheif 的 197 个符号也一起导出了——这是"静态链接 + `/EXPORT:all`"的副作用，顺手把内部 API 摊开了。对我们只有取证价值。

---

## 2. 架构解剖

```
┌───────────────────────────────────────────────────────────────────┐
│ GuoheView.exe  (外壳：命令行、单实例、Command 分发、Config INI)     │
│   ├── 115 sym → core-ui.dll                                       │
│   └── 34  sym → ghde.dll                                          │
└───────────────┬───────────────────────────────┬───────────────────┘
                │ 窗口/控件/页面                 │ 解码/瓦片/缓存
      ┌─────────▼──────────┐          ┌─────────▼──────────────────┐
      │ core-ui.dll        │          │ ghde.dll                   │
      │  Widget 树 + .uix  │          │  Decoder registry          │
      │  D2D/D3D11/DComp   │          │  Pyramid + Tile renderer   │
      │  443 个 ui_* API   │          │  BC6H disk cache           │
      │  QuickJS           │          │  EXIF / ICC / HDR / UltraHDR│
      │  调试服务器(管道)  │  ← 只收瓦片指针(BGRA/BC6H)，不认识解码 │
      └────────────────────┘          └────────────────────────────┘
                ▲                                 ▲
                │                                 │ 动态 LoadLibrary
      ┌─────────┴──────────┐          ┌───────────┴──────────────┐
      │ Explorer.exe       │          │ plugins\decoder\jxl.dll  │
      │ IThumbnailProvider │──────────│ (按需下载，ABI v5+)      │
      └────────────────────┘          └──────────────────────────┘
```

**这条分层边界的关键证据**：`core-ui.dll` 的导入表里没有 `ghde.dll`，但导出里有 `ui_gh_img_view_*`（金字塔多级视图）和 `ui_image_view_plus_*`（切图/动画/裁剪）。也就是说：

```c
// core-ui 只声明"给我一块瓦片"，不关心它从哪来
ui_gh_img_view_set_tile(view, level, tx, ty, const void* pixels, w, h, pitch, Renderer*);
ui_gh_img_view_on_tile_evicted(view, cb);   // 显存不够时回调，调用者自己去释放/重取
ui_gh_img_view_set_auto_level(view, true);  // 缩放级别 → mip 级别自动选择
ui_gh_img_view_set_zoom_around(view, zoom, ax, ay); // 以光标为锚点缩放
```

这种"视图是纯消费者"的做法，让我们在 egui/wgpu 侧可以原样复刻：`TileProvider` trait 由 pipeline 实现，UI 只拿 `TextureHandle`。

### 2.1 ghde 的 API 面（257 导出，按职责分组）

| 组 | 主要导出 | 说明 |
| --- | --- | --- |
| 生命周期 | `ghde_init/shutdown/set_max_threads/get_version` | 单例引擎，显式线程数 |
| 打开/探测 | `ghde_open/close/probe_source/get_info/supported_extensions/extensions_with_capability` | **能力查询**而非只有格式列表：同一扩展名可带"能解全图/只有缩略图/支持 HDR"等能力位 |
| 金字塔 | `get_level_count/get_level_info/pick_pyramid_level` | 引擎自己算该用哪一级 |
| 瓦片 | `get_tile_rgba8/get_tile_fp16_rgb/get_tile_cmyk8/render_region/render_region_from_source` | 三种像素域：SDR / HDR(fp16) / CMYK（印刷） |
| 缓存 | `build_bc6h_cache/open_cache_file/cache_is_fresh(_by_path)/get_cache_stats/get_cache_diagnostics/get_cache_build_status/get_cache_build_report/set_cache_caps/evict_caches/drop_cache(_by_path)/clear_all_caches/wait_cache_built(_by_path)/default_cache_path_for` | 一整条"缓存即产品功能"的接口面 |
| 动画 | `anim_open/anim_decode_frame/anim_frame_meta/anim_close` + `get_multiframe_kind/acquire_multiframe` | 动图与多页（GIF/WebP/APNG/AVIF 序列）统一会话 |
| 元数据 | `get_exif_metadata/get_exif_tags/supplement_exif_from_raw/get_icc_profile/get_color_info` | RAW 的 EXIF 要从 MakerNote 补齐 |
| HDR | `get_hdr_info/acquire_ultra_hdr` + fp16 瓦片 | UltraHDR gain map |
| 编码 | `encode_webp_to_buffer/encode_webp_to_file` | 只支持 WebP（导出/剪贴板用途） |
| 缩略图 | `decode_thumbnail/thumbnail_free` | 给 Shell 扩展用的一条极简路径 |
| 整图渲染 | `render_image/render_to_buffer/render_progressive` | 内部 C++ `api::RenderImage/RenderProgressive(..., ProgressiveMode, PixelFormat, PixelLayout, AcquireFailure)` |
| 插件 | `ghde_plugin_query_v1` | 版本化查询入口 |

### 2.2 解码器注册表（RTTI 还原，`ghde::decode::*`）

```
ImageDecoder (基类)
├── WicDecoder              兜底：任何 WIC 能解的（BMP/ICO/部分 TIFF…）
├── LibJpegTurboDecoder     JPEG（含 MPO/渐进）
├── LibTiffDecoder          TIFF（含 subIFD 降采样、瓦片）
├── LibRawDecoder           RAW（全解 + 内嵌预览双路径）
├── LibheifDecoder          HEIC/HEIF（libde265；带 security limits）
├── LibavifDecoder          AVIF（AOM 3.13.3）
├── LibwebpDecoder          WebP（静/动）
├── ApngDecoder             APNG
├── PsdDecoder              PSD/PSB（合成预览 + 图层结构）
├── TgaDecoder / EpsDecoder / AiDecoder / MetafileDecoder(GDI+ WMF/EMF)
└── PluginDecoder           plugins\decoder\*.dll（ABI "至少 version 5"）

AnimSession (基类)：GifAnimSession / WebpAnimSession / ApngAnimSession / AvifAnimSession
解码算子层：Op_YCbCr420_to_RGB24 / Op_RGB_to_YCbCr420 / Op_YCbCr420_bilinear_to_444 /
           Op_RGBA→RRGGBBaa_BE（HDR 打包）/ Op_to_hdr_planes / Op_flatten_alpha_plane …
构建层：build::BuildJob / CancelToken / JobOutcome（缓存 build 可取消）
```

### 2.3 「便宜的第一帧」阶梯（这是手感的真正来源）

`.rdata` 里成组出现的**策略 tag**，就是引擎内部"取第一帧"的决策分支名：

| 策略 tag | 含义 | 代价 |
| --- | --- | --- |
| `libraw-thumb` | 直接抽 RAW 内嵌 JPEG 预览 | 最便宜（毫秒级） |
| `psd-1036-jpeg` | PSD 内嵌合成缩略图 | 最便宜 |
| `ai-xmp-jpeg-preview` / `ai-xmp-preview` | 从 AI 文件的 XMP 里取缩略图 | 最便宜 |
| `eps-tiff-preview` / `eps-preview` | EPS 内嵌 TIFF/WMF 预览 | 最便宜 |
| `tiff-subifd-reduced` | TIFF 的 reduced-resolution subIFD | 便宜 |
| `tiff-strip-subsample` / `tiff-tile-subsample` | 只读部分条带/瓦片做降采样 | 中等 |
| `bc6h-direct` | 命中磁盘缓存，直通显存 | 最便宜（但需先热身） |
| `avif-full-decode` / `webp-full-decode` / `tga-full-decode` | 无快路径，只能全解 | 最贵 |

配套：`ghde_probe_source`（先嗅探魔数挑解码器）+ `ghde_pick_pyramid_level`（按缩放选级）+ `RenderProgressive`（渐进回调，先粗后细）。

### 2.4 磁盘缓存（BC6H）

证据串（ghde `.rdata`）：`cache header is invalid or corrupted`、`writing temp cache file failed`、`renaming temp cache to final path failed`、`opening cache file failed` + 全套 `ghde_*_cache*` 导出。推断出的契约：

```
<cache_dir>/<每文件一个缓存文件，文件名由路径 hash 决定，扩展名未在字符串中出现>
  [header]  magic + version + 源指纹(path hash, mtime, size) + 级数/瓦片尺寸/像素格式 + CRC
  [payload] BC6H 块压缩瓦片（每级连续存放，按 tile index 定位）
写入流程：  temp 写入 → fsync → MoveFileEx(RENAME)
有效性：    cache_is_fresh(path) 比对源文件 mtime/size
生命周期：  set_cache_caps(total_bytes, ?) ← 设置页 2/5/10/20 GB
            evict_caches() 按 LRU / clear_all_caches()
可观测：    get_cache_stats / get_cache_diagnostics / get_cache_build_status(report)
并发：      BuildJob + CancelToken（切图时取消上一个 build）
```
（header 布局是从接口语义 + 4 条报错串反推的，逐字节格式未解析；对我们只需照语义自建即可。）

**为什么是 BC6H 而不是 BC7/PNG**：BC6H 是 **HDR 可用的块压缩**（正负 fp16 范围），与 `get_tile_fp16_rgb` / UltraHDR 对齐；同时它是 D3D 原生格式，`CreateTexture2D` 后可直接被 D2D 互操作位图采样 → 缩放平移零转换。BC7 只适合 SDR（应该也有，但缓存统一走 BC6H 以覆盖两种情况）。

### 2.5 core-ui 框架（443 个 `ui_*` C API）

```
window   : create/show/hide/set_frameless/set_aspect_lock/resize_with_anchor/invoke_sync/dpi/on_drop/on_key/on_menu
widget   : 通用（rect/size/padding/gap/visible/opacity/enabled/cursor/tooltip/on_click/on_mouse_*）
           具体：button/label/checkbox/toggle/radio/slider/combobox/text_input/text_area/progress/
                 spacer/separator/hbox/vbox/tab_control/scroll_view/panel/split_view/custom
image    : ui_image_view（普通） / ui_image_view_plus（切图+动画+裁剪框+aspect+free_pan）
           ui_gh_img_view_*（金字塔多级 + tile batch + evict 回调 + auto level + rotation + svg 模式）
menu     : create/show/item_attr/set_bg_color/set_corner_radius（原生菜单，不是自绘）
page     : load_file/load_string/set_bool|int|float|text|json|text_list/on_widget_mount/
           prepare_window/open_window/set_locale/set_quickjs_enabled/reload
draw     : fill_rect/rounded_rect/rect/line/text/text_ex/measure_text/push_clip/pop_clip/bitmap
theme    : set_mode(light/dark)/accent(hex)/cjk_font/default_font/text_render_mode + 一堆 token 取值
asset    : register_blob / register_dir / register_resolver（HICON→PNG 直接注入）
debug    : 见 2.7
```

`.uix` 页面语法（明文，已切出）：

```html
<window title="设置 - GuoheView" width="560" height="720">
  <template>
    <div class="shell">
      <label class="row-label">@settings.cache_limit</label>
      <select id="cache_limit" v-model="cacheLimit"> ... </select>
    </div>
  </template>
  <style> :root { --fill-subtle: var(--bg-2); } </style>
  <script> export default { data(){ return { cacheLimit: 2 } } } </script>
</window>
```
- `@key` = i18n 插值；`{{ }}` = 反应式；`v-for` / `v-if` / `:visible` / `:class` / `:style`
- C++ 侧推数据：`ui_page_set_json("rows", json)`、`ui_page_set_bool("isDark", 1)`、`ui_page_set_int(...)`
- C++ 侧挂事件：`ui_page_on_widget_mount(page, id, handler)`
- 反模式注释也在里面（"两个相邻 v-if 渲染顺序会倒过来"、"`v-if` 会销毁重建 widget 导致回调丢失，改用 `:visible`"）——这是全套一手经验。

### 2.6 应用层功能清单（从 `zh-CN.ini` + 三个 `.uix` 全量还原）

**主窗口**
- 工具栏：打开 / 上一张 / 下一张 / 缩小 / 放大 / 适应窗口 / 1:1 / 旋转 / **RAW 原图↔预览切换** / 缩放百分比 / 尺寸 / 文件大小
- 右下 **minimap（鸟瞰图）**：拖拽平移，右键「隐藏 / 还原位置」，缩放 > fit 才自动出现
- 左右边缘 80px hover 出现翻页箭头（`opacity` 控制而非 `visible`，避免 relayout 抖动）
- **加载浮层：>500ms 才出现**（12 点 spinner 由 80ms timer 逐点改 opacity 模拟旋转）
- 三态互斥：图片 / 空态 / 错误态（错误态保留工具栏，可继续翻下一张）
- 动图控制胶囊：上一帧 / 播放暂停 / 下一帧 / `1 / 17` 帧号
- 角标：`i / n` 目录位置

**右键菜单**（`menuitem id="cmd_*"`，字符串 id → Command enum）
复制图片 / 复制文件 / 另存为 / 打印 / 打开位置 / 图片信息 / 显示鸟瞰图 / 设置 / 删除 / 窗口置顶 / 无边框 / **打开方式（`SHAssocEnumHandlers` 枚举 + 真实 HICON→PNG 图标，最多 12 项）** / 设为桌面背景 / 退出

**设置页**（7 个 panel）
1. 常规：语言 / 深色 / 画布背景（棋盘·纯色）/ 鸟瞰图 / **缓存上限 2·5·10·20 GB + 清空**
2. 图片处理：抗锯齿 / **ICC 三项：用图片 profile、用监视器 profile、用内置 CMYK profile**
3. 动作：滚轮行为（缩放 / 切图，Ctrl 强制缩放）/ 删除不提示
4. 文件关联：按 标准·现代·RAW·其他 分组勾选 + 全选/反选/应用
5. 文件缩略图：18 项（**刻意排除 WIC 原生能渲染的 10 项**，避免误导）
6. 快捷键：11 项可改 + 单项复位
7. 关于：版本 / 内部版本 / 检查更新 / 官网 / QQ 群（点击复制）

**图片信息窗**
- EXIF 密集行（行高压到字体 13px/行 17px，对齐 Win11 属性面板）
- 长值单行 ellipsis + tooltip（`lens_model` 这类）
- 每行点击即复制该值
- **PS 风格直方图**：RGB 三通道半透明柱 + Luma 白色描线 + Y=X 对角参考线，C++ `ui_custom_on_draw` 自绘

**窗口招数**：置顶、无边框、拖拽标题栏、DPI 感知、`resize_with_anchor`（改尺寸时锚定内容）。

### 2.7 内建 UI 自动化服务器（本次最大惊喜）

`ui_debug_server_start` + 命名管道（`\\.\pipe\...`）+ 单行 JSON 命令：

```
{"commands":["tree","widget <id>","highlight <id>","screenshot <path>","screenshot_widget <id> <path>",
 "click <id>","click_at <x> <y>","dbl_click <id>","rclick <id>","drag <id> <dx> <dy>","drag_to <x1> <y1> <x2> <y2>",
 "wheel <id> <delta>","key <vk|name>","type <text>","check <id> [0|1|toggle]","combo <id> <idx>",
 "tab <id> <idx>","scroll <id> <y>","menu_click_id <id>","menu_click_path i0/i1/...","menu_close",
 "screenshot_submenu i0/i1/... <out>","dialog_confirm","post_click <x> <y>","post_key <vk|name>","post_char <cp>"]}
{"ok":true,"full_width":%u,"full_height":%u,"tile_size":%u,"levels":%u,"active_level":%u,
 "auto_level":%s,"zoom":%.4f,"pan_x":%.2f,"pan_y":%.2f}
```

即：**每个控件按 id 可点、菜单按路径可点、任意时刻可截图、图像视图状态（级数/瓦片尺寸/缩放/平移）可读回**。三条命令各有对应 C API（`ui_debug_click` / `ui_debug_menu_click_path` / `ui_debug_screenshot_widget`），`ui_debug_dump_tree` 还能把整棵 widget 树吐出来。

> 这东西的价值不在于"调试方便"，而在于它让一个**GPU 直绘的原生 UI 变成可回归测试的对象**。我们 egui + wgpu 同样可以做（`egui::Context::run` + 合成 `RawInput` + AccessKit 树 dump + `wgpu` 读回截图），成本远低于它（egui 天生有 id 和一帧输入队列）。

---

## 3. 复用筛选

评级标准：**A = 值得直接照做（设计成熟、坑已踩完、收益立刻可见）**；**B = 有价值但要按我们的技术栈改造**；**C = 不适用 / 我们已有更优解**。

### A 组（建议照做）

| # | 能力 | 为什么值 | 落到我们哪里 | 量级 |
| --- | --- | --- | --- | --- |
| **A1** | **金字塔 + 瓦片渲染**（多级 mip、auto level、视口裁剪、tile 驱逐回调） | 我们现在是"整图解码进内存"，大图/全景直接吃满内存；它是按需取瓦片 | 新 `src/tile_source.rs` + `pipeline.rs` 输出 `Level/Tile`；`app.rs` 视图只消费纹理句柄 | 中（2-3 周） |
| **A2** | **解码结果块压缩磁盘缓存（BC7/BC6H）** | 缩放平移不再重解码；我们已有 rusqlite 缓存骨架，正好复用 | `src/pipeline.rs` cache 层 + `worker.rs` 后台 build（已有取消机制） | 中（2 周） |
| **A3** | **「便宜的第一帧」阶梯 + 策略命名** | 打开 50 MB RAW/PSD 的手感差距全在这里；我们目前只有 JPEG IDCT 缩放一条 | `modern_formats.rs` / `raw_preview.rs` 加策略枚举与选择器；`app_inspector.rs` 可展示命中的策略 | 小-中（1 周） |
| **A4** | **加载/空/错三态 + >500ms 才显示 loading + 缩放百分比 + zoom-around-cursor** | 都是几十行的事，但直接决定"像不像商业软件" | `app_chrome.rs` / `app.rs` | 小（2-3 天） |
| **A5** | **Shell 集成：IThumbnailProvider（18 扩展）+ 文件关联管理器（分组勾选/全选/反选/应用）** | 资源管理器缩略图是最强的分发入口；它的做法很稳：缩略图 DLL 内 `LoadLibrary` 引擎、失败自动降级 | 新 `crates/shell-thumb`（COM DLL）+ `settings.rs` 关联页 | 中（1-2 周） |
| **A6** | **危险格式走子进程**（`pdfdecode.exe` 只包 WinRT `Windows.Data.Pdf`，83 KB） | 解析器的崩溃/内存炸弹不进主进程；我们已有 `worker` + JobObject 基建 | `crates/pdf-worker` + `worker.rs` | 小-中（1 周） |
| **A7** | **UI 自动化服务器（JSON over named pipe）** | 把 egui 界面变成可脚本化测试对象；我们 `app_keyboard_tests.rs` 可以整体升级成"命令录制/回放" | 新 `tools/ui_probe`（`--probe \\.\pipe\gloamere-ui`）+ 事件注入 | 小（3-5 天） |

### B 组（借鉴改造）

| # | 能力 | 复用方式 |
| --- | --- | --- |
| **B1** | **HDR 全链路**：fp16 瓦片 + CLL/MDCV 元数据 + **UltraHDR gain map**（`hdrgm:`、`GainMapMax/Min`、`HDRCapacityMin/Max`、`BaseRenditionIsHDR`）+ BC6H 缓存 | 我们 `hdr` 只有零星支持、无 gain map。若做"手机照片 HDR 正确显示"，这是唯一完整参考。wgpu 侧用 `Rgba16Float` 纹理 + 色调映射 shader |
| **B2** | **CMYK + 内置 ICC 软打样**（`resources\icc\JapanColor2001Coated.icc` + `sRGB2014.icc`） | 印刷向差异化。我们已有 `moxcms`，加 CMYK→Lab→sRGB + 打样模拟即可 |
| **B3** | **解码插件 ABI**（`ghde_plugin_query_v1`，版本门 v5，目录扫描，单 DLL 自带依赖，删除即卸载） | 我们已有 `libloading`。用"扩展名声明 + 版本门 + 加载失败降级到 WIC"三件套，比一次性塞进主程序健康得多 |
| **B4** | **策略/路径可观测**：每次解码记录"走了哪条路径、为什么" | 我们的日志目前只有成败。加 `DecodePath` 枚举进 inspect 面板，用户报"这张很慢"时能立刻定位 |
| **B5** | **声明式页面 + 数据推送**（`.uix` + `ui_page_set_*`） | 我们用 egui，不需要标记语言；但"页面 = 一组 (id, 数据类型) + 命令 enum 分发 + i18n key"这套组织方式可以直接搬（我们现在设置页是硬编码布局） |
| **B6** | **菜单项字符串 id → 命令枚举显式映射** | 它的注释写得很明白："加/删命令不破菜单，不要 cast 枚举整数值"。我们 `app_menu.rs` 可对齐 |
| **B7** | **缓存自证**：设置页显示"当前缓存 X MB（N 个文件）"+ 清空按钮 | 用户可感知的性能投资；我们已有 policy cache，缺这层 UI |

### C 组（不抄）

| 能力 | 理由 |
| --- | --- |
| 自研 UI 框架（Widget 树 + D2D + 自研 CSS/Vue 编译器） | 我们已经 egui；复刻等于重写一个 3 MB 框架，纯亏 |
| D2D/D3D11/DirectComposition 直绘 | 我们 wgpu 跨平台，且 egui 已封装 |
| 内嵌 QuickJS 页面脚本 | 增加攻击面（它自己也写了 `eval is not supported` 这类补丁），我们无脚本需求 |
| 打印 | 我们更该走导出（PDF/PNG），窗口系统打印栈是长期负债 |
| `<import>` 组件系统 | 它自己在 1.5.0 就删了（字符串：`component system was removed in 1.5.0`） |

---

## 4. 我们这边现状对照（grep 实测）

| 能力 | GuoheView | gloamere-image 现状 | 差距 |
| --- | --- | --- | --- |
| mip 金字塔 | `get_level_count/pick_pyramid_level` | 无（`pyramid` 0 命中） | **大** |
| 瓦片渲染 | `get_tile_*` + `ui_gh_img_view_*` | 无（`tile` 仅出现在 TIFF/UI 布局语义） | **大** |
| 块压缩缓存 | BC6H 磁盘缓存 | 无（`bc6/bc7` 0 命中）；有 rusqlite 缓存 | 大 |
| 渐进渲染 | `RenderProgressive(ProgressiveMode)` | 无（`progressive` 0 命中） | 中 |
| HDR gain map | UltraHDR / hdrgm | 无（`gainmap` 0 命中） | 中 |
| CMYK 软打样 | CMYK 瓦片 + 内置 ICC | 部分（`cmyk` 2 文件，`icc` 7 文件） | 中 |
| Shell 缩略图 | COM DLL + 18 扩展 | 无（`IThumbnailProvider` 0 命中） | 中 |
| 文件关联 | 分组勾选 + 应用 | 无（`assoc` 仅出现在 animation/tiff 无关处） | 中 |
| minimap | 拖拽平移 + 右键菜单 | 无（`minimap/navigator` 0 命中） | 小-中 |
| 壁纸设置 | `SystemParametersInfo` | 无 | 小 |
| PDF | 子进程 WinRT | 无（`pdf` 0 命中） | 中 |
| UI 自动化 | JSON 管道服务器 | `app_keyboard_tests.rs`（单元级） | 中 |
| 色彩/EXIF | 完整 | **已具备**（moxcms + kamadak-exif） | — |
| 动画 | 4 种 AnimSession | **已具备**（`animation.rs` 46 KB） | — |
| 编辑/标注 | 仅旋转/裁剪框/另存 | **我们更强**（贴纸、区域、AI、对比、重命名） | 我们领先 |

> 结论：我们**不落后于功能广度**，落后的是**"大图/大文件的渲染架构"**（A1/A2/A3）和**"系统集成面"**（A5/A6）。

---

## 5. 落地路线（按投入产出排序）

### 阶段 1：手感（1-2 周，风险低，收益立刻可见）
1. **A4** 三态 + 加载延迟 + 缩放百分比 + `zoom_around(cursor)` —— 纯 UI 改动。
2. **A3** 预览阶梯：
   ```
   enum FastPath { EmbeddedThumb, ReducedIfd, StripSubsample, TileSubsample, FullDecode }
   fn probe(path) -> (Format, Option<FastPath>)   // 魔数嗅探 + 容器内索引
   ```
   先给 `EmbeddedThumb`（RAW/PSD/AI/EPS 都有），首帧立刻上屏，再后台换 `FullDecode`。
3. **B4** 把命中的路径写进 inspect 面板 + 日志：`decode_path=libraw-thumb elapsed=12ms`。

### 阶段 2：架构（3-5 周，风险中）
4. **A1** `TileSource`：
   ```rust
   pub struct LevelMeta { pub w: u32, pub h: u32, pub scale: f32 }
   pub trait TileSource {
       fn levels(&self) -> &[LevelMeta];
       fn tile_size(&self) -> u32;                       // 建议 256 或 512
       fn load(&self, level: u32, tx: u32, ty: u32) -> TileHandle; // 异步 + 可取消
       fn evicted(&self, level: u32, tx: u32, ty: u32);  // UI 显存回收回调
   }
   fn pick_level(zoom: f32, levels: &[LevelMeta]) -> u32; // floor(log2(1/scale)) 夹紧
   ```
   UI 侧只画视口内可见瓦片（`TrimToViewport`），离屏立即释放。
5. **A2** 缓存：
   ```sql
   CREATE TABLE tile_cache(
     src_id INTEGER, mtime INTEGER, level INTEGER, tx INTEGER, ty INTEGER,
     fmt TEXT,          -- 'bc7' | 'bc6h' | 'rgba8'
     bytes BLOB, crc INTEGER, created_at INTEGER,
     PRIMARY KEY(src_id, mtime, level, tx, ty)
   );
   ```
   写入走 `tempfile` + `persist()`（原子 rename）；`src_id` 由规范化路径 hash 得到；淘汰按 `created_at` LRU + 容量上限（对齐设置页 2/5/10/20 GB）。wgpu 需要 `Features::TEXTURE_COMPRESSION_BC`。
6. **A7** UI 探针：
   ```
   \\.\pipe\gloamere-ui-probe  →
     {"cmd":"screenshot","path":"..."} | {"cmd":"click","id":"zoom_in"} |
     {"cmd":"tree"} | {"cmd":"state","id":"viewer"} → {levels,tile_size,zoom,pan,level}
   ```
   egui 侧注入 `RawInput` 即可，截图用 wgpu 读回。

### 阶段 3：系统集成（并行，2-3 周）
7. **A5** `crates/shell-thumb`：`IThumbnailProvider` + `DllRegisterServer` 按扩展名注册 CLSID；内部 `LoadLibrary("ghde-equivalent")`，失败返回 `E_FAIL` 让 Explorer 用系统默认。
8. **A6** `crates/pdf-worker`：`Windows.Data.Pdf`（WinRT，零第三方依赖）→ 位图走共享内存回主进程；超时即杀进程（复用现有 JobObject）。
9. **A5b** 关联管理器：读 `HKCU\Software\Classes\.<ext>` 现状 → 分组展示 → 应用（`SHChangeNotify`）+ 失败逐项汇报。

### 阶段 4（差异化，可选）
10. **B1** UltraHDR gain map 渲染；**B2** CMYK 软打样 + 内置 `JapanColor2001Coated.icc`（该 ICC 是公开的 Japan Color 2001 Coated 特性文件，可合规获取）。

---

## 6. 证据与复现

产物都在 `analysis/GuoheView/`：

| 文件 | 内容 |
| --- | --- |
| `pe_dump.py` / `strdump.py` / `strdump2.py` / `carve_uix.py` | 解析与切割脚本（纯标准库） |
| `ghde_pe.txt` / `coreui_pe.txt` / `others_pe.txt` | 节表、导入、全量导出 |
| `coreui_exports.txt` | core-ui 1598 个导出（可 grep 出 443 个 `ui_*`） |
| `ghde.ascii.txt` / `coreui.ascii.txt` / `GuoheView.ascii.txt` | ASCII 字符串（含源码路径、RTTI、报错原文） |
| `*.utf8cjk.txt` | UTF-8 中文串（设计注释、UI 文案、i18n） |
| `uix/app.uix`（58 KB）`uix/settings.uix`（34 KB）`uix/image_info.uix`（4 KB）`uix/lang_zh-CN.ini`（11 KB） | 从 `.rdata` 硬切出来的明文页面与语言包 |

复现：

```powershell
$py = "C:\Users\Administrator\.dsh\dsh-runtimes\dsh-primary-runtime\dependencies\python\python.exe"
$out = "F:\Gloamere\code\gloamere-image\analysis\GuoheView"
& $py "$out\pe_dump.py" "D:\Program Files\GuoheView\ghde.dll" > "$out\ghde_pe.txt"
& $py "$out\strdump.py" $out "D:\Program Files\GuoheView\ghde.dll"
& $py "$out\carve_uix.py"
```

---

## 7. 一页备忘：如果只抄三件事

1. **视图不认识解码器**（`ui_gh_img_view_set_tile` 那条边界）—— 先把 `TileSource` trait 立起来，后面所有性能优化都有落点。
2. **第一帧要便宜**（策略阶梯 + 命名 + 可观测）—— 用户对"打开速度"的感知 90% 来自第一帧，不是最终质量。
3. **把 UI 变成可脚本化的对象**（JSON 探针）—— 一次投入，之后每次改 UI 都能自动回归，尤其是瓦片/缩放这类"眼睛看不出、断言能看出"的 bug。
