# 内置 gaiacpp

- 可执行文件：`gaiacpp.exe`
- 版本：`gaiacpp 0.28.2`（Windows x64，本地基于 amd/gaia `bc029febf` 源码编译）
- 来源：本地补丁构建，不是官方二进制。相对上游基线包含：
  - daemon sidecar 读取并应用显式 `--native-tools auto|always|never`；
  - daemon sidecar 支持 `GAIA_RESEND_REASONING=1`，在原生工具调用轮次回传 `reasoning_content`。
- `gaiacpp.exe` SHA-256：`8eb4a5ab8473dcc8d6745cc05ade9d2ab671acfcb04e965c192d5287fb493356`
- `gaiacpp.exe` 大小：`12,327,936` 字节
- 许可证：MIT，见同目录 `gaiacpp-LICENSE.md`

本地 MSVC 编译产物动态依赖 OpenSSL/zlib，以下 DLL 与主程序一同嵌入：

| 文件 | 大小（字节） | SHA-256 | 许可证 |
| --- | ---: | --- | --- |
| `libssl-3-x64.dll` | 861,184 | `42bd33ab8598597535a7dea6a3a66969795af6bac9958d71b2d61a5ba3c2f864` | OpenSSL，见 `gaiacpp-OpenSSL-LICENSE.txt` |
| `libcrypto-3-x64.dll` | 5,176,832 | `41e190627d215eba736bb536e76e32d59c69c4c2e5b20861db4dbda6689bd338` | OpenSSL，见 `gaiacpp-OpenSSL-LICENSE.txt` |
| `libz.dll` | 91,648 | `66adb7eb159c34553ef16d8f5ef64467df9a803c9732d72507689cbde3bbf518` | zlib，见 `gaiacpp-zlib-LICENSE.txt` |

构建时通过 `include_bytes!` 嵌入 `jian-pi.exe`；首次启动把四个文件解压到
`<数据目录>/runtime/gaiacpp/0.28.2/`，并把它们设为 Medium 完整性。仍可用
`gaiacpp.binary` 或 `JIANPI_GAIACPP_BIN` 覆盖内置二进制（此时需自行确保 DLL 可被加载）。
