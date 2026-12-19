# 上线助手 · 进度快照（供上下文压缩/新会话接手用）

更新时间：2026-10-12。详细设计见 DESIGN.md，使用说明见 README.md。

## 项目与约束

- 项目：`D:/AI/SSH_Tunnel_manager`，SSH 隧道发布管理桌面应用（Tauri v2 + Rust 核心）。
- 用户硬约束：**pi-web 绝不接管**（当前会话依赖它的隧道，动它=断线）；karryn viewer 可接管；每个服务要有访问控制；轻量/美观/直觉；速度优先；中文人话汇报。
- 云端：api.example.com（120.26.196.197），nginx 由小皮面板管理，证书走面板。

## 已完成（全部有验证）

- **核心库 shangxian-core**：`job`（作业对象，崩溃零孤儿）、`ssh`（写死 System32 ssh.exe、每服务独立连接）、`supervisor`（状态机+退避 2→30s+精确清理触发）、`config`（`config.json` 放数据目录，原子写入，版本 5）、`guardian`（守护/启停/导入/服务器/日志）、`cleanup`（**按端口精确清理**残留 sshd 会话 + **本机 bcrypt** 访问密码哈希）、`local_ports`、`import`（解析 ps1/sh 两种写法）、`nginx`（片段生成 + `vhostDir` 解析）。
- **Tauri 壳**：托盘常驻（关闭=缩托盘）、单实例锁、`--hidden` 静默启动；命令：get_snapshot、service_start/stop/restart、remove_service、list_local_ports、add_service、scan_imports、import_services、get_logs、save_server、delete_server、hash_password、get_nginx_snippet、get_autostart、set_autostart、get_data_dir、open_data_dir。
- **前端**：设计系统（深浅色）、服务列表（五状态三件套+修复带）、3 步发布向导、导入弹层、日志弹层、nginx 配置弹层、服务器页（增删改）、设置页（主题/开机自启/配置文件夹）、卡片 ⋯ 菜单。
- **验证证据**：残留清理端到端测试通过（撞端口→自动清理→重连稳定）；`env_checks` 4 测试、`guardian_docker` 2 测试全过；界面截图逐页检查过。
- **踩坑记录**：Windows 有两份 ssh（用 System32 那份）；schtasks 建任务被拒（要管理员）→ 开机自启改用 HKCU Run 注册表键；Tauri 2.12 在 Windows 无 overlay 标题栏；`core/` 改动不会触发 tauri dev 重建（需 `touch app/src-tauri/src/lib.rs`）；容器里查端口持有者要以隧道用户身份（root 缺 CAP_SYS_PTRACE）。
- **云端配置弹层精简**（2026-10-12）：说明压成 4 条短句（按密码/白名单条件追加）；删除「复制这段」按钮和独立的证书续期卡片，改为示意图里每个高亮段首行行尾的小「复制」按钮（复制该段原文含注释，1.6 秒「已复制 ✓」）；未填网址/无保护的警示行不配按钮。验证：`app` 的 `npm run build` 通过、`cargo test -p shangxian-core` 全绿。

## 当前运行状态

- 应用：`npm run tauri dev` 看护中（日志 `.setup/tauri-dev.log`）。
- 配置：服务器 srv-target（本地靶机 127.0.0.1:2222）、srv-api（香港-1）；服务 pi-web（**已暂停**，30141→13041）、karryn viewer（已暂停，8787→18787）、demo-target（运行中，18083→19103，本地靶机）。
- 本地 Docker 靶机：容器 `sshd-test`（用户 tun，密钥 `.setup/target_key`，AllowTcpForwarding 已开，`find_port_owner` 脚本已装）。

## 常用命令

```bash
# 开发运行（cargo 不在 PATH，要补）
cd app && export PATH="$HOME/.cargo/bin:$PATH" && npm run tauri dev
# 测试
cargo test -p shangxian-core --test env_checks
cargo test -p shangxian-core --test guardian_docker -- --ignored   # 需靶机
# 截图自检
./target/debug/capture.exe 上线助手 .setup/shot.bmp
```

## 待办（按优先级）

1. （可选）接管 viewer 的实战演练；nginx 片段目前按设计“人工应用”
2. 第二台电脑（203.0.113.10）部署：导入 comfyui(18188)、409piweb(13042)
3. 文档已随 v0.5 全景修复更新（README / DESIGN / PROGRESS / 使用手册 / AGENTS.md / SKILL，见下节）

## 自绘标题栏（2026-10-11 晚完成）

- 窗口改为无系统边框（`decorations: false` + `shadow: true`），标题栏画在网页里：拖拽移动、双击最大化、右上角最小化/最大化/关闭三个按钮（关闭 = 缩托盘）。深浅主题都适配。
- **贴靠布局悬停弹层：没做成，已放弃**。原因：官方要求的命中测试（最大化按钮上回 HTMAXBUTTON）已经做了并且验证正确，但系统查的是“光标下那个窗口”——那是 WebView2 的渲染子窗口（属于另一个进程），它只会回“普通区域”；试过盖一层我们自己的隐形小窗（子窗口不支持全透明；顶层窗口全透明时对鼠标又是穿透的，alpha=1 才能命中），结果又撞上“SetWindowPos 报成功但窗口位置不变”的怪现象，继续投入性价比低。
- **替代办法**（系统自带，都能用）：`Win+Z` 直接开贴靠面板、`Win+←/→` 左右贴靠、把窗口拖到屏幕边缘。
- 已验：命中测试全过（最大化=9、按钮/空白=1、顶边=12、圆角=2）、点击能切换最大化、拖拽正常、深浅两套主题外观正常。

## 本轮新增（2026-10-11 晚）

- **掉线通知**：core/notify.rs 纯逻辑（连续异常 3 分钟提醒一次、恢复再报、用户暂停的不报）+ tauri-plugin-notification + 后台巡检线程（每 5 秒）；设置页可开关、可试弹（`app.exe --test-notify` 也能触发）。
- **服务编辑**：编辑弹层（改名/网址/端口/访问保护，密码留空=不换）；guardian.update_service 带端口冲突校验；改端口自动停旧隧道重连。
- **重大修正："进程活着 ≠ 连上了"**。原判定"存活 3 秒=已连接"在服务器卡死（TCP 能连、握手挂住）时会误报"运行中"。现改为看 ssh -v 输出里的 `remote forward success` 行（按本次启动的日志偏移量扫新内容）；ServerAliveInterval 30→15 秒；ssh 参数加 -v。状态词：进程活但未确认 → 显示"连接中"。
- 实测：暂停 Docker 容器 → 约 70 秒后弹"连不上了"通知 → 恢复容器 → 弹"重新发布成功"。env_checks 5 项 + guardian_docker 2 项全过。
- **访问保护页**：每个服务的保护状态一览（绿=已保护、橙=谁都能进/缺密码），当场能改；页面底部提醒"改完密码要重新复制云端配置"。

---

## 前端拆分：「发布隧道」只管发布 / 「访问保护」只管门禁（2026-10-11 晚）

- **分工落地**：「发布隧道」页 = 新建 / 启停 / 日志 / 删除 / 改名称网址云端端口；「访问保护」页（原「访问密码」）= 网页访问密码 / IP 白名单 / 检查云端。导航与页面标题改「访问保护」（文件名 Passwords.tsx 不变），补消歧文案（服务器登录密码 = SSH 用；网页访问密码 = 访问保护用；密码文件 = htpasswd）。
- **新增 `app/src/components/ProtectionModal.tsx`**：访问保护专用弹层（密码开关 + 访问用户名 + 新密码 + IP 白名单）；密码是否开启用 `tunnel.access` 数组判断（不用 `hasPassword`，它是残留哈希的派生值、历史上会误报）；新密码留空 = 保留原密码；保存成功后由访问保护页直接打开该隧道的「云端配置」作为下一步。
- **访问保护页**：行按钮改开 ProtectionModal，删掉每行的独立「云端配置」按钮（独立入口只保留在「发布隧道」页卡片 ⋯ 菜单），保留 ProtectionStatus 行与「检查云端」。
- **编辑隧道弹层**：去掉访问保护部分，只留名称/网址/云端端口；保存时把当前 `access`/`accessUser`/`accessDetail` 原样回传、不传 `accessHash`（密码保持不变），改结构不误动保护。
- **隧道卡片**：去掉内嵌保护状态行与「检查云端」。**新建向导**：保留第 3 步，但「哈希失败可稍后补」改成明确阻断（连不上服务器直接拦住，后端创建时必须有哈希）。
- **文档同步**：docs/使用手册.md（3.2/3.4/3.6/常见问题/安全红线）、DESIGN.md（4.2 导航、4.3 侧栏示意、9.6 界面分工）、PROGRESS.md 本节。
- **验证**：`cd app && npm run build` 通过（tsc + vite，44 modules，无错误）；未运行应用、未连服务器。

---

## 下一步大改：服务/隧道拆分 + 密码配免密（2026-10-11 设计完成，待用户过目）

- 用户要求：把「服务」（登记并监控本机服务：启动路径/参数/工作目录、开机自启、掉线重连看护）和「隧道」（SSH 隧道管理：从已登记服务里选 + 选服务器发布）拆成两个场景；另外服务器连接支持「给一次密码 → 自动配好免密登录」。
- 已拍板：界面两页分开；服务看护范围=启动+进程看护+端口探测；删服务时被隧道引用就拦住报错；密码配免密先做小实验验证。
- **小实验已跑通**（`.setup/keyboot-spike`，russh + ring 加密后端）：首次「生成密钥→密码登录→写公钥→密钥登录」全通；重复跑不重复写；密码错能区分。踩坑：russh 默认的 aws-lc 后端在 Windows 要 NASM 汇编器，换 ring 才行。
- 完整设计写进 **DESIGN.md 第 9、10 节**（v0.4）：两个对象的字段、交界规则、数据模型与 v3→v4 迁移、界面结构、实施顺序、错误分类、安全与代价。
- 实施顺序：① 模型+迁移+后端命令 → ② 本机服务页 → ③ 隧道页改造 → ④ 密码配免密。

---

## v0.4 实施进度（2026-10-11）

### 已完成

- **core 数据模型拆分**（core/src/config.rs）：`LocalService`（名字/本机端口/启动程序+参数+工作目录/看护/自启/备注）+ `Tunnel`（service_id + server_id + 云端端口/网址/访问保护/密钥覆盖/enabled）；`AppConfig.version = 4`。
- **v3→v4 自动迁移**：老配置读进来先备份成 `config.json.v3.bak`，再拆成「本机服务 + 隧道」并写回新格式；同一个本机端口的多条老服务会合成一台本机服务；**隧道沿用老 id**（界面标识稳定）。单测 `v3_config_migrates_without_losing_data` 覆盖。
  - 真实配置已验证：3 个老服务 → 3 台本机服务（pi-web 30141 / karryn viewer 8787 / 靶机演示 18083）+ 3 条隧道（id 不变），备份文件已生成。
- **本机服务运行时**（core/src/localservice.rs，新）：启动（按 .exe/.bat/.ps1/.sh 选启动方式，进程进作业对象防孤儿）、停止（只停我们自己启动的那个进程，握句柄不存在误杀）、看护（退避 2→30 秒 + 抖动，连续失败 5 次停下报信）、端口探测（每 2 秒 TCP 连一次，通了才算「在跑」）、状态词（stopped/starting/running/not_listening/failed）。
- **guardian 重写**：本机服务与隧道两套管理；新增规则——本机端口全局唯一、删服务被隧道引用就拦住报错（`还有 N 条隧道在用它（…），先把这些隧道删掉`）、删服务器被隧道引用也拦住、服务停了隧道照跑但界面标出来。
- **Tauri 命令层**：`get_snapshot`（含 services/tunnels/servers）、`save_service`/`remove_service`/`service_start`/`service_stop`/`set_service_watch`/`set_service_autostart`/`get_service_logs`、`add_tunnel`/`update_tunnel`/`remove_tunnel`/`tunnel_start`/`tunnel_stop`/`tunnel_restart`、`list_local_ports`（现在带进程名和程序路径）、`setup_passwordless`。
- **密码配免密**（core/src/keyboot.rs，新）：russh（ring 加密后端，默认的 aws-lc 在 Windows 要 NASM 不能用）+ 系统 ssh-keygen/ssh；流程=生成密钥 → 密码登录 → 幂等写 authorized_keys → 密钥登录验证；错误分类（密码错 vs 服务器不允许密码登录）。靶机实测通过（`keyboot_passwordless_flow`）。
- **测试**：env_checks 6 项全过（含新的 `local_service_start_stop_and_watch`：启动→端口通→外部杀进程→看护拉起→用户停止不再拉起）；guardian_docker 3 项（含 keyboot）。
- **访问保护可叠加 + 检查云端**（2026-10-11）：隧道的保护从「三选一」改成「要密码」和「只允许指定 IP」可同时开（同时开 = 两个条件都要满足；都不开 = 界面标红）；发布隧道页显示当前设置的保护，新增「检查云端」按钮（SSH 读云端站点配置和密码文件，列出实际生效状态，不一致提示重新贴配置）；配置 `access` 改数组、版本 4→5 自动迁移（备份 `config.json.v4.bak`）；CLI `--access` 可重复并新增 `tunnel check`，方法表 35 条（v0.5 新增 `test_server` 后为 36 条）。

### 进行中 / 待办

- 前端两页改造（本机服务页 + 发布隧道页 + 弹层/向导/日志/密码页）：已交给分身 w5 做，做完由我验收（tsc 零错误 + 截图 + 实机操作）。
- 服务器页加「用密码登录并配好免密」入口（后端 `setup_passwordless` 已就绪）。
- README 更新（讲清「本机服务」和「发布隧道」两个概念）。

### v0.4 完成与验收（2026-10-11 晚）

前端两页改造由分身 w5 完成后，我逐项验收（用 CDP 驱动真实窗口，不注入鼠标、不打扰前台）：

- ✅ `tsc --noEmit` 零错误；5 个页面 + 弹层全部渲染正常（截图：`.setup/v04-*.png`）
- ✅ 真实数据：迁移后的 3 台本机服务 / 3 条隧道 / 2 台服务器全部正确显示
- ✅ 添加本机服务：端口列表点一下自动填好（名字/端口/程序路径），保存成功
- ✅ 发布新隧道向导三步走通，**端到端验证**：容器里 `curl 127.0.0.1:13000` → 200（直达本机 8188）
- ✅ 删除拦截：还有隧道在用时报「⚠ 还有 1 条隧道在用它（「…」），先把这些隧道删掉」，卡片不被删
- ✅ 看护/开机自启开关写进配置并回读正确
- ✅ 用密码配免密（界面走通）：靶机生成密钥 → 写入服务器 → 密钥登录验证 → 服务器 keyPath 自动指向新密钥 → 隧道用新密钥重启后照常连通（容器访问 19103 → 200）
- ✅ 中途一次误点把 pi-web 的发布启动了几秒：远端 13041 被旧脚本占着 → 应用日志记录 `remote port forwarding failed` + 清理跑了一次但「找不到持有进程」没杀任何东西 → pi-web 全程可达（307）。**清理只杀该杀的，这条红线在真实场景又验证了一次**。

验收中我自己修掉的三个问题：

1. **只监控的服务状态永远显示"没启动"**（即使端口其实是通的）→ localservice 里对「没配启动方式」的服务改为持续探测端口：通=在跑、不通=没启动；隧道卡片上的「本机服务没在跑」黄条因此才准确（新增单测 `monitor_only_service_reports_port_state`）。
2. 只监控的服务不该显示「启动/停止」按钮（那是用户自己开的程序）→ 前端隐藏按钮 + 后端 `stop_service` 返回人话错误「这台服务没配启动方式，是你自己开的程序，我不会去动它」。
3. 服务器页补上「用密码登录一次，帮我配好免密」入口（后端 `setup_passwordless` 已就绪）。

测试现状：env_checks 7 项全过、guardian_docker 3 项（含 keyboot）、tsc 零错误。

验收工具（新）：`tools/cdp.mjs`（eval / shot / call）——用 CDP 驱动运行中的应用；`tools/capture/src/bin/tap.rs`（注入点击，注意会点到前台窗口，前台有游戏时别用）。

### 真实接管演练（2026-10-11 晚）

把一条真实隧道从旧脚本接管到「上线助手」，全程没有中断本机服务：

1. 先确认旧脚本管着哪条隧道（脚本会把自己的 ssh 进程号写在临时状态文件里），只停那条 ssh——**本机服务是脚本的子进程，杀脚本进程不会带走它**，所以服务一直没断（端口探测全程在听）。
2. 停掉脚本的重连循环（注意：Git Bash 的进程号和系统进程号不是一回事，要用系统号停）。
3. 应用里点「开始发布」→ 隧道日志出现 `remote forward success for: listen 127.0.0.1:<远端端口>`，界面变「正在发布」。
4. 端到端验证：服务器上 `curl 127.0.0.1:<远端端口>` 拿到业务响应；从公网访问网址打开的是业务页面（登录保护正常拦截）；远端端口只有一条监听（没有旧脚本残留）；观察 20 秒无抢占。

结论：接管流程可用，清理与看护都按设计工作。旧脚本今后不要再跑（否则会和应用的隧道抢同一个远端端口）。

### 看护/自启配置 + 发现并修掉一个重复启动的 bug（2026-10-11 深夜）

给两台本机服务登记了启动方式，打开看护与开机自启（两台都跑起来后：应用启动 → 自动拉起服务 → 自动发布带 enabled 的隧道）：

| 服务 | 启动方式 | 说明 |
|---|---|---|
| pi-web | `pi-web.cmd --hostname 127.0.0.1 --port 30141 --no-open` | 正常模式 |
| karryn viewer | `python tools/viewer_serve.py --no-open --port 8787 --secure-cookie --dev` | **dev 模式**（改前端/数据自动刷新；改服务端文件退出码 75，由看护接手重启） |

真实场景里发现的问题：应用启动时会给「开了自启且有启动方式」的服务直接拉起进程，**没有先看端口**——服务其实已经在跑（用户自己开的）时，会多起一个进程去抢同一个端口。修法：拉起前先探测端口，已经在听就认定「它已经在跑」，不重复启动并写一行日志。单测 7 项全过。

另外把应用自己的开机自启指向了正式编译版（`target/release/app.exe`），不再指向开发版（开发版依赖本地前端 dev server，重启电脑后打不开界面）。

### nginx 层访问密码：真实应用一次（2026-10-11）

给一条隧道加「第二道门」（nginx basic auth）的完整流程走通了：

1. 应用里「访问密码」页设置密码 → 只存 bcrypt 哈希（`$2y$12$…`，本机算）；点「云端配置」拿到片段（含 htpasswd 内容 + 目标路径，路径按服务器的 `vhostDir` 解析）。
2. 服务器的站点配置是 root 的，普通账号改不了、sudo 要密码——所以让用户在有终端的 SSH 会话里跑一次准备好的脚本（脚本里做了：备份 → 写 htpasswd → 插 auth_basic → `nginx -t` → reload）。
3. 一个容易漏的坑：`auth_basic` 放在 server 层会连 `/.well-known/` 一起保护，**证书自动续期会失败**——脚本里给那个 location 加了 `auth_basic off`。
4. 验证：公网不带密码 401 + `WWW-Authenticate`（浏览器弹框）；密码错仍 401；`/.well-known/` 不弹（豁免生效）；其他站点配置零改动。

另外：应用自己不会自动改服务器 nginx（设计如此），这一步始终是「生成片段 + 人工应用」。

## 自动读取启动方式 + 敏感拦截 + 停止确认（2026-10-11）

- **冻结接口落地**：Tauri `inspect_process_launch_info(port, expectedPid?)`（`core::proc_detail::LaunchInfo`）、`preview_launch_command(exe, args)`；`service_stop(id, killForeign?, expectedPid?)` 返回 `{kind: stopped|needsConfirm|foreignStopped, pid?, exe?}`。接口名/字段名未改。
- **前端（app/）**：点监听端口行先照旧填端口/程序/名字，再自动读取启动方式；读不可靠（`pidMatched=false` 或 `multipleOwners`/`processGone`/`portOwnerChanged`）就不覆盖任何字段，只在警告区说明；`sensitiveArgs` 红字 + 勾选框，不勾不能保存；自动填的字段带「自动读取 · 未验证」，一编辑就消失；工作目录 hint 改成「读到的是现在的工作目录」；启动参数改两行 textarea；参数下方显示只读的「实际会执行的命令行」预览；已登记端口标「已登记：名字」，点击跳到那台服务编辑并自动补全；停止外部进程前弹人话确认框（程序名 + PID），确认后才 `killForeign=true`。
- **CLI**：`service stop` 默认只停应用自己启动的；`needsConfirm` 时退出码 1 并提示 `--force`（`--force` 传 `killForeign=true`、省略 `expectedPid`）；`service restart` 遇 `needsConfirm` 提示先手动停。
- **ctl.rs**：方法表更新 `service_stop` 参数/返回，新增 `inspect_process_launch_info`、`preview_launch_command`（当时共 34 条；后续 v0.5 新增 `test_server`，现为 36 条）；`lib.rs` 注册新命令（inspect 走 async + spawn_blocking）。
- **文档**：AGENTS.md（方法表 + 输出样例 + 自动读取纪律）、使用手册.md（字段文案与交互说明）、DESIGN.md §11（实现记录与已知边界：环境变量不捕获、workdir=当前目录、参数近似还原、32/64 位与权限边界）、skills/shangxian/SKILL.md（停止语义）。
- **验证（含审查修复后复验）**：`cd app && npm run build` 通过；`cargo check --workspace --all-targets` 通过；core 单测 25 项 + `env_checks` 7 项 + 真机集成 `proc_features` 7 项 + `stop_foreign` 10 项全过（49 passed / 0 failed / 6 ignored），测试后无孤儿进程。
- **独立审查修复**：审查提出 1 P1 + 4 P2 已修复并复验 PASS ——（1）停止时先停自家进程整棵树再轮询端口，包装脚本（.bat/.ps1）起的孙进程监听不再被误判成外部、不再弹假确认框；（2）只监控服务一律拒绝停止（无论 --force 与否），CLI 不再提示必然失败的 --force；（3）编辑模式点端口取消后启动程序/参数/工作目录三个字段原样保留；（4）参数因换行/超长被丢弃时在界面上展示只读的原始命令行；另有告警条件与文案对齐、service_stop 改异步等小修。

## 本地服务保活 + 退出停全部（2026-10-11，已完成）

应用退出/重启/崩溃不再带走本地服务，下次启动按端口认领；SSH 隧道行为不变（跟应用走，应用一退即断）。

- **core（已落地）**：`Guardian::stop_all_for_exit() -> (usize, usize)`（已停止 / 没能停）：先停应用自己本次启动的进程整棵树，再对仍在监听的认领进程按程序路径核对归属，核对通过才结束；核对不过的（如配置是包装脚本、实际监听者是子进程）不硬杀、计入没能停。本地服务改用保活作业对象（不设 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）；首次 `poll` 按端口探测认领（**不做归属核对**），认领后 `user_stopped=false`，看护（watch）对认领进程照常拉起。`ssh.exe` 仍是 kill-on-close 作业。
- **app**：托盘新增「退出并停止全部本地服务」（id `quit_stop_services`）：`guardian.lock().stop_all_for_exit()` 后先弹结果通知（如「已停止 N 个本地服务；M 个没能停（可能是脚本启动的服务，需要手动处理）」；通知发不出去则写应用日志 `logs/app.log`），再 `app.exit(0)`；普通「退出」保持只退应用、不杀服务。编辑运行中的服务、且启动方式（launchExe/launchArgs/launchWorkdir）有变化时，卡片提示「启动方式已改；正在跑的程序没有动，改动会在下次重启服务时生效」（点「启动」后清除）；认领来的进程停止时先弹确认（复用 `needsConfirm` 流程）。
- **CLI**：检查无退出应用命令（只有 `app start` / `app status`），无需改语义；停止认领进程与外部进程同路径（`needsConfirm` → `--force`）。
- **文档**：使用手册新增「退出和重启应用时，本地服务会继续跑」+ 托盘菜单三行；DESIGN.md §11.4（认领不做归属核对、退出停全部语义、包装脚本/首轮认领/只停监听者三条边界）；AGENTS.md 铁律 5 / service stop / 离线行为 / 已知坑 11；SKILL.md 铁律 5、8。
- **验证**：`cd app && npm run build` 通过；`cargo check -p app -p shangxian-cli` 通过，`cargo check --workspace --all-targets` 通过。core 测试 81 passed / 0 failed / 8 ignored（lib 49、env_checks 9、keep_alive 6、proc_features 7、stop_foreign 10；8 项 ignored 均按设计跳过：Docker 靶机 3、真机探针 1、真机对照 1、辅助进程在各测试二进制中共 3），测试后无孤儿进程。

## v0.5 全景修复 + 文档同步（2026-10-12）

52 条审查发现全部修完，行为定稿。详细梳理见 DESIGN.md §11.5；文档（README / DESIGN / PROGRESS / docs/使用手册.md / docs/AGENTS.md / skills/shangxian/SKILL.md）以这批行为为准重排：

- **密码**：访问密码改**本机 bcrypt**（`$2y$12$…`），服务器不用装 openssl；明文不进命令行、不落盘。
- **站点目录**：服务器 `vhostDir` → `SHANGXIAN_HTPASSWD_DIR` → 默认 `/xp/panel/vhost`；配置 `<目录>/nginx/<域名>.conf`、密码文件 `<目录>/<域名>.htpasswd`。
- **配置读坏**：留底 `config.json.bad`、界面红条、读坏期间禁止自动保存；不再静默清空也不拿空配置覆盖。
- **隧道重建**：改服务器地址/端口/账号/密钥或本机端口，跑着的隧道自动按新参数重建；失败原因（认证、解析、端口占用等）写进 `reason` 显示在卡片上。
- **看护与自启**：看护/开机自启必须先填启动程序；自启先认领已在跑的端口（约 13 秒宽限）；假死（进程在但端口不通）开看护自动重启、没开只报警。
- **日志**：按隧道/服务 id 命名（改名不换文件），隧道日志 >5MB 轮转保留 2 份；旧命名日志不再被界面/CLI 读取。
- **CLI**：`--access` 拼错报错；回显最终保护状态；破坏性命令（tunnel stop/remove、service/server remove）要确认（交互 y/N，非交互 `--yes`）；JSON 统一 `{"ok":true,"result":...}`；退出码 0/1/2/3；`logs --kind` 只认 tunnel/service；输入密码不回显。
- **应用**：托盘「退出（会停止发布）」带确认；关窗首次提示缩托盘；通知「发布掉线/恢复：名字」；托盘 tooltip「X 条发布中 · Y 条掉线」；向导成功屏「还差一步：贴云端配置」+ 直达按钮；无保护发布要勾选；保护绿色只在「检查云端」通过后；服务器页「测试连接」+「站点目录」；空页三步引导；ctl 新增 `test_server`（共 36 个方法）。

> 文档阶段验证：只改文档，不跑应用、不做 git 操作；所有行为逐条对照现有代码（config.rs / nginx.rs / cleanup.rs / guardian.rs / supervisor.rs / localservice.rs / cli/main.rs / ctl.rs / 前端）。

## v0.6 可靠性 / 生命周期改造 + 文档同步（2026-10-12）

本轮落地约 60 项改造（版本号 `0.6.0`，即 `cli 0.6.0`；设计底稿 `.setup/design-v2/D0-arbitration.md` ~ `D5-lifecycle.md`，D0 裁决优先，行为以代码为准。架构与数据模型定稿见 **DESIGN.md §12**，Agent 文档见 **docs/AGENTS.md（本版对应 ctl 61 条方法 / 配置 v6）**，助手技能见 **skills/shangxian/SKILL.md**（并同步到本机 `C:/Users/cgt/.pi/agent/skills/shangxian/SKILL.md`）。

### 本轮改造要点（按模块）

- **配置 v6**：`config.json` 新增 `settings`（`refreshIntervalMs` 500..=10000、`quietHours`、`checkUpdateOnStart`）与隧道 `preset`（web/ws/upload）、服务 `probeKind`（tcp/http）；`normalize_config` 读时归一化（越界夹回、非法值换默认、发 `configNormalized` 事件）；版本高于程序「降级拦截」只读不写、不产生 `.bad`。
- **运行状态与事件**：新增 `state.json` v1（当日重连、失败记忆、`protectionCheck`、墓碑、环境缓存；去抖落盘 + 退出 flush）与 `events.jsonl` v1（结构化事件、10 秒去重、每秒 ≤10 条、2MB×2 轮转）。
- **原因码与探测**：`core/src/reason.rs` 42 个原因码（`reasonCode` 写进快照/事件）；`core/src/probe.rs` 每服务独立探测线程（TCP 100ms / HTTP 500ms，连续 3 次失败才判 down）；`core/src/wake.rs` 睡眠唤醒 / 网络恢复 / 时钟跳变检测。
- **体检与云端核对**：`core/src/doctor.rs` 九步体检（quick/deep，单步 20s / 整次 60s，报告落 `logs/doctor-last.json`）；`core/src/cloudcheck.rs` 云端 V2 只读核对（访问保护 + HTTPS/证书 + 端口回环 + 环境识别 + 访问审计 + 公网 IP + 漂移判定）。
- **删除撤销 / 备份 / 诊断包**：删除（隧道/服务/服务器）返回撤销令牌，`state.json` 墓碑 10 分钟 / 最多 20 条；配置导出（默认脱敏）与导入（merge/replace、dry-run、原子写 + 自动备份）；`cli diag` 生成脱敏诊断包（不含哈希/密钥/token）。
- **CLI**：新增 `stats` / `doctor` / `diag` / `undo` / `config export|import` / `app stop-all|update-check` / `tunnel forget-key`；`logs` 支持 `--source all|tunnel|service|app` + `--archive 0|1|2` + `--format lines|json`；`tunnel add/edit --preset`；退出码 3 扩展到「所有需要应用但应用没在跑」的命令；`doctor --strict` 的 1 是「检查没过」不是命令错误。
- **安全**：隧道 SSH `StrictHostKeyChecking=accept-new`（TOFU，指纹变更拒连，`forget-key` 人工重信任）；访问密码继续本机 bcrypt（`$2y$12$…`）；`basic auth 必须配 HTTPS、只有 80 端口不算发布完成`；`limit_req` / fail2ban / 全局 nginx.conf 一律不碰（只出提示与强警告文案）。
- **生命周期**：崩溃自恢复（`RegisterApplicationRestart` + 10 分钟窗口第 3 次暂停 + 可关）；延迟建窗（`--hidden`/`--recovered` 只进托盘，关窗销毁窗口）；单实例升级为跨会话全局互斥量 `Global\Shangxian.App.v1`（+`app.lock` 回落）。
- **更新检查**：`check_update` / `app update-check`，GitHub Releases 数据源，启动后约 30 秒静默一次（≥6h 限频、`checkUpdateOnStart` 可关），只提示不自动下载/安装。

### 测试口径（本轮定稿）

- `cargo test -p shangxian-core`：**308 项通过**（lib 单测）。
- 集成测试：**43 项**（`env_checks` / `guardian_docker` / `keep_alive` / `proc_features` / `proc_probe` / `stop_foreign` 等；部分需靶机的按设计 `#[ignore]`）。
- `cargo test -p shangxian-cli`：**17 项通过**。
- `app` 前端：`npx tsc --noEmit` **0 错误**（`npm run build` 通过）。
- 说明：以上为本轮验收时的口径；本次文档同步（AGENTS.md / SKILL / DESIGN / PROGRESS）只改文档、不跑应用、不跑 git，数字沿用本轮测试记录。

### 文档同步记录（本次）

- `docs/AGENTS.md`：方法表补齐到实现里的 61 条；新增 `stats`/`doctor`/`diag`/`undo`/`config export|import`/`app stop-all|update-check`/`tunnel forget-key`/`--preset` 用法；铁律新增「basic auth 必须配 HTTPS」「云端配置由人粘贴、不装软件、不动全局 nginx.conf」「撤销窗口」「体检/诊断包只读」；配方 1/3/5 补验收（https 打开一次、`cli doctor --deep`、`tunnel check`）；配置章节升级为 v6 + `state.json` + `events.jsonl` + 原因码；附录换成 `cli guide` 原文。
- `skills/shangxian/SKILL.md`：同步铁律、命令表、验收与排查配方，保持自包含；改完原样拷贝到 `C:/Users/cgt/.pi/agent/skills/shangxian/SKILL.md`，`diff` 验证一致。
- `DESIGN.md`：HEADER 增加 v0.6 变更；修正 SQLite 等过时表述；新增 **§12 架构与数据模型**（模块清单、数据文件、安全模型、生命周期、明确不做）。
- `PROGRESS.md`：本节。

## 界面合并：「访问保护」并入「发布隧道」（2026-10-12）

按用户要求两页不再重复，拍板合并：删掉独立「访问保护」页，门禁跟着隧道卡片走。

- **导航**：本机服务 / 发布隧道 / 云端服务器 / 设置（4 项）。
- **卡片**：删掉原来两份重复的显示（保护徽标 + 云端检查条），改由 `ProtectionStatus` 一处承担：保护小牌 + 「检查云端」 + 漂移条 + HTTPS 提醒；小牌可点，直接开 `ProtectionModal` 改保护。
- **列表工具条**：新增「没设保护」「待核对」两个筛选（带条数），替代旧保护页顶部的「一览」卡片。
- **⋯ 菜单**：新增「访问记录」，点开弹窗查看（新组件 `AuditModal`；2026-10-12 晚由卡片内联小框改成弹窗）；读取逻辑从旧保护页搬来，行为不变。
- **保存流程不变**：`ProtectionModal` 保存成功 → 自动打开该隧道的「云端配置」。
- **发布向导第 3 步 / 克隆弹层保留**：新建时设一次；相关文案（向导成功屏、编辑隧道弹层提示）改指向「卡片上的保护小牌」。
- **文件**：删 `pages/Passwords.tsx`、`components/card/ProtectionBadge.tsx`、`components/card/CloudDriftBar.tsx`；新增 `components/AuditModal.tsx`；改 `App` / `Sidebar` / `Tunnels` / `TunnelCard` / `CardMenu` / `ProtectionStatus` / `ListToolbar` / `listPrefs` / `selectors`。
- **验证**：`npx tsc --noEmit` 0 错误；`npm run build` 通过。
- **文档**：DESIGN.md §4.2 / §9.6、docs/使用手册.md（3.2 / 3.4 / 3.7 弹层表 / 排查表）、README.md 文件树同步。

---

## 文档改名与完善：AI-AGENT.md → docs/AGENTS.md（2026-10-13）

给 AI 的说明书改名并重写开头，目标是「完全不懂的 agent 一读就懂用途、知道怎么用、缺信息先问」。

- **改名**：`docs/AI-AGENT.md` → `docs/AGENTS.md`（`git mv`）；全文、README、使用手册、release-notes 里的引用同步改指新名字。
- **开头重写**：标题下补「这是什么 / 解决什么问题 / 什么时候用」+ 建议阅读顺序（铁律 → 配方 → §4 参考）；版本说明（方法数、配置 v6、日期）挪到文末「文档版本」。
- **新增「第一步：先找到 cli.exe」**：三种安装形态（安装版 / 便携版 / 源码）的查找脚本；找不到就停下、问用户要路径；点明安装目录同时带 `AGENTS.md` 和 `SKILL.md`，以较新者为准。
- **铁律**：新增铁律 0「缺信息先问用户」（参数只来自用户或命令输出；示例值全是占位、禁止照抄自编；缺域名 / 云端端口 / 服务器地址账号 / 登录密码 / 访问用户名密码 / 本机端口 / 启动命令 / 要动哪条隧道任一项时，先停下、一次问清）；铁律 1 的「pi-web」改通用表述（本仓库环境举例）；铁律 9 补「`--yes` 只是跳过 y/N，不等于用户同意」。
- **命令参考**：§4.4 新增 `cli server test <服务器id>` 小节（真连 SSH 最长 15 秒；成功看 `result.message`；失败人话；应用没跑退出码 3；底层 `cli call test_server` 仍可用），`setup-key` 补「先 test 再配免密」；§4.3 `tunnel add` 参数表补 `--url`（公网发布必填、只填纯域名；为空会生成「你的域名」占位、后续核对无意义）、`--access-user`（不填默认 `shangxian`，应显式问用户并传参）、`--remote-port`（来源是用户云端规划；同机同端口只给一条隧道；避开 80 / 443；不确定先问）。
- **配方**：配方 1 重排为 ports 找端口 / PID → `inspect_process_launch_info` 读启动方式（有警告就停手问用户；拿不到只登记端口）→ servers / server add → server test → setup-key → service add → tunnel add → nginx 片段人工粘贴 → https 验收 → 核对体检（交叉引用 §5.10）；配方 2 / 3 与 §9 开头补「占位值全是示例、值来自用户、禁止照抄」。
- **引用同步**：README.md（正文链接与目录树改 AGENTS.md，加一句「安装好后 `cli.exe` 旁边带 AGENTS.md 与 SKILL.md」）；docs/使用手册.md（第九节命令行清单加 `cli server test` + 配免密前先 test；安装目录带两份给 AI 的文档；结尾引用改 AGENTS.md）；.setup/release-notes.md（链接改 AGENTS.md，安装体验小节加「安装目录附带 AGENTS.md 与 SKILL.md」）。
- **本轮另线同步**：`skills/shangxian/SKILL.md` 的内外链接改指 `docs/AGENTS.md`（并把「与安装目录不一致时以较新者为准」写进前言）；`app/src-tauri/tauri.conf.json` 的 `resources` 把 `docs/AGENTS.md` 与 `skills/shangxian/SKILL.md` 随安装包装到程序目录（随同批落地；便携包也已同步携带：build-release.sh 第④步把两份文档拷进便携包、与 exe 同层）。
- **CLI 与打包**：`cli server test <服务器id>` 子命令落地（`cli server --help` 的说明补「测试连接」；`cli guide` 三处更新：常用命令 / 离线退出码 3 清单 / 底层兜底写法；新增单测，`cargo test -p shangxian-cli` 22 项全过）。安装包两条线都携带 `AGENTS.md` 与 `SKILL.md`（NSIS 经 `resources` 落 `$INSTDIR`；便携 zip 由 `build-release.sh` 第④步拷入，均与 exe 同层）；随后重建 cli release / sidecar / setup.exe / 便携 zip / SHA256SUMS，并用 7z 解包 + md5 复核包内文档与源文件一致。
- **方法数更正（61→60）**：早前「界面合并与文案规范」（提交 4cb0a3e）移除了 `tunnel_restart`，但 `AGENTS.md` / `SKILL.md` / `DESIGN.md` 里的「61 条方法」未同步；本次统一更正为 **60 条**（PROGRESS 历史条目保持原样）。
- **附录同步**：AGENTS.md 附录里的 `cli guide` 原文已用新版实际输出整体替换（含新增的 `server test` 行与「完整文档在哪」小节）。
- **验证**：文档事实逐条对源码核对；CLI 经构建、单测（22 项）与退出码实测（1 / 2 / 3）；安装包与便携包经解包与 md5 复核；全程不跑应用、不做 git 操作；`grep -rn "AI-AGENT" README.md PROGRESS.md docs/ .setup/release-notes.md` 里只剩本节和 AGENTS.md「文档版本」两处对改名的历史记录（不再引用旧文件名作为文档地址），全部文档也没有把不存在的子命令（例如隧道级 restart）当成可用命令；关键事实逐条对着 `cli/src/main.rs`（`server test` 子命令与 15 秒超时）、`app/src-tauri/src/ctl.rs`（`test_server` 方法）、`core/src/nginx.rs`（`--access-user` 默认 `shangxian`、`--url` 留空用「你的域名」占位）、`app/src-tauri/src/lib.rs`（`run_server_test` 返回「连接成功，用时 X 秒」）核对。

---

## 修复：从托盘唤起窗口越开越大（2026-10-13）

- **现象**：点右上角关闭（窗口销毁、程序留在托盘）后再从托盘唤起，窗口一次比一次大；实测 `window-state.json` 已累积到 2486×1336（默认 1040×700，显示器缩放 125%）。
- **根因（两层）**：
  1. 存盘用的是物理像素（`inner_size` / `outer_position`），恢复时却走 builder 的 `inner_size` / `position`（按逻辑像素解释）。缩放 125% 的屏幕上每次「关闭 → 唤起」尺寸 ×1.25，位置同步漂移。
  2. 曾改成「全程物理像素 + `set_size(PhysicalSize)` 恢复」，实测宽度稳定但**高度每轮 +37px**：tao 对「无边框 + 阴影」窗口的 `set_size` 会把隐藏边框偏移算重，且窗口刚建时这个偏移量还不稳定（实测 875 → 912 → 949 → 986 → … 每轮 +37）。
- **最终修复**（`app/src-tauri/src/mainwindow.rs`）：
  - 大小：**存逻辑像素**（`inner_size / scale`，和界面设计值同口径），恢复时直接当建窗参数 `builder.inner_size(...)`——这条通道实测不漂移，完全不碰 `set_size`。
  - 位置：**存物理像素**，建窗后显示前用 `set_position(PhysicalPosition)` 写回（位置没有尺寸换算问题，实测稳定）。
  - `window-state.json` 升到 **version 2**（多存 `scale` 字段，位置校验时把逻辑大小换算回物理）；v0/v1 旧文件单位混用、数值被放大污染，一律忽略、回默认大小并居中。
  - 逻辑尺寸超过 10000 视为坏文件，回默认。
- **验证**：`cargo check/build --release -p app` 通过；应用换新版后自动跑「托盘点击 → 关闭」5 轮，`window-state.json` 每轮完全一致（`version:2, scale:1.25, width:1040, height:700, x:630, y:252`），不再有任何递增；旧坏数据（v1、1300×1097）被自动弃用、窗口回默认大小。
- **附带发现（未修）**：应用运行中再次双击图标（第二实例）只弹「已在另一个 Windows 会话中运行」提示框——实际是同会话，文案不对，也不会把已有窗口叫出来。根因是 `singleton.rs` 的全局互斥量拦截发生在单实例插件之前，且未区分同会话/跨会话。
- **文件**：`app/src-tauri/src/mainwindow.rs`（同批未提交的 `lib.rs` 托盘存活的改动是本轮之前的工作）。

---

## 修复：双击图标不再弹错提示，直接打开窗口（2026-10-13）

- **现象**：应用运行中再次双击图标（或再启动一份），弹「它已在另一个 Windows 会话中运行」提示——实际是同一个会话；而且不会把已有窗口叫出来。
- **根因**：自己写的全局单实例检查（`singleton::acquire`）放在 Tauri Builder 之前，抢在 `tauri-plugin-single-instance` 前面把第二实例拦下；全局互斥量对「同一会话」的重复启动也会报「已存在」，被一律当成「另一个会话」。
- **修复**（`app/src-tauri/src/lib.rs`）：单实例检查从进程最前面挪到应用 `setup()` 开头。插件（最先注册、最先执行）会先处理「同一会话的第二实例」：把命令行转给老实例（唤起主窗口）、新实例自己退出；只有跨会话的重复启动才会走到我们的检查、弹对应提示。锁凭据改为 `app.manage` 持有到进程结束。
- **验证**（自动脚本模拟）：
  - 运行中启动第二实例（无参数）：主窗口被唤起 ✓、无提示框 ✓、第二实例退出码 0 ✓；
  - 第二实例带 `--hidden`：不唤起窗口 ✓、无提示框 ✓、自行退出 ✓；
  - 第一实例正常启动：窗口正常显示 ✓、无提示框 ✓、隧道正常恢复 ✓。
- **文档**：DESIGN.md 生命周期一节与 docs/AGENTS.md 铁律 29 同步更新（同会话唤起、跨会话才提示）。
- **文件**：`app/src-tauri/src/lib.rs`、`app/src-tauri/src/singleton.rs`（注释）、`DESIGN.md`、`docs/AGENTS.md`。

---

## 文档分工：仓库放开发指南，发布包带使用指南（2026-10-15）

- **目标**：仓库里的指南讲「怎么开发这个项目」；发布包里的指南讲「怎么用这个软件」。
- **改动**：
  - 新增仓库根目录 `AGENTS.md`（开发指南）：环境准备、目录速览、编译与运行、测试、打包发布、约定、常见坑。
  - `docs/使用手册.md` 改名为 `docs/使用指南.md`（标题同步改），阅读对象不变（完全不懂技术的用户）。
  - 发布包文档从两份变三份：`AGENTS.md` + `SKILL.md`（给 AI 助手）+ `使用指南.md`（给人）。安装包走 `app/src-tauri/tauri.conf.json` 的 `bundle.resources`，便携包走 `build-release.sh` 第 ④ 步的 `cp`。
  - `packaging/说明.txt` 增加「使用指南（给人看）」一节；`README.md` 增加开发指南入口；`cli` 帮助里的「完整文档在哪」一节（`cli/src/main.rs`）与 `docs/AGENTS.md`、`skills/shangxian/SKILL.md` 同步成三份。
  - 顺带修 v0.6.1 发布说明里被改名带坏的文档链接：改指 `v0.6.1` 标签里的文件，永久有效。
- **验证**（写开发指南时逐条核对，可离线实跑的当场跑过）：`cargo test -p shangxian-core` 359 通过 / 0 失败 / 8 跳过；`cargo test -p shangxian-cli` 22 通过；`cargo test -p shangxian-core --test env_checks` 10 通过；`bash -n build-release.sh` 语法 OK；`node -p` 读版本号 0.6.1。
- **打包验证**：`bash build-release.sh` 成功；`7z l` 确认安装包里 `AGENTS.md` / `SKILL.md` / `使用指南.md` 与 app.exe、cli.exe 同层；便携包根层同样三份（Python zipfile 读回，中文文件名带 UTF-8 标志）；`sha256sum -c SHA256SUMS` 两个产物 OK。
- **文件**：`AGENTS.md`（新）、`docs/使用指南.md`（改名）、`docs/AGENTS.md`、`README.md`、`skills/shangxian/SKILL.md`、`packaging/说明.txt`、`build-release.sh`、`app/src-tauri/tauri.conf.json`、`cli/src/main.rs`、`PROGRESS.md`。

## 修复：错误归类抢档 + 云端残留清理文案（2026-10-18）

真机症状：重启电脑后两条隧道都起不来，界面提示「密钥文件不可用」，手机访问 `piweb.iranol1.xyz` 显示「请重试」，20 次失败后 `retryStopped`。

根因（三条，均已实测确认）：

1. **服务器侧陈旧会话占着端口**：客户端重启后，服务器上的旧 sshd 会话进程不会自己退出（实测存活 2 天 12 小时、4 小时 57 分各一个），继续占着 13041 / 18787 → 新连接一律 `remote port forwarding failed`，公网访问打到死通道，所以手机看到「请重试」。
   清掉办法（服务器上，非 root 也能用）：`ps -eo pid,user,etime,args | grep 'sshd: <账号>'`，把 `etime` 明显偏长的那几个 `kill` 掉。注意该环境下 `lsof` / `fuser` / `ss -ltnp` 都看不到持有者，`/proc/<pid>/fd` 也是 `Permission denied`。
   **长期解法**（服务器侧，可根治）：`sshd_config` 加 `ClientAliveInterval 30` + `ClientAliveCountMax 3`，死会话 90 秒内自动回收。
2. **归类抢档 bug**（已修 `core/src/reason.rs`）：`has("no such file") || has("identity file")` 排在 `has("remote port forwarding failed")` 之前，而隧道 ssh 常带 `-v`，输出里必然有 `get_agent_identities: ... No such file or directory` 和 `identity file ... type -1` → 「云端端口被占」**永远**被误判成 `KeyUnusable`，正确的 `RemotePortBusy` 就在下一行、永远命中不到（把人往「去修密钥」的错方向引）。
   修法：端口失败的判定提到密钥判定之前；密钥判定收窄成 `no such identity` / `not accessible` / `invalid format` / `error in libcrypto` / `bad permissions` / `unprotected private key`。`RemotePortBusy` 文案补上「常见于上次连接的残留」，`CleanupFail` 文案与修法改成能照着做的。
3. **云端清理看不到持有者**：`core/src/cleanup.rs` 按 inode 扫 `/proc/<pid>/fd` 找端口持有者，陈旧 sshd 会话的 fd 目录读不到 → 永远 `NO_OWNER` → `cleanupFail`。该环境下非 root 确实定位不到，故**不改脚本**（红线：清理远端只按端口找持有者，绝不按用户名全杀），只改文案让人知道下一步做什么。

**验证**：`cargo test -p shangxian-core` = 369 passed / 0 failed / 9 ignored；新增真机形态用例（带 `-v` 样板行 + 端口失败的尾部必须归 `RemotePortBusy`；只有 agent 样板行时不许归 `KeyUnusable`；真密钥出错仍要认出）。

**恢复线上服务**：`cli.exe tunnel stop <id> --yes` 再 `tunnel start <id>`（本次两条隧道都已恢复，服务器侧 `13041 → 200 OK`、`18787 → 302`）。

## 客户端兜底：关机前断开隧道 + 环境类失败不再停手（2026-10-18）

服务器侧根治（`ClientAliveInterval`）要用户去面板配；客户端这两条已实现：

1. **关机/注销前先断开隧道**（新模块 `app/src-tauri/src/shutdown.rs`）
   - 为什么得自己建窗：tao 明确不处理 `WM_QUERYENDSESSION`（源码注释写着等 Tauri 出对应机制），只在 `WM_ENDSESSION` 里直接 `process::exit(0)`——走到那里已经没机会关连接了。
   - 做法：建一个**不可见的顶层窗口**（message-only 窗口收不到广播消息，所以不能用），接 `WM_QUERYENDSESSION` → 调 `Guardian::stop_tunnels_for_shutdown()`（只停隧道、不动 `enabled`、不碰本机服务）→ 返回 TRUE 放行关机。趁网络还在把连接关干净，服务器立刻回收远端端口。
   - 取消兜底：3 秒后看 `GetSystemMetrics(SM_SHUTTINGDOWN)`，不在关机就按配置把隧道拉回来（`Guardian::revive_enabled_tunnels()`）——关机被别的程序取消时，用户不该发现隧道少了。
   - 新增 windows-sys 特性 `Win32_System_LibraryLoader`（`GetModuleHandleW`）。
2. **环境类失败不再计入停手上限**（`core/src/supervisor.rs`）
   - `RemotePortBusy` / `NetTimeout` / `ConnReset` 不算「配置写错」，不计入 `MAX_ATTEMPTS_BEFORE_STOP`；碰到就继续按 30 秒退避重试。真机撞过：重启后服务器上还挂着旧会话，8.5 分钟就停手、要用户手工点「暂停→开始发布」。
   - 同时把之前攒的次数清零，免得「环境问题攒够 20 次 + 后来真写错一次」直接被判停手。

**验证**：`cargo test -p shangxian-core` = 371 passed / 0 failed / 9 ignored（新增 2 个用例：①环境类/配置类的分类判定；②真起一个立刻退出的进程 + 日志写「端口绑不上」，跑满 40 轮仍不停手且原因码是 `RemotePortBusy`）；`cargo build -p app` 通过。

**踩坑**：被超时杀掉的上一次测试会在 18091 留一个 python `http.server`，让 `env_checks::local_service_start_stop_and_watch` 认领到它、报「应该有进程号」——重跑前先清掉那个孤儿进程。

**换版与验收（19:08）**：`cargo build --release -p app` 3 分 55 秒通过（只重编 exe，不走打包脚本）→ 用临时计划任务（`InteractiveToken`）把 app.exe 拉进用户会话 1（从我这边 shell 直接起会落到会话 0，用户看不见）→ PID 28484 在 Console 会话、两条隧道自动恢复。端到端验：服务器侧打 `127.0.0.1:13041` = 200、`18787` = 302；公网两个域名回 401 是 nginx 的密码，本来就该有。日志出现「已接上关机钩子」= 新代码确实在跑。临时任务已删，`\Shangxian` 下没留东西。

**顺带查清的机理**（对 D6 有用）：
- 正常杀掉客户端进程（`cli app stop-all` 停隧道 + 杀 app.exe）后：服务器上的**转发端口会被释放**（新隧道能重新绑上 13041，转发通路实测 200/302），但 sshd 的**会话进程会滞留**（观察到 7 分钟以上；最夸张的一次是重启后挂了 2 天 12 小时）。滞留会话不占端口，属视觉噪音。
- 真正让人踩坑的是**重启 / 断电**：客户端来不及发 FIN，服务器上的 listener 还在，新隧道一律 `RemotePortBusy`。所以「关机前先断隧道」这条路是对的——趁网络还在把连接关干净，listener 立即释放。
- 非 root 清不掉远端残留：`sshd: cgt [priv]` 是 root 进程（`kill` 报 Operation not permitted），普通会话进程能杀（杀掉后 root 的 [priv] 也跟着退了）。与 D6「客户端只改文案、根治靠服务端」的结论一致。

**翻车与修正：把「开发版」当成发布版装上了（19:20–19:28）**
- 症状：用户打开界面看到「localhost 拒绝连接」。
- 根因：上一轮图快直接跑了 `cargo build --release -p app`。`app/src-tauri/Cargo.toml` 里**没有 `custom-protocol` 特性**，cargo 这么编出来的是开发版行为——界面去加载 `devUrl`（`http://localhost:1420`），而 Vite 没在跑，于是拒绝连接。发布版必须走 tauri CLI（`build-release.sh` 或 `npx tauri build --no-bundle`），由 CLI 带 `custom-protocol`。
- 修正：`cd app && npx tauri build --no-bundle` → 2 分 57 秒出 `target/release/app.exe`（8419328 字节，比误编的那版大 128 KB = 内嵌的前端资源）。重开后 PID 30196 在 Console 会话 1，隧道两条恢复，服务器侧 13041→200 / 18787→302，`netstat` 里没有连 1420 的痕迹，exe 里能搜到打包产物名。
- 连带踩到：强杀应用后 `RegisterApplicationRestart`（崩溃自动恢复）会在一分钟内把它**拉起来一个会话 0 的副本**，锁住 exe → 重编报 `os error 5 拒绝访问`。重编前先写 `<数据目录>/crash-recovery.off` 关掉自动恢复，再 `taskkill /F /T`；拉起来的新副本读到标记会自己注销登记。收尾记得删掉标记。

## D6 常驻核心：S1 完成（2026-10-18 晚）

**目标**：`app.exe --daemon` 能在会话 0 独立跑看护 + 控制通道，不开窗、不进托盘、不弹框。

**代码**
- 新增 `app/src-tauri/src/mode.rs`：`AppMode{Embedded,Daemon,Client}` + `StartArgs` 参数收口（`--daemon` 与 `--hidden` 同时给以 `--daemon` 为准）+ 进程级身份原子量（`mark/current_mode/is_daemon/dialogs_allowed/can_show_dialogs`）。
- `singleton.rs`：`AlreadyRunning` → `BlockedByHolder`（三态）；新增 `acquire_guardian()`——**看护路径不提供「放行」回落**（两个看护会抢本机端口、抢着拉起同一批服务），拿不到就 `None`；两个弹框函数在核心模式下直接返回。
- `recovery.rs`：登记命令行按身份拼（核心 = `--hidden --recovered --daemon`）；崩溃计数文件拆两份（核心用 `recovery-core.json`）。
- `lib.rs`：`run()` 用 `mode::parse` 统一解析并**先定身份**；核心模式不注册 single-instance 插件（它的回调专门用来建窗口）；`setup()` 核心走 `acquire_guardian`（被占 → 记日志 + 退出码 0），打完该打的日志后 **early return**（跳过托盘、窗口矩阵、通知线程、更新检查）；`fatal_dialog` 在核心模式只写日志；`on_exit(ctx, mode)` 按模式分叉（客户端模式不碰 `state.json` / `ctl.json` / 电源回调）。

**验证（真机，会话 0）**

| # | 做什么 | 结果 |
|---|---|---|
| 1 | 从会话 0 起 `app.exe --daemon` | ✅ 进程落在 Services 会话 0；日志「常驻核心已启动」→「已就绪：无窗口、无托盘，只跑看护与控制通道」；两条隧道自动起来 |
| 2 | 另开 `cli.exe status` 问状态 | ✅ 控制通道通（CLI 找到核心的 ctl 端口并拿到状态） |
| 3 | 再起第二个 `--daemon` | ✅ 立刻退出（退出码 0，**没被弹框挂死**），日志「看护锁已被占：本次不启动常驻核心」，原核心不受影响 |
| 4 | 服务器侧打端口 | ✅ 13041→200、18787→302 |
| 5 | `cargo test -p app` | ✅ 34 passed / 0 failed，连跑 3 次稳定（新增 mode 用例 5 个；看护锁的断言并进 `second_acquire_is_blocked`——同一把全局锁，拆成两个测试会并行互抢） |
| 6 | **S7**：强杀核心看 WER 捞不捞回来 | ❌ 80 秒内没回来 → 会话 0 不依赖 `RegisterApplicationRestart`，**S2 必须用任务 `RestartCount=3` / `RestartInterval=PT1M` 兜底** |

**踩坑**：`cargo test -p app` 要用全局互斥量，跑之前必须先停掉正在跑的应用（含常驻核心）。本次先 `touch %APPDATA%\Shangxian\crash-recovery.off` 再杀，免得多出一份会话 0 的副本锁住 exe，收尾再把标记删掉。

**下一步**：S2 = 计划任务封装（S4U、开机 +15 秒、两个电池项关掉、`ExecutionTimeLimit=PT0S`、RestartCount）+ 提权安装 + `--task-status`。

## D6 常驻核心：S2 完成（2026-10-18 晚）

**目标**：应用自己会建 / 删 / 查「开机拉起常驻核心」的计划任务，用户只需要在设置页点一次开关（外加一次管理员授权）。

**代码**
- 新增 `app/src-tauri/src/taskschd.rs`：`TaskPlan`（纯数据，硬清单全在这儿，可单测逐项核对）+ `install` / `remove` / `status`（走 `ITaskService` COM，不用 `schtasks /XML`——它会把 RunLevel 丢掉）+ 提权结果文件 `task-result.json` 与状态文件 `task-status.json`。查不到任务算「没装」，不是错误。
- 新增 `app/src-tauri/src/elevate.rs`：`ShellExecuteExW(verb="runas")` 拉起 `--install-task` / `--uninstall-task`，等它退出（上限 2 分钟），再读结果文件；UAC 取消（错误码 1223）给人话。
- `mode.rs`：加 `--install-task` / `--uninstall-task` / `--task-status` / `--expect-user <域\用户>` 解析（`StartArgs` 从 Copy 改成 Clone）。
- `lib.rs`：`run_task_action()`——提权子进程入口，先核对身份（防 UAC 用了别的管理员账号），结论落盘；`autostart_enabled()` 改看任务并比对 exe 路径（防"重装到别的目录、开关显示开着却不生效"）；`apply_autostart(enabled, data_dir)` = Run 键 + 计划任务一起管。
- `ctl.rs`：`set_autostart` 传数据目录；常驻核心里直接拒绝这条（会话 0 弹不出 UAC）。
- `core/src/log.rs`：加 `TAG_TASK`（"自启"）。
- 依赖：`windows` 0.62（`Win32_System_TaskScheduler` / `Com` / `Variant`）；windows-sys 补 `Win32_UI_Shell` 与 `Win32_System_Registry`（后者是 `ShellExecuteExW` 在 windows-sys 里奇怪的归类）。

**验证（真机）**

| # | 做什么 | 结果 |
|---|---|---|
| 1 | `app.exe --install-task --expect-user DESKTOP-NE8FEUA\cgt` | ✅ 退出码 0，结果文件：「开机自动启动已开启…」 |
| 2 | 核对注册后的任务 XML | ✅ `LogonType=S4U`、`DisallowStartIfOnBatteries=false`、`StopIfGoingOnBatteries=false`、`ExecutionTimeLimit=PT0S`、`MultipleInstancesPolicy=IgnoreNew`、`Delay=PT15S`、`RestartOnFailure{Count 3, Interval PT1M}`、Command/Arguments 都对 |
| 3 | 剧本 2：`schtasks /run /tn "\Shangxian\Core"` | ✅ 核心在**会话 0** 起来、日志「常驻核心已就绪」、两条隧道发布中、服务器侧 13041→200 / 18787→302 |
| 4 | 重复触发任务 | ✅ `IgnoreNew` 直接忽略，进程数仍是 1 |
| 5 | `--task-status` | ✅ 没装时 `installed:false` 且无错误；装了以后回读的硬清单值全部正确、`pathMatchesCurrent:true` |
| 6 | `--uninstall-task` + 配置文件比对 | ✅ 任务消失、**config.json 的 md5 一字未变**（"删任务不删配置"这条不变量成立） |
| 7 | `cargo test -p app` | ✅ 41 passed / 0 failed（应用停着时；开着应用则 `second_acquire_is_blocked` 必然失败，已写进 `AGENTS.md` 常见坑） |

**还没验的**：提权那条路（`ShellExecuteExW runas` 的完整链路，含 UAC 框）要真人点一次才能走通——留到 S5 剧本 1，由用户点设置页开关验证。

**下一步**：S3 = 21 条命令改走 `ctl::dispatch` + 客户端模式转发层 + `test_notification` / `get_pending_notices` 两个新方法 + 版本握手。

## D6 常驻核心：S3 完成（2026-10-18 晚）

**目标**：界面从「自己干」改成「遥控核心」——所有命令走统一入口，核心在跑时界面纯客户端。

**代码**
- `ctl.rs`：`Ctx` 加 `mode` 字段；新增 `call(ctx, method, params)` —— **这就是 D6 §4.2 里那个"缝"**：内嵌/核心本地执行，客户端模式转发给核心（走 `cli.exe` 同一套协议，所以界面能改的命令行也能改）。
- `lib.rs`：`setup()` 开头先**定身份**（`app_running()` ping 通 = 客户端模式，不碰看护锁）；客户端模式跳过：控制通道（`ctl.json` 归核心）、关机钩子、看护轮询、状态落盘、通知线程、电源回调、更新检查；`on_exit` 已按模式分叉（客户端只写事件、不 flush state、不删 ctl.json、不注销电源回调）。
- **21 条命令**全部改走 `ctl::call`（服务 9 条 + 隧道 5 条 + 服务器 3 条 + 通知/日志 4 条）；`ctl_sync!` / `ctl_async!` 两个宏也从 `dispatch` 改成 `call`（顺带让 `restore_deleted`/`purge_deleted` 这些也能在客户端模式下正确转发）。
- 通知补报（§3.6）：核心在会话 0 弹不出 toast → `notify::record_pending()` 落 `<数据目录>/notify-pending.json`；水位存独立文件 `notify-cursor.json`（**不碰 state.json**）；新增 ctl 方法 `get_pending_notices`（带 `consume`）；壳上线后 `report_pending_notices()` 取走并汇总成一条 toast。
- 版本握手（§4.4）：比 `主.次`，不一致 → 只读降级提示（"核心版本较旧，请重启应用"）。
- core 类型补 `Serialize`/`Deserialize`（View 类补反序列化、Input 类补序列化），为了跨进程搬运。

**验证（真机）**

| # | 做什么 | 结果 |
|---|---|---|
| 1 | 核心在会话 0 跑起来 | ✅ 日志「常驻核心已就绪」 |
| 2 | 桌面壳（会话 1）启动 | ✅ 日志「客户端模式：常驻核心在跑（进程号 44584，版本 v0.6.4），看护与发布归它管」 |
| 3 | 壳有没有抢 `ctl.json` | ✅ `cli.exe status` 问出来的还是**核心的进程号** → 壳没建自己的通道（§3.7 的 P0 不变量成立） |
| 4 | 壳有没有重复拉起 | ✅ `ssh.exe` 只有 2 个（每个隧道一个），核心日志无重复 Start |
| 5 | **杀掉壳** | ✅ 核心照常在跑、两条隧道仍「发布中」、服务器侧 13041→200 / 18787→302 ← 「关界面不影响发布」 |
| 6 | 测试 | ✅ app 42 passed（含新增的「客户端转发」用例：真起控制通道 + 真转发 + 内嵌路径不走转发）；core 371 passed |

**踩坑（重要）**：`cargo test -p app` 的 **debug** 测试二进制在这台机器上启动即挂（`0xc0000139 STATUS_ENTRYPOINT_NOT_FOUND`），但：① 应用本体（debug 与 release）都能正常运行；② 同一个 `windows` crate 的最小工程没这问题；③ 我写的 PE 导入表检查器确认"所有静态导入的函数都存在"；④ **release 版的测试二进制完全正常**。结论：debug 测试链接层面的怪毛病，**跑 app 的测试请用 `cargo test -p app --release`**（已记进 AGENTS.md）。

**下一步**：S4 = 托盘/退出口径（客户端模式文案 + 退出走 ctl 停核心）、设置页开关文案、文档同步；S5 = 卸载/升级钩子 + 真机验收 + 并入 DESIGN.md。

## D6 常驻核心：S4 + S5 完成（2026-10-18 深夜）

**S4（托盘 / 退出 / 界面文案 / 文档）**
- 托盘按身份换文案（§3.8）：客户端模式 → 「退出窗口（发布继续）」+「停止发布（连核心一起停）」；「退出」不再弹"会断网"的确认框；"停止发布"改成**通过 ctl 让核心停**（而不是停壳自己）。
- 设置页：「开机自动启动（不需要登录也生效）」+ 说明"要一次管理员授权、关掉回到登录后才连"；开关加了「等授权…」的进行中状态（等 UAC 那几秒）。
- 文档：`docs/AGENTS.md` 的 `set_autostart` 加警告（会弹 UAC、无人值守别调、常驻核心里直接拒绝）；`docs/使用指南.md` 设置页表格改写 + 新增 7.3「不开机登录也能连」。

**S5（安装器 / 设计并入 / 发布）**
- NSIS 钩子（`app/src-tauri/nsis/hooks.nsh`）：新增 `SX_STOP_CORE`（装/卸前先 `schtasks /end` 停掉会话 0 的核心——不停的话 app.exe 被占用、卸载删不掉，而且下次开机它还会去拉一个已被删除的 exe）与 `SX_DELETE_TASK`（**只有真卸载才删任务**；覆盖升级不动它，因为 exe 路径没变、任务接着用就行）。
- `DESIGN.md` 新增 `## 13. 常驻核心与免登录开机自启（D6）`：架构图、硬清单表、文件所有权表、命令与开关语义、9 条验收、边界与不做。
- `AGENTS.md`：`cargo test -p app` 补两条坑——① 本机要用 `--release`（debug 测试二进制启动即 `0xc0000139`，release 版正常）；② 装了后台核心要先 `schtasks /end /tn "\Shangxian\Core"` 再跑测试。
- 发布：`bash build-release.sh` → `Shangxian_0.6.4_x64-setup.exe`（3.3 MB）+ `shangxian-v0.6.4-portable.zip`（4.5 MB）+ SHA256；新 release 已在本机跑起来（PID 42824、会话 1、两条隧道发布中）。

**还剩真人验收（我这边做不了的部分）**

| # | 步骤 | 期望结果 |
|---|---|---|
| 1 | 设置页点「开启」→ UAC 点「是」 | 开关变「取消」；任务计划程序里出现 `\Shangxian\Core` |
| 2 | 重启电脑，**停在登录界面 3 分钟不登录** | 手机走流量能打开 `https://piweb.iranol1.xyz` ← 核心验收 |
| 3 | 登录进桌面 | 窗口直接显示在跑的状态，无「第二个实例」提示 |
| 4 | 登录后注销一次 | 隧道不断 |
| 5 | 关掉开关（再一次 UAC） | 任务消失，回到「登录后才连」 |
