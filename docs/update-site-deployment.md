# 图片查看器更新站点部署

记录日期：2026-10-22。此站点只存放独立签名的应用更新公开文件；HTTP 服务自身不签名、不产生根密钥、不将安装包视为可信。本文将本机测试、服务器回环部署和正式 HTTPS 上线分开记录。

## 当前部署边界

用户指定服务器为 `175.24.190.175`，使用域名 `image.gloamere.cn`。用户已提供 DNS 控制台截图，新增 `image` 的 A 记录指向 `175.24.190.175`，TTL 为 600 秒；随后通过 SSH 在该服务器执行 `getent`，已解析到 `175.24.190.175`。本机代理 DNS 返回的 `198.18.*` 假 IP 不作为公网解析依据；当前记录也不代表已验证全球递归 DNS 收敛。域名仍在备案流程中，本次仅部署服务器内部回环服务，不启用公网 HTTP/HTTPS、不开放防火墙或安全组，不绕过备案和 TLS。

| 项目 | 配置 |
| --- | --- |
| 服务代码 | `/opt/gloamere-image-updates` |
| 唯一公开文件根目录 | `/srv/gloamere-image/public` |
| 专属系统账户 | `gloamere-image-updates`，无登录 shell，无目录写权限 |
| systemd 服务 | `gloamere-image-updates.service`，开机启动，失败重启 |
| 内部监听 | `127.0.0.1:18741` |
| 健康检查 | `http://127.0.0.1:18741/healthz` |
| HTTPS 反代模板 | `tools/update-site/image.gloamere.cn.nginx.conf.template`，仅保存模板，未启用 |

已有 `/opt/vaultwarden` 及其 `127.0.0.1:8222` 容器保持原样；部署脚本不访问容器 Env、凭据或数据库，不停止或重建该服务。

健康检查固定明确返回 `publication: "not_configured"`；本轮后续只读核验仍为 `ok` / `not_configured`。这只表示只读文件服务正在运行，不表示已有合法的 TUF 根、元数据、安装包或生产发布。本次不上传伪造 TUF 元数据，也不生成或上传签名私钥。

## 文件读取和进程边界

服务只允许 GET/HEAD，其他方法返回 405；没有上传、管理接口或目录索引。路径只接受长度有界的 ASCII 文件名和目录名，拒绝隐藏文件、`..`、反斜杠、双重编码、编码分隔符和 URL 查询。JSON 与二进制均禁用浏览器缓存，未知文件类型按附件字节流处理，不渲染网页脚本。

Linux 文件读取通过根目录描述符逐层 `openat`，每层使用 `O_NOFOLLOW`，最终必须为普通文件。根目录、父目录或文件符号链接均拒绝；读取期间路径被替换也不会跳出已经打开的公开目录。单文件上限 4 GiB、分块 64 KiB，至多 16 个连接工作线程，套接字超时 20 秒。systemd 另限制内存、任务数、文件描述符、权限和可写路径。这些约束不替代客户端的签名、有效期、长度和哈希校验。

服务日志只记录状态码和字节数，不记录请求地址、查询参数、认证头或其他请求头。代码和公开目录由 root 管理，服务账户仅能读取；签名密钥永远不得放进 `public` 或该服务器。

## 复现部署

本地运行 HTTP 和路径测试：

```powershell
Set-Location F:\Gloamere\code\gloamere-image\tools\update-site
C:\Python314\python.exe -B -m unittest -v test_server
```

Windows 上的 4 项 Linux 描述符用例会明确跳过，不能计为通过。本轮在 Ubuntu 上先运行全部 11 项测试，全部通过后才安装自己的服务。`tools/update-site/install.py` 是部署端安装入口；它使用专属系统账户和项目归属标记，发现未知目标会停止，更新自己的旧版本时先保留代码和单元备份，不清理公开发布文件。

本次使用已配置的 SSH 公钥认证和严格主机密钥校验，没有接收或记录密码参数。只上传本项目公开代码、测试、systemd 单元和未启用的反代模板。

部署证据默认保存在 `F:\CodexData\gloamere-image\finish-20261022\artifacts\update-site`，包含前后监听元数据、Linux 测试日志、安装输出、健康读回和公开源码 SHA-256。保留这些文件用于本轮验收；没有复制仓库或创建新 Git 工作树。

### 本地部署脚本异常

本轮初始自动部署入口 `F:\Gloamere\code\gloamere-image\tools\update-site\deploy.ps1` 在输出服务 `active` 后以代码 1 结束，随后该本地文件不再存在，末尾证据记录步骤未完成。没有执行重建、换名、编码或改路径以绕过可能的防护。

限定该路径的 Windows Defender 检测记录和事件查询没有得到匹配记录；设备安装了 Kaspersky 和 Windows Defender，但没有证据能确定删除原因或威胁名称，因此将原因记录为未知，不能声称已确认被某个安全产品拦截。后续重新启用自动部署前，需要人工审查防护历史和这段部署操作。

服务本身已通过独立只读 SSH 再次核验：`active/running`、开机启用、回环健康检查成功；其代码 SHA-256 与本地公开源文件一致。服务器临时上传目录 `/tmp/gloamere-image-updates-ePADK3T7gQlh` 起初因该异常保留。后续资源收尾经明确授权，重新核验真实路径、`ubuntu:ubuntu` 所有权、常规文件类型与精确清单：只有 `server.py`、`test_server.py`、`install.py`、`image.gloamere.cn.nginx.conf.template` 和 `gloamere-image-updates.service`，五项 SHA-256 均与本地及已安装文件一致，无未知或唯一内容。

删除前只读筛查了 `/proc` 中 145 个进程的 cwd 与 914 个 fd 链接，没有指向该精确目录的引用，也没有关键检查错误；未读取进程命令行、环境变量或未知文件正文。服务 `WorkingDirectory`、MainPID `743569` 的 cwd 仍在 `/opt/gloamere-image-updates`，启动代码在 `/opt`、公开文件根在 `/srv`。随后只逐个 unlink 上述五个已核验常规文件，再 rmdir 该精确空目录，读回确认目录已不存在；没有执行递归删除或修改其他目录。删除后 `/opt` 源码及 `/etc/systemd/system` 单元哈希不变，服务仍为 `active/running/enabled`，回环健康检查为 HTTP 200、`ok` / `not_configured`，没有重新部署或重启服务。

本次删除文件的逻辑大小合计 **21,156 B**；`df -B1` 读回 `/tmp` 的 tmpfs 可用空间从 **3,993,964,544 B** 变为 **3,994,001,408 B**，实际差值为 **+36,864 B**。该差值与文件逻辑大小分开记录，且不是磁盘释放量。初次只读核验记录保留在 `artifacts/update-site/staging-readonly-20261022.json`，实际删除及前后哈希、进程引用、服务和空间读回记录保存在同目录的 `cleanup.json`；这些路径均位于本任务的 F 盘证据目录。此次仅回收自有临时上传副本，没有重建本地 `deploy.ps1`，脚本消失原因仍为未知。

## 本机 HTTPS 升级演练

对外发布前可在 Windows 本机用 `tools/update-site/rehearse.py` 验收完整安装链。需要 Python 3.12 或更新版本以及 `cryptography`。这个入口只绑定随机的 `127.0.0.1` 端口，不修改系统证书存储。测试证书、签名和版本号只供本轮使用，禁止用于正式发布或分发。

1. 在已核对的构建卷预留独立输出目录，确定目标安装包路径。下面的 `$trial` 必须尚不存在，`$setup` 指向这次为 Windows x64 构建的目标安装包。服务会等待安装包完成，不必预先生成。
2. 从仓库根目录启动服务并保持进程运行。

```powershell
C:\Python314\python.exe -B tools\update-site\rehearse.py --output $trial --installer $setup --version 1.0.1 --release 1
```

3. 核验 `public-bundle.json` 的地址、`root.json` 的 SHA-256 和签名，以及 `ca.pem` 的指纹。元数据有效期为 24 小时。用仅限演练的来源版本构建，将公有根、地址和这份 CA 同时固定到 UI 与启动器，限制到本轮回环地址，并单独存放信任状态。不得更改生产默认信任或关闭 TLS 校验。仓库默认构建不会从命令行或配置文件导入这些根。
4. 核验当前安装归属与启动器哈希。仅在确实需替换已知启动器时，给 `scripts/build-installer.py` 传入 `--replace-launcher-sha256` 和原启动器的完整 SHA-256。先通过同版引导安装与首次启动验证，再构建目标版本。核验目标包清单、启动器前身、版本和哈希，并确认没有携带演练用的地址、根或 CA。
5. 对照构建记录独立复核安装包字节数和 SHA-256。将核准的小写 SHA-256 以 ASCII 无 BOM 写到 `$trial` 下新文件，用同卷重命名发布为 `publish.sha256`。服务会校验同目录的 `installer-build.json` 和实际安装包，再签发一次 targets、snapshot、timestamp。没有网络写入接口。
6. 通过来源版本检查更新，核验签名、发布序号、下载包长度和哈希。正常退出后等待安装完成，重新从稳定入口打开，检查安装事务已从 `pending_health` 进入 `committed`，并核验文件、偏好与下载清理。单独验证服务健康或单独运行安装包都无法覆盖这一过程。
7. 在 `$trial` 下新建 `stop` 文件，等待服务退出并确认监听端口已释放。下次从新的临时根重新开始。演练签名不提供 Windows Authenticode 发布者身份。

原地演练会留下本机安装记录。示例的序号 1 仅适用于没有发布历史的设备。检查 `transactions/installed.state` 和 `transactions/failed-releases.json`，重试时使用高于已安装和已隔离序号的新 `release_id`，同步更新命令中的 `--release`。更换演练根不能重置已有的回滚保护。接入正式站点时，先通过经核验的引导包部署正式公钥和 HTTPS 地址，再发布版本号更高且序号继续递增的包。

验收时核对 `transactions/installed.state` 中的版本、前一健康版本、发布序号和安装包哈希。界面收到本次结果后会在 `last-announced.json` 中记录相同哈希。首次启动的健康检查通过后，旧快照仍可能在后台清理。保留自动回滚的快照和失败包，等稳定启动器结束后再复测。

## 正式 HTTPS 上线所需条件

1. `image.gloamere.cn` 的 **A 记录已配置为 `175.24.190.175`，TTL 600 秒**，服务器侧解析已读回。备案审核完成并允许对外提供本站内容后，仍需从外部网络核验正式解析与可达性。没有核验可用 IPv6 时不要添加 AAAA；子域若改用 CDN/代理，客户端 URL 与证书仍必须匹配该域名。
2. 取得包含 `image.gloamere.cn` 的有效公有 TLS 证书及完整证书链，确认域名所有权、续期责任和到期监控。证书密钥由服务器证书工具管理，不出现在源码、聊天或更新目录。可采用 DNS-01 完成域名验证，不能用自签名证书、关闭校验或 IP 明文 HTTP 代替 HTTPS。
3. 在本地完成发布信任根配置和独立签名，再只上传公开根元数据、发布元数据及匹配的安装包。保持客户端预期的路径、版本、长度、哈希、有效期和回滚保护，不将 `healthz` 成功当作签名仓库已发布。
4. 在核验现有站点与端口后，安装或复用 HTTPS 反代；先校验证书路径与配置，使用模板建立**只针对该子域**的虚拟主机。确认主机/云安全组允许所需 443 端口后再启用；本次没有执行该步骤，没有改现有站点、防火墙或安全组。
5. 从外部机器验证 DNS、证书主机名/链/有效期、GET/HEAD、篡改和过期元数据拒绝，再用同一正式安装候选验证检查更新、下载、退出后安装、升级、回滚及旧版恢复。仅服务器回环测试不构成这些验收证据。

## 运维与回收

```sh
sudo systemctl status gloamere-image-updates.service --no-pager
curl --fail http://127.0.0.1:18741/healthz
sudo ss -ltnp
```

本服务是用户授权保留的更新站点准备环境，任务结束后继续运行，不按临时服务回收。停用时仅停止/禁用 `gloamere-image-updates.service`，先保存仍需保留的公开发布文件与自有代码备份；不得为了更新站点清理而停止、删除或迁移 Vaultwarden。删除目录需要单独核对归属、仍被安装客户端使用的历史版本，以及运行进程引用。
