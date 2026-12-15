# 简 Pi（JianPi）

Pi 核心 + Tauri 2 + Preact 的轻量桌面 Agent。当前处于 **Phase 0 / Phase 1** 实现中。

![Phase 1 单对话框](docs/screenshots/phase1.png)

![Release 构建](docs/screenshots/release.png)

![斜杠命令菜单](docs/screenshots/slash-commands.png)

![API Key 掩码输入](docs/screenshots/key-prompt.png)

![托盘不可用提示](docs/screenshots/tray-warning.png)

## 已完成

- Tauri 2 单窗口（无系统标题栏）+ Preact 单对话框
- 圆球状态组件、思考折叠组件、工具卡片
- Pi RPC 子进程接入：`pi --mode rpc`、会话持久化、模型/思考/会话/压缩/中止/插话
- 斜杠命令系统：`/` 菜单、模糊过滤、键盘选择、`/help`
- 已接入命令：`/help`、`/clear`、`/config`、`/set`、`/doctor`、`/model`、`/models`、`/thinking`、`/new`、`/abort`、`/steer`、`/follow`、`/bash`、`/compact`、`/commands`、`/reload`、`/autostart`、`/key`（掩码输入）、`/pkg`、`/mcp`、`/login`、`/quit`
- 托盘图标（原生 Win32 Shell_NotifyIcon）+ 关窗隐藏 + 单实例 + 开机自启（默认关，`/autostart on` 开启）
- 密钥存 Windows 凭据管理器，启动时注入 `DEEPSEEK_API_KEY` 等环境变量
- 测试：8 个前端单元测试通过；`cargo check` 通过；NSIS 安装包构建通过

## 未完成（按计划）

Phase 2：DeepSeek 在线 ASR/TTS、圆球四态语音联动
Phase 3：独立自动化 Edge（CDP、专用 profile、`/browser`）
Phase 4：自我改进（guardian/memory/self、干跑、回滚）
Phase 5：多 Agent Hub、`/agent`、MCP
Phase 6：加固、NSIS 打包、文档

## 开发

```powershell
npm install
npm run tauri dev
```

> 在 DSH 的受控子进程中运行时，应用进程可能无法写 `%LOCALAPPDATA%` 与 HKCU Run。
> 开发时用工作区目录隔离：

```powershell
$env:JIANPI_HOME = "$PWD\.data"
$env:JIANPI_WEBVIEW_DIR = "$PWD\.data\webview"
npm run tauri dev
```

正常从桌面/开始菜单启动时不需要这些环境变量。

## 快捷键与常用命令

- `/`：命令菜单；`↑/↓` 选择，`Enter` 执行/补全，`Esc` 关闭
- `/key deepseek`：设置 API Key（保存到凭据管理器并重启 Pi）
- `/model`、`/thinking`、`/new`、`/compact`、`/abort`
- `/doctor`：查看数据目录、Pi 路径、运行状态与配置
- `/autostart`：查看开机自启状态；`/autostart on` 开启（默认关闭），`/autostart off` 关闭

## 目录

- `src/`：Preact 前端（单对话框）
- `src-tauri/`：Rust 宿主、Pi RPC 客户端、配置、托盘
- `agent-seed/`：后续能力层种子（尚未接入）
- `docs/`：后续文档

- `–`：最小化到任务栏
- `×`：隐藏到托盘；如果托盘图标注册失败，会自动退化为最小化，不会让窗口消失
- 右上角电源按钮：彻底退出简 Pi，同时结束 Pi 核心子进程，不驻留托盘
- Windows 11 的新托盘图标默认放在右下角 `^` 溢出区，点开 `^` 后可把“简 Pi”拖到任务栏固定
- 托盘图标：左键显示窗口，右键菜单可“显示简 Pi / 退出”

## 构建产物

- 发布程序：`src-tauri/target/release/jian-pi.exe`（约 12.1 MB，需系统 WebView2）
- 安装包：`src-tauri/target/release/bundle/nsis/JianPi_0.1.0_x64-setup.exe`（约 2.47 MiB）
- 仓库内副本：`release/jian-pi.exe`、`release/JianPi_0.1.0_x64-setup.exe`

## 绿色版

直接运行 `release/jian-pi.exe`。首次启动会优先使用 `%LOCALAPPDATA%\JianPi`；启动时会真的写一个
探针文件确认目录可写（只看“目录存在”会误判），不可写就自动回退到 exe 同目录的 `JianPiData`
（配置、会话、日志、WebView 缓存都在这里），不会静默退出。

如果仍然打不开，请看 `%TEMP%\jianpi-startup.log`，或把 exe 放到有写权限的目录再试。

## 已知限制

- Pi 未配置模型 Key 时，对话会返回 “No API key found”；先 `/key deepseek`。
- 当前使用已安装的 Pi（`pi.cmd` / `pi.exe`）；自动下载运行时尚未实现。
- `/voice`、`/browser`、`/self`、`/agent` 仅为占位，后续阶段实现。
- 在 DSH 的受控子进程中启动时，应用进程会被限制写入 `%LOCALAPPDATA%` 和 HKCU Run，此时会自动
  回退到 exe 同目录的 `JianPiData`；从桌面/开始菜单正常启动不需要。数据目录和 WebView 数据目录
  都会先实测写入，避免把 WebView2 指到写不了的位置（那会白屏后闪退）。
- 中文用户名下 WebView2 数据目录优先使用 8.3 短路径，其次 `C:\Users\Public\JianPi\WebView`，
  最后回退到数据目录。
- 如果 Explorer/任务栏以管理员（High 完整性）运行，而简 Pi 以普通权限（Medium）运行，
  Windows UIPI 会拒绝托盘注册；应用会明确提示，并让 `×` 退化为最小化。以管理员运行简 Pi，
  或把 Explorer 重启为标准用户即可恢复托盘。
