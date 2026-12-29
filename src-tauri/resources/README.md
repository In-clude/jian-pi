# 内置 gaiacpp

- 可执行文件：`gaiacpp.exe`
- 版本：`gaiacpp 0.28.2`（Windows x64）
- 来源：amd/gaia 官方 v0.28.2 release 的 `gaiacpp-windows-x64.exe`（官方同时发布 `gaiacpp-windows-x64.zip`）
  - Release：<https://github.com/amd/gaia/releases/tag/v0.28.2>
  - 资产：<https://github.com/amd/gaia/releases/download/v0.28.2/gaiacpp-windows-x64.exe>
  - 官方校验清单：<https://github.com/amd/gaia/releases/download/v0.28.2/gaiacpp-SHA256SUMS.txt>
- `gaiacpp.exe` SHA-256：`16fcc645554b4a63abae551ff7967625fcc4fd8232d05d3602a9a09bc4bdb719`（与官方校验清单一致）
- `gaiacpp.exe` 大小：`17,927,168` 字节
- 构建形态：官方单文件静态链接构建，仅依赖系统 DLL，不再随附 `libssl-3-x64.dll`、`libcrypto-3-x64.dll`、`libz.dll`
- 许可证：MIT，见同目录 `gaiacpp-LICENSE.md`（取自官方 zip）；官方 zip 附带的第三方声明见 `gaiacpp-THIRD_PARTY_NOTICES.md`
- 上游修复：官方 v0.28.2 的 daemon sidecar 已应用 `--native-tools always` 并支持 `GAIA_RESEND_REASONING=1`（相关 PR 已合并），简 Pi 直接使用官方二进制，不再内置本地补丁构建。

构建时通过 `include_bytes!` 嵌入 `jian-pi.exe`；首次使用解压到
`<数据目录>/runtime/gaiacpp/0.28.2/gaiacpp.exe` 并设为 Medium 完整性；从旧版本地补丁构建升级时会清理同目录遗留的 DLL。仍可用 `gaiacpp.binary` 或 `JIANPI_GAIACPP_BIN` 覆盖内置二进制。
