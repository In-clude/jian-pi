# 内置 gaiacpp

- 文件：`gaiacpp.exe`
- 版本：`gaiacpp 0.28.0`（Windows x64）
- 来源：https://github.com/amd/gaia/releases/tag/v0.28.0
  （`gaiacpp-windows-x64.exe`）
- SHA-256：`5ba83dedc2c1b1cbc8817cad862a0f4072f767f4e8709dba67e8bb819d88d3f2`
- 大小：`14,466,048` 字节
- 许可证：MIT，见同目录 `gaiacpp-LICENSE.md`

构建时通过 `include_bytes!` 嵌入 `jian-pi.exe`；首次启动解压到
`<数据目录>/runtime/gaiacpp/0.28.0/gaiacpp.exe`。仍可用 `gaiacpp.binary`
或 `JIANPI_GAIACPP_BIN` 覆盖内置二进制。
