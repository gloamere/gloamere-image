# 扩展格式的 Windows 安装与恢复兼容

记录日期：2026-10-22。本文记录安装集成代码和验证边界，不将源码契约或内存后端回归当作真实安装包生命周期验收。

## 当前登记范围

默认应用候选和可选 Explorer“Open with gloamere-image”菜单登记下列 17 个扩展名：

`.jpg`、`.jpeg`、`.png`、`.gif`、`.webp`、`.bmp`、`.ico`、`.apng`、`.tif`、`.tiff`、`.avif`、`.heic`、`.heif`、`.dng`、`.nef`、`.arw`、`.cr2`。

RAW 扩展名对应内嵌预览快览，不表示完整原片解码。未登记 `.raw` 或 `.cr3`。安装器仍仅写 HKCU 的产品专有候选、ProgID、发现项和可选菜单；不修改 UserChoice、扩展名默认值、系统策略或其他程序的登记。卸载只移除所有权及文本/类型均精确匹配的值，保留用户或其他程序改动。

## 历史 profile 与当前 profile

Inno 保留三个历史精确 profile：早期 Legacy、v0.4 JPEG/PNG、v0.5 JPEG/PNG/GIF/WebP。当前 v0.7 profile 独立声明 17 个后缀和新描述，不通过拼凑部分旧值授予覆盖权限。

Rust integration journal 的 schema 和序列化字段形状保持 1。校验器通过两个固定、完整的值/键集合识别历史五后缀 profile 与当前 17 后缀 profile：

- 历史 profile：70 个登记值、19 个产品专有键；保留历史描述、ProgID 文本和全部精确预期值。
- 当前 profile：154 个登记值、43 个产品专有键。
- 不接收来源于包、远端配置或任意 JSON 字段的注册路径或扩展名列表；不完整、重复、混合或未知字段仍拒绝。

## 旧稳定入口的原子桥接

旧 `gloamere-image.exe` 会在执行保留恢复 helper 前校验整份 journal，因此不能在旧入口仍在位时发布只有新代码认识的快照。转换按以下顺序进行：

1. 捕获完整当前范围并确认新增登记的预像全部缺失，投影出旧入口能验证的五后缀快照，保存文件备份和 journal，再公布活动指针。
2. 持久化 Installing/write-intent；复用已有 bootstrap 的原子文件发布，先安装恢复能力完整的新稳定入口。成功前其他 payload 和注册状态不变。
3. 新入口落盘后重新捕获完整 17 后缀预像，并逐字节比较历史部分，拒绝桥接期间变更。持久化扩展 profile 后才允许 Inno 写新菜单、候选和 payload。
4. 已使用完整 17 后缀 profile 的正常后续更新继续保留稳定入口，不每次替换根程序。

回滚则先恢复其他文件、完整登记及快捷方式，读回成功后将 journal 降回五后缀 profile并持久化，最后恢复旧稳定入口。由此覆盖“新入口已替换但仍为旧快照”“已扩展快照”“登记已恢复但旧入口未恢复”“旧入口恢复后终态尚未持久化”的中断边界。

为保证旧入口在初始桥接阶段也能校验文件清单，解码器运行文件置于既有允许的 `third-party-notices/codecs/runtime/` 子树。它们与其他 payload 一样受 manifest 的逐文件大小和 SHA-256 绑定，并保留对应许可证、源码和构建说明；加载器使用受信安装位置的绝对路径。没有扩大旧入口不认识的 `runtime/codecs/` 路径白名单。

## 解码器分发输入和发布入口

运行库的根 pin 是 `src/modern_formats/codecs-lock.json`，仍为 schema 1 的 `files` 映射。当前包含 `avifdec.exe`、`heif-decoder.exe`、`heif.dll`、`libde265.dll`、`vcruntime140.dll` 五个文件；不得依赖开发机已安装的 VC Runtime。打包器按完整映射校验，不通过另写“四文件”列表漏掉后加依赖。

`scripts/codec-distribution-lock.json` 独立固定 11 个组件、32 个材料的版本、来源和 SHA-256，并要求每一个运行文件有唯一所属组件。它覆盖官方 libavif 工具静态链接的 dav1d、libaom、libyuv、libpng、zlib、libjpeg-turbo，另有两个 LGPL 库、完整 helper 源码和 Microsoft runtime 许可。LGPL 包必须同时有原始对应源码和可重建说明；包内保存完整 LGPL/GPL 文本、两份原始 tar.gz、helper CPP/CMake/Python 提取器和构建脚本。上游许可证按实际固定 tag/commit 留存，Microsoft 官方网页按本次下载的原始内容固定 hash。该材料清单不代表法律或专利审查结论。

供发布命令读取的 `CodecsRoot` 结构如下，所有路径均为固定清单，不扫描任意可执行文件或从 PATH 猜测库的位置：

```text
codec-distribution/
  distribution.json          # 与仓库 distribution lock 的内容一致
  runtime/                   # 根 runtime lock 中全部 exe/dll
  materials/                 # distribution lock 中全部对应材料
```

本轮已核验并保留的输入根为 `F:\CodexData\gloamere-image\finish-20261022\artifacts\codec-distribution`，约 17.9 MB。保留它用于本次发布复现和后续重建；若输入需要更新，先修改、审查并重新冻结对应根锁，不能通过重算 payload manifest 绕过运行库 pin。`collect-licenses.py --codecs-root` 是必填，收集、stage 和最终 payload 校验都会检查完整锁；缺少运行文件、许可、对应源码或重建材料一律失败。

`build-release.ps1` 的 `-ArtifactRoot` 和 `-CodecsRoot` 为必填；`-BuildTarget` 必须显式指向现有 F 盘共享缓存。发布输出必须是 `ArtifactRoot` 的新建子目录，拒绝原目录、路径逃逸、前缀相似的旁路目录和 reparse/junction。Python stage/compile/validate 入口接收同一个 `--artifact-root`；未显式给 root 的旧直接入口保留原 dist 约束。主脚本固定 F 盘任务根并调用资源预检，调用者仍须用 resource-guard build 持有全机重型互斥锁。

为让实际 Windows 解码测试使用与正式包相同的 pin，主脚本在 debug/release 构建后、各自测试前，将已验证输入中的 runtime stage 至对应 `target-triple/debug|release/third-party-notices/codecs/runtime`。仅新文件或同 hash 文件可使用，冲突文件保留并报错；不依赖环境变量、工作目录或临时 PATH 回退。

下列命令使用现有官方 Inno、现有工具链和共享缓存，输出目录必须尚不存在。`GLOAMERE_ANIMATION_SOAK_SECONDS=1` 明确表示本次只跑短烟测，报告会写 `short_smoke_only`；默认完整动画内核长测仍为每 profile 1800 秒。短烟测不替代后续长时间播放及 GUI 验收。

```powershell
$env:GLOAMERE_ANIMATION_SOAK_SECONDS = '1'
C:\Python314\python.exe -B C:\Users\Administrator\.codex\resource-guard\guard.py build `
  --output F:\CodexData\gloamere-image\finish-20261022\artifacts\release-format-completion `
  --reserve-gib 12 -- powershell -NoProfile -ExecutionPolicy Bypass -File F:\Gloamere\code\gloamere-image\scripts\build-release.ps1 `
  -Compiler C:\Users\Administrator\Documents\Codex\2026-10-08\task\toolchain\inno-6.7.3\compiler\ISCC.exe `
  -ToolchainRoot C:\Users\Administrator\Documents\Codex\2026-10-08\task\toolchain `
  -PythonCommand C:\Python314\python.exe `
  -ArtifactRoot F:\CodexData\gloamere-image\finish-20261022\artifacts `
  -Output F:\CodexData\gloamere-image\finish-20261022\artifacts\release-format-completion `
  -BuildTarget F:\CodexData\gloamere-image\ui-implementation-20261021\build\target `
  -CodecsRoot F:\CodexData\gloamere-image\finish-20261022\artifacts\codec-distribution
Remove-Item Env:GLOAMERE_ANIMATION_SOAK_SECONDS
```

## 验证与残留边界

- 轻量 Python 源契约：默认应用集成 18 项、历史品牌迁移 27 项通过；这些测试不调用 Windows 注册表或 Inno 编译器。
- 新增 Rust 回归验证完整 profile 形状、旧预像绑定、17→5 恢复投影、部分/外来登记拒绝，以及桥接发布与回滚持久化切点和 codec 文件恢复。由主任务统一编译和执行，未在子任务重复建立环境。
- 原有 Setup 中断枚举扩至 24 个切点，验证文件和 journal 的发布/恢复顺序；该循环使用 `fixture=true`，不会产生实际 17 后缀的 native integration 快照。完整 17→5 形状、值和键恢复由独立内存后端回归覆盖，不能将两类验证合称真实旧入口升级验收。正常后续更新仍有“不替换稳定入口”回归。历史 exe 配合真实注册状态的升级恢复仍需隔离 Windows 环境，目前未完成。
- 打包 Python 回归本轮由主任务执行 69 项：66 通过、3 项按平台/权限条件跳过（非 Windows 编译拒绝、POSIX FIFO、缺少 symlink 权限）；reparse 属性拒绝另有不依赖 symlink 权限的回归。合成 PE fixture 独立生成自己的测试 pin，不给正式 CLI 增加覆盖根锁的入口。覆盖缺运行库/源码/许可、错误 hash、重算 manifest 伪装换库、静态依赖漏项、LGPL 材料不完整、外部输出边界和原证据不覆盖。真实五文件与 32 个材料另按正式根锁完整读回验证。
- 实际 Setup 的安装、从旧版升级、强制中断、健康失败回滚、卸载及真实用户默认选择保护，必须由同一冻结候选在隔离 Windows 环境运行后另行记录；本说明不声称这些现场步骤已通过。
- 完整发布测试会执行 ignored worker 故障用例；`--all-targets` 构建包含其 `fault_worker` example。测试证据通过 `GLOAMERE_TEST_OUTPUT` 分别写入该发布目录的 `internal/test-output/debug` 和 `internal/test-output/release`，避免两种 profile 互相覆盖；未显式设置时使用该测试自身的临时目录，拒绝相对路径。三个 AI UI 人工产物用例需要额外开关，发布命令保存并清空这些开关，报告明确记录 `ai_ui_render_qa=not_requested`，不把 early return 计作实际渲染验收。
- 发布前轻量只读检查了当前 Windows `cargo tree --workspace --locked --offline --target x86_64-pc-windows-msvc --edges normal,build`：452 个外部 Rust 依赖的 776 个发布许可证文件存在且为常规文件，26 个精确 cache fallback 包的材料 hash 验证通过，缺项为 0；另复核 11 个 codec 包。该检查没有构建或复制整个依赖环境。`-ToolchainRoot` 现在精确传给 MSVC 初始化及 Cargo/Rustup 定位，不要求目录名必须叫 `toolchain`。
- 实际初始化后检查 CMake、Ninja、NASM 的名字和来源；初始化脚本在 PATH 缺项时复用显式工具链下已有的 VS bundled CMake/Ninja 和 NASM 3.02，发布预检要求三者均可定位并记录来源。没有下载工具或建立另一套环境。native 安装静态契约 31 项通过，原子发布契约沿 `copy_durable → storage → private_publish` 验证实际 write-through 句柄、同目录句柄 rename 和前后 flush；目录 pin 契约验证仅 READ sharing，既有 lock leaf 按设计保留 READ/WRITE sharing 且禁止 DELETE sharing。

## v4 候选完成记录

2026-10-22 已完成 v4 的 Windows x64 构建、测试和 Inno Setup 编译；最终总报告的 21 个门禁全部为 `passed`。总报告记录完成时间为 `2026-10-22T05:34:06.9584854Z`。本候选为 `0.7.0`，构建时 HEAD 为 `c463971a26ce688a55174da834ecdfc7c77c02ad`，`git_dirty=true`，源码身份应表述为包含工作区改动的候选。

安装包为 [gloamere-image-0.7.0-Win64-Setup-unsigned.exe](F:/CodexData/gloamere-image/finish-20261022/artifacts/release-format-completion-v4/release/gloamere-image-0.7.0-Win64-Setup-unsigned.exe)，实际大小 **21,065,995 字节**，SHA-256 为：

```text
1583c6d7917b3d7ec039c3f9ca39dfbea97c0251db1f69885ee33b47e4d8de50
```

实际文件的大小和 hash 已与同目录 `.sha256`、安装器报告及最终总报告绑定。证据路径如下：

- 两份内容相同的最终总报告：[v4 根目录报告](F:/CodexData/gloamere-image/finish-20261022/artifacts/release-format-completion-v4/release-build.json)、[release 目录报告](F:/CodexData/gloamere-image/finish-20261022/artifacts/release-format-completion-v4/release/release-build.json)。
- [安装器报告](F:/CodexData/gloamere-image/finish-20261022/artifacts/release-format-completion-v4/release/installer-build.json)及[安装包 hash sidecar](F:/CodexData/gloamere-image/finish-20261022/artifacts/release-format-completion-v4/release/gloamere-image-0.7.0-Win64-Setup-unsigned.exe.sha256)。
- [最终 payload manifest](F:/CodexData/gloamere-image/finish-20261022/artifacts/release-format-completion-v4/internal/payload/MANIFEST.json)：`files` 内 **875 个文件条目**，连同 `MANIFEST.json` 本身共 876 个文件；manifest SHA-256 为 `08a15660bfec4bfb268a2f5b47137bb23c926d07c70eca51e9585627c4102ca6`。
- [最终包只读审计](F:/CodexData/gloamere-image/finish-20261022/artifacts/final-package-audit.json)：`status=passed`，核验两份总报告、Setup、payload 文件和完整 codec 运行库/材料清单；正式根锁对应 5 个 runtime、11 个外部 codec 组件、32 个材料，许可缺项为空。
- [Debug 测试日志](F:/CodexData/gloamere-image/finish-20261022/artifacts/release-format-completion-v4/internal/logs/debug_tests.log)、[Release 测试日志](F:/CodexData/gloamere-image/finish-20261022/artifacts/release-format-completion-v4/internal/logs/release_tests.log)。

Debug、Release 各有 22 个 suite、Rust 报告各 **727 passed / 0 failed / 0 ignored**。每个 profile 包含三个未请求人工渲染时直接返回的 AI 用例，剔除这三项后各为 **724**；这不代表 AI 渲染或分类质量验收。动画用例本轮显式使用每 profile 1 秒，报告为 `short_smoke_only`，GUI 播放仍为 `not_run`。

[PE 导入审计](F:/CodexData/gloamere-image/finish-20261022/artifacts/pe-import-audit.json)只读取 3 个正式应用 EXE 和 5 个 codec 组件的文件字节，8 个文件均为 AMD64/PE32+，延迟导入目录均为空。3 个应用 EXE 没有直接或延迟导入 VC Runtime/UCRT，与静态 CRT 请求一致。非系统导入只有 `avifdec.exe → VCRUNTIME140.dll`、`heif-decoder.exe → heif.dll`、`heif.dll → libde265.dll` 三条，全部由正式根 pin 覆盖。

[PE 审计与最终 payload 绑定报告](F:/CodexData/gloamere-image/finish-20261022/artifacts/pe-import-payload-binding.json)为 `status=passed`，8 个审计 hash 均与最终 manifest 和实际 payload 字节相同：launcher 位于安装根，UI/worker 位于 `runtime/`，5 个 codec 文件位于 `third-party-notices/codecs/runtime/`。该绑定报告 SHA-256 为 `d640433d8f57c4703e091f816862e554c1ff2d57a8f1f60640468070c9d14346`。

PE 结果仅覆盖导入表和延迟导入表；显式 `LoadLibrary`、可选 AI/GPU/插件组件、导出转发和真实 OS 入口可用性不在此次验证范围内，不能据此声称完整运行时依赖闭包。GPU 执行结果由独立报告记录，本节仅记录构建与文件审计事实。

本候选 `signature_status=NotSigned`，尚未执行真实安装、旧版升级、回滚或卸载验收，尚未对外发布。当前报告的 `windows_lifecycle_qa=not_run`、`windows_visual_qa=not_run`、`ai_ui_render_qa=not_requested` 应保留。17 后缀的安装代码及源契约通过情况见前文，真实用户默认选择保护和旧稳定入口恢复仍需隔离 Windows 验收。

上述 v4 产物与审计材料保留在 `F:\CodexData\gloamere-image\finish-20261022\artifacts\`，用于本任务复核、重建和候选交接；本轮不回收。只读复核入口为 `audit-final-package.py`，后续隔离安装验收应使用上述固定 hash 的 Setup 并单独留存结果。前文命令示例及 v4 输出目录已被历史尝试或本候选使用，重跑须选择新的 fresh 输出目录，不能覆盖这些证据。

## 本机 staged/runtime 启动准入记录

v4 的实际 `internal/payload/runtime/gloamere-image-ui.exe` 首轮 smoke 超时，尚未进入图像渲染。后续单窗口可见诊断读到“受保护路径的写入权限不安全或不受支持；拒绝继续”；确认后进程以 1 退出。该错误发生在 `RuntimeGuard::acquire`，早于 `--smoke` 解析和 GPU 初始化，不能计作 GPU 渲染失败或通过。

KnownFolder 与权限元数据的只读核对显示：本机用户 profile 祖先存在向固定可信集合之外主体授予的 Allow ACE，权限 `0x1201bf` 与祖先写权限掩码 `0x500d0150` 相交为 `0x110`（`FILE_WRITE_EA | FILE_WRITE_ATTRIBUTES`），且不是 inherit-only，因此按现有策略触发拒绝。产品状态目录与两个锁对象的 owner 另为 Administrators 而非精确 TokenUser，构成后续严格私有目录检查的独立阻断。所查对象没有 OWNER_RIGHTS ACE，本次不是该兼容性问题；没有调整 trust、ACL、owner 或任何用户状态。

完整的本机 KnownFolder、TokenUser、路径 owner/SDDL/ACE 和首个掩码判定仅保留在 [staged-startup-admission-diagnosis.json](F:/CodexData/gloamere-image/finish-20261022/artifacts/staged-startup-admission-diagnosis.json)，不写入仓库中的本机身份清单。诊断没有读取用户状态 JSON、环境变量或凭据，也没有自动修复既有对象。原始 [v4 smoke 日志](F:/CodexData/gloamere-image/finish-20261022/artifacts/gpu-format-acceptance-v4.log)、[启动诊断日志](F:/CodexData/gloamere-image/finish-20261022/artifacts/staged-startup-diagnostic-v4.log)、[可见诊断退出日志](F:/CodexData/gloamere-image/finish-20261022/artifacts/staged-startup-diagnostic-v4-visible.log)及对应失败记录均保留；可见错误文字来自主任务的 UI Automation 观察，可见诊断日志本身记录退出 1。

后续使用最终 payload 的同一批 8 个二进制，在 F 盘单独开发目录中直接运行 UI，并单独绑定 hash、记录 GPU 结果。这只验证相同字节的图像与渲染行为，不能关闭上述安装布局准入阻断，也不能代替稳定 launcher、真实安装、升级、回滚或卸载验收。原 staged/runtime 失败记录继续保留，不修改产品验证策略。
