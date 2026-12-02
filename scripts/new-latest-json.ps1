# 生成并签名应用更新清单 latest.json（issue #32）。
#
# 用法（仓库根目录）：
#   $env:APP_SIGNING_KEY = '<ed25519 私钥 hex/base64>'
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\new-latest-json.ps1 `
#       -Version v0.2.0 `
#       -AssetPath target\release\BubbleTool.exe `
#       -AssetUrl "https://github.com/janycode/bubble-tool/releases/download/v0.2.0/BubbleTool.exe"
#
# CI（.github/workflows/release.yml）自动传入版本、下载地址与 Secret。
# 清单格式见 docs/plugin-protocol.md §10；签名覆盖 `version|sha256|channel`。
# 兼容 Windows PowerShell 5.1；签名为 128 位小写 hex，写入 UTF-8 无 BOM。

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [Parameter(Mandatory = $true)][string]$AssetPath,
    [string]$AssetUrl,
    [string]$Notes = '',
    [ValidateSet('stable', 'beta')][string]$Channel = 'stable',
    [string]$SignerPath,
    [string]$SigningKey,
    [string]$OutFile,
    [string]$PubDate,
    [string]$Repository,
    [string]$Tag
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'release-common.ps1')

$appVersion = Get-AppVersion -RepoRoot $repoRoot -Override $Version
if ($appVersion -notmatch '^\d+\.\d+\.\d+([-+][0-9A-Za-z.-]+)?$') {
    throw "版本号 $appVersion 不是三段式 semver（示例 1.2.3 / 1.2.3-beta.1），请检查 tag 或 -Version"
}

function Resolve-RepoPath([string]$Path) {
    if ([string]::IsNullOrWhiteSpace($Path)) {
        throw '路径不能为空'
    }
    if ([System.IO.Path]::IsPathRooted($Path)) {
        return $Path
    }
    return (Join-Path $repoRoot $Path)
}

$asset = Resolve-RepoPath $AssetPath
if (-not (Test-Path -LiteralPath $asset -PathType Leaf)) {
    throw "未找到更新二进制 $asset；先 cargo build --release --locked"
}

if ([string]::IsNullOrWhiteSpace($SignerPath)) {
    $SignerPath = 'target\release\bubble-sign.exe'
}
$signer = Resolve-RepoPath $SignerPath
if (-not (Test-Path -LiteralPath $signer -PathType Leaf)) {
    throw "未找到签名工具 $signer；先执行 cargo build --release --locked --bin bubble-sign"
}

if ([string]::IsNullOrWhiteSpace($SigningKey)) {
    $SigningKey = $env:APP_SIGNING_KEY
}
if ([string]::IsNullOrWhiteSpace($SigningKey)) {
    throw '缺少签名私钥：用 -SigningKey 或环境变量 APP_SIGNING_KEY（GitHub Secrets）提供'
}

if ([string]::IsNullOrWhiteSpace($AssetUrl)) {
    $repo = $Repository
    if ([string]::IsNullOrWhiteSpace($repo)) {
        $repo = $env:GITHUB_REPOSITORY
    }
    $refTag = $Tag
    if ([string]::IsNullOrWhiteSpace($refTag)) {
        $refTag = $env:GITHUB_REF_NAME
    }
    if ([string]::IsNullOrWhiteSpace($refTag)) {
        $refTag = "v$appVersion"
    }
    if ([string]::IsNullOrWhiteSpace($repo)) {
        throw '未指定 -AssetUrl，且无法从 GITHUB_REPOSITORY 推导下载地址'
    }
    $AssetUrl = "https://github.com/$repo/releases/download/$refTag/BubbleTool.exe"
}
if ($AssetUrl -notmatch '^https://') {
    throw "asset.url 必须是 https 地址：$AssetUrl"
}
if ([string]::IsNullOrWhiteSpace($Notes)) {
    $Notes = "Bubble Tool $appVersion"
}
if ([string]::IsNullOrWhiteSpace($PubDate)) {
    $PubDate = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
}

$hash = (Get-FileHash -LiteralPath $asset -Algorithm SHA256).Hash.ToLowerInvariant()
$size = (Get-Item -LiteralPath $asset).Length
if ($size -le 0) {
    throw "更新二进制为空：$asset"
}
$canonical = '{0}|{1}|{2}' -f $appVersion, $hash, $Channel

Write-Host "签名 latest.json：$appVersion（$Channel）"
Write-Host "二进制：$asset（$size 字节，SHA256 $hash）"

$signature = (& $signer sign-string --key $SigningKey --format hex -- $canonical | Out-String).Trim()
if ($LASTEXITCODE -ne 0) {
    throw "bubble-sign 签名失败（退出码 $LASTEXITCODE）；请检查 APP_SIGNING_KEY 格式"
}
if ($signature -notmatch '^[0-9a-f]{128}$') {
    throw "bubble-sign 输出的签名不是 128 位小写 hex：$signature"
}

$publicKey = (& $signer pubkey --key $SigningKey --format hex | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or $publicKey -notmatch '^[0-9a-f]{64}$') {
    throw 'bubble-sign 未能导出公钥，请检查私钥格式'
}
& $signer verify-string --pubkey $publicKey -- $canonical $signature | Out-Null
if ($LASTEXITCODE -ne 0) {
    throw 'latest.json 自检失败：签名无法用对应公钥验证'
}

$manifest = [ordered]@{
    version   = $appVersion
    channel   = $Channel
    notes     = $Notes
    pubDate   = $PubDate
    asset     = [ordered]@{
        url    = $AssetUrl
        sha256 = $hash
        size   = $size
    }
    signature = $signature
}
$json = $manifest | ConvertTo-Json -Depth 5

if ([string]::IsNullOrWhiteSpace($OutFile)) {
    $OutFile = 'target\latest.json'
}
$outPath = Resolve-RepoPath $OutFile
$outDir = Split-Path -Parent $outPath
if (-not [string]::IsNullOrWhiteSpace($outDir)) {
    New-Item -ItemType Directory -Path $outDir -Force | Out-Null
}
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($outPath, $json + "`n", $utf8NoBom)

Write-Host "清单：$outPath"
Write-Host "签名公钥（应等于 src/core/updater.rs 的 UPDATE_PUBKEY_HEX）：$publicKey"
Write-Host "签名：$signature"
