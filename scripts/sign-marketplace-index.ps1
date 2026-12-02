# 签名集市索引 index.json，生成分离签名 index.json.sig（issue #32）。
#
# 集市仓库（bubble-tool-marketplace）根目录或本仓库根目录执行：
#   $env:MARKETPLACE_SIGNING_KEY = '<ed25519 私钥 hex/base64>'
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-marketplace-index.ps1 `
#       -IndexPath marketplace\index.json `
#       -SignerPath target\release\bubble-sign.exe
#
# 默认输出 `<IndexPath>.sig`（hex 文本，客户端也接受 base64 与 64 字节二进制）。
# 签名覆盖 index.json 的原始字节：修改索引后必须重新签名，否则客户端拒绝加载。
# 兼容 Windows PowerShell 5.1；写入 UTF-8 无 BOM。

[CmdletBinding()]
param(
    [string]$IndexPath = 'marketplace\index.json',
    [string]$OutputPath,
    [ValidateSet('hex', 'base64')][string]$Format = 'hex',
    [string]$SignerPath,
    [string]$SigningKey
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Resolve-FromWorkingDirectory([string]$Path) {
    if ([System.IO.Path]::IsPathRooted($Path)) {
        return $Path
    }
    return (Join-Path (Get-Location).Path $Path)
}

$indexFull = Resolve-FromWorkingDirectory $IndexPath
if (-not (Test-Path -LiteralPath $indexFull -PathType Leaf)) {
    throw "未找到集市索引 $indexFull；模板见本仓库 marketplace\index.json"
}

# Git 以 LF 存储文本、Windows 工作区常是 CRLF；签名覆盖的是文件字节，发布后
# 行尾一旦被转换就会验签失败。这里统一为 LF + 无 BOM，保证签名对象与仓库内容一致。
$bytes = [System.IO.File]::ReadAllBytes($indexFull)
$hasBom = $bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF
$strictUtf8 = New-Object System.Text.UTF8Encoding($false, $true)
try {
    $text = $strictUtf8.GetString($bytes)
}
catch {
    throw "index.json 不是合法的 UTF-8，无法签名：$($_.Exception.Message)"
}
if ($hasBom) {
    $text = $text.TrimStart([char]0xFEFF)
}
$normalized = $text.Replace("`r`n", "`n").Replace("`r", "`n")
if ($hasBom -or $normalized -ne $text) {
    [System.IO.File]::WriteAllText($indexFull, $normalized, (New-Object System.Text.UTF8Encoding($false)))
    Write-Host '已把 index.json 规范化为 LF + 无 BOM（与 Git 存储一致），请提交规范化后的文件'
}
else {
    Write-Host 'index.json 编码检查通过（UTF-8 无 BOM、LF）'
}

if ([string]::IsNullOrWhiteSpace($SignerPath)) {
    if (-not [string]::IsNullOrWhiteSpace($env:BUBBLETOOL_SIGNER)) {
        $SignerPath = $env:BUBBLETOOL_SIGNER
    }
    else {
        $SignerPath = 'target\release\bubble-sign.exe'
    }
}
$signer = Resolve-FromWorkingDirectory $SignerPath
if (-not (Test-Path -LiteralPath $signer -PathType Leaf)) {
    throw "未找到签名工具 $signer；先在本仓库执行 cargo build --release --locked --bin bubble-sign，或用 -SignerPath 指定"
}

if ([string]::IsNullOrWhiteSpace($SigningKey)) {
    $SigningKey = $env:MARKETPLACE_SIGNING_KEY
}
if ([string]::IsNullOrWhiteSpace($SigningKey)) {
    throw '缺少签名私钥：用 -SigningKey 或环境变量 MARKETPLACE_SIGNING_KEY（GitHub Secrets）提供'
}

if ([string]::IsNullOrWhiteSpace($OutputPath)) {
    $OutputPath = "$indexFull.sig"
}
$outFull = Resolve-FromWorkingDirectory $OutputPath

Write-Host "签名集市索引：$indexFull"
$signature = (& $signer sign-file --key $SigningKey --format $Format -- $indexFull | Out-String).Trim()
if ($LASTEXITCODE -ne 0) {
    throw "bubble-sign 签名失败（退出码 $LASTEXITCODE）；请检查 MARKETPLACE_SIGNING_KEY 格式"
}
if ($Format -eq 'hex' -and $signature -notmatch '^[0-9a-f]{128}$') {
    throw "签名输出不是 128 位小写 hex：$signature"
}
if ($Format -eq 'base64') {
    try {
        $decoded = [Convert]::FromBase64String($signature)
    }
    catch {
        throw '签名输出不是合法的 base64'
    }
    if ($decoded.Length -ne 64) {
        throw "base64 签名解码后必须是 64 字节，实际 $($decoded.Length) 字节"
    }
}

$publicKey = (& $signer pubkey --key $SigningKey --format hex | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or $publicKey -notmatch '^[0-9a-f]{64}$') {
    throw 'bubble-sign 未能导出公钥，请检查私钥格式'
}
& $signer verify-file --pubkey $publicKey -- $indexFull $signature | Out-Null
if ($LASTEXITCODE -ne 0) {
    throw '索引签名自检失败：签名无法用对应公钥验证'
}

$outDir = Split-Path -Parent $outFull
if (-not [string]::IsNullOrWhiteSpace($outDir) -and -not (Test-Path -LiteralPath $outDir)) {
    New-Item -ItemType Directory -Path $outDir -Force | Out-Null
}
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($outFull, $signature + "`n", $utf8NoBom)

$hash = (Get-FileHash -LiteralPath $indexFull -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Host "索引 SHA256：$hash"
Write-Host "签名：$outFull（$Format）"
Write-Host "签名公钥（应等于 src/core/marketplace/mod.rs 的 MARKETPLACE_PUBLIC_KEY_HEX）：$publicKey"
Write-Host '发布前把 index.json 与 index.json.sig 一起提交到 bubble-tool-marketplace 仓库。'
