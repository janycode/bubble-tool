# 集市模板与初始化（M4-04 / #32）

`index.json` 是 `bubble-tool-marketplace` 仓库索引的**模板**：`<owner>`、`<64-hex-sha256-of-zip>`
与 `size: 0` 都是占位值，替换并签名前不能直接发布（客户端会因 SHA256 校验失败拒绝安装）。

完整的密钥生成、GitHub Secrets、公钥嵌入与轮换流程见
[`docs/release-keys.md`](../docs/release-keys.md)；集市仓库创建、插件 zip 托管与
`index.json` / `index.json.sig` 发布步骤也在该文档的「集市仓库初始化清单」一节。

快速流程（在独立公开仓库 `bubble-tool-marketplace` 中维护）：

```powershell
# 1. 打包官方插件（zip 根目录必须包含 manifest.json）
Compress-Archive -Path ..\bubble-tool\plugins\official\nacos.monitor\* `
    -DestinationPath nacos.monitor-1.0.0.zip

# 2. 挂到该仓库的 GitHub Release
gh release create nacos.monitor-v1.0.0 nacos.monitor-1.0.0.zip --title "nacos.monitor 1.0.0"

# 3. 填写 index.json（zip 地址、sha256、size、permissions、category）并签名
#    category 取 weather / ai-balance / middleware / other，缺省会被客户端归为 other
#    脚本会先把 index.json 规范化为 UTF-8 无 BOM + LF 再签名（必要时改写文件）
#    在 bubble-tool 仓库执行（或把脚本复制到本仓库并调整路径）
$env:MARKETPLACE_SIGNING_KEY = '<ed25519 私钥>'
powershell -NoProfile -ExecutionPolicy Bypass -File ..\bubble-tool\scripts\sign-marketplace-index.ps1 `
    -IndexPath index.json -SignerPath ..\bubble-tool\target\release\bubble-sign.exe

# 4. 提交 index.json 与 index.json.sig（两者必须同时更新）
git add index.json index.json.sig
git commit -m "marketplace: publish nacos.monitor 1.0.0"
git push
```

客户端默认读取
`https://raw.githubusercontent.com/janycode/bubble-tool-marketplace/main/index.json`，
开发/演练时用 `BUBBLETOOL_MARKETPLACE_URL` 指向本地或临时地址（`.sig` 同名同目录）。
