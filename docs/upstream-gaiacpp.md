# 上游 gaiacpp 源码工作树

本仓库通过被 `.gitignore` 忽略的 `.upstream/gaia` 保存一份 amd/gaia fork 的独立克隆，
用于阅读、修改 gaiacpp 源码以及向上游提交 PR。它不属于简 Pi 的构建源码，不会出现在
`git status` 或简 Pi 的提交中；简 Pi 运行时仍只使用 `src-tauri/resources/gaiacpp.exe`
对应的官方 release 二进制（当前为 v0.28.2）。

## 当前配置

- 路径：`.upstream/gaia`
- 远端：
  - `origin`：<https://github.com/In-clude/gaia.git>（你的 fork，默认推送目标）
  - `upstream`：<https://github.com/amd/gaia.git>（上游只读来源）
- 工作分支：`gaiacpp-dev`，跟踪 `upstream/main`（创建时基于 2026-12-31 的 `upstream/main`
  `0941a39d8`），并已拉取 `v0.28.2` 标签用于与内置版本对比
- 克隆方式：partial clone（`--filter=blob:none`），只按需下载当前稀疏路径需要的 blob；
  Git 历史和远端不变，仍可正常 `push` 和开 PR
- 稀疏检出（`git -C .upstream/gaia sparse-checkout list`）：
  - `/cpp/`：gaiacpp、共享 `gaia_core`（`src/`、`include/`、`third_party/`）、CMake 与测试
  - `/hub/skills/`：gaiacpp 默认内嵌的 starter skills
  - `/hub/agents/gaia/python/gaiapy/skills/gaia-voice/`：构建时强制嵌入的系统提示词规则
  - `/src/gaia/version.py`：CMake 读取版本号所必需
  - `/docs/cpp/`、`/util/gen_cpp_doc_tables.py`：更新 CLI 文档/生成表格时使用（可选）

`cpp/README.md` 是 gaiacpp 构建与测试的权威说明；本地生成的 `cpp/build/`、
`cpp/vcpkg_installed/` 等构建产物不会进入 Git。

## 核对内容

```powershell
git -C .upstream/gaia remote -v
git -C .upstream/gaia sparse-checkout list
git -C .upstream/gaia status --short --branch
```

核心源码入口：`cpp/agents/gaiacpp/`（gaiacpp 自身），共享底层在 `cpp/src/` 与
`cpp/include/gaia/`，gaiacpp 专项测试在 `cpp/tests/test_gaiacpp_*.cpp`，
构建目标定义在 `cpp/CMakeLists.txt` 的 `gaiacpp` 目标。

## 日常流程

```powershell
# 同步上游最新 main（以及可选的最新标签）
git -C .upstream/gaia fetch --filter=blob:none upstream main --tags

# 从上游 main 新建一个补丁分支；gaiacpp-dev 尚无提交时也可以直接改名
git -C .upstream/gaia switch -c fix/gaiacpp-<主题> upstream/main

# 按需补充/查看稀疏路径；路径模式使用 --no-cone 写法
git -C .upstream/gaia sparse-checkout add '/docs/'
git -C .upstream/gaia sparse-checkout list

# 修改、编译、测试后提交并推送到 fork
git -C .upstream/gaia add cpp
git -C .upstream/gaia commit -m "fix(gaiacpp): ..."
git -C .upstream/gaia push -u origin fix/gaiacpp-<主题>
```

推送后在 GitHub 上从 `In-clude/gaia:fix/gaiacpp-<主题>` 向 `amd/gaia:main` 创建 PR。
`remote.pushDefault` 已设为 `origin`，不会误推到上游；如 `upstream` 发生变化，重新执行
`git fetch upstream main` 后基于新的 `upstream/main` 变基即可。

## 从零重建

`.upstream/` 是忽略目录，不随简 Pi 克隆分发。换机器或删除后可按以下步骤重建：

```powershell
git clone --filter=blob:none --no-checkout https://github.com/In-clude/gaia.git .upstream/gaia
git -C .upstream/gaia remote add upstream https://github.com/amd/gaia.git
git -C .upstream/gaia fetch --filter=blob:none upstream main --tags
git -C .upstream/gaia sparse-checkout init --no-cone
git -C .upstream/gaia sparse-checkout set `
  '/cpp/' `
  '/hub/skills/' `
  '/hub/agents/gaia/python/gaiapy/skills/gaia-voice/' `
  '/src/gaia/version.py' `
  '/docs/cpp/' `
  '/util/gen_cpp_doc_tables.py'
git -C .upstream/gaia switch -c gaiacpp-dev upstream/main
git -C .upstream/gaia config remote.pushDefault origin
```

若 GitHub 连接不稳定，`git switch` 首次检出可能因懒加载 blob 失败而中断；恢复网络后
重新执行即可，不需要重新克隆。

## 与简 Pi 发布的边界

- 上游源码的修改只用于本地分析、验证和提交补丁，不会自动改变简 Pi 内置的 gaiacpp。
- 补丁进入 amd/gaia 官方 release 后，再按 `src-tauri/resources/README.md` 的流程替换内置
  二进制、更新哈希/版本与验证记录。
- 删除 `.upstream/gaia`（或整个 `.upstream/`）即可移除这份工作树，不影响简 Pi 的运行与构建。
