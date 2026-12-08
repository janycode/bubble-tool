# 发布校验：打 tag 前检查 + 发布后验证（docs/release-keys.md）。
#
# 用法（仓库根目录）：
#   # 打 tag 前：校验版本/标签/内嵌公钥，可选比对 APP_SIGNING_KEY
#   powershell -File scripts\verify-release.ps1 -PreTag -Version 0.1.7
#   # 发布后：拉取 latest.json，复验签名与资产 SHA256/大小
#   powershell -File scripts\verify-release.ps1 -Version 0.1.7
#   # 本地演练：指向本地清单与资产（配合本地 HTTP 服务）
#   powershell -File scripts\verify-release.ps1 -Version 0.1.7 `
#       -ManifestUrl http://127.0.0.1:8799/latest.json
#
# 发布流水线见 .github/workflows/release.yml；协议见 docs/plugin-protocol.md §10。

[CmdletBinding()]
param(
    [string]$Version,
    [string]$Repo = 'janycode/bubble-tool',
    [string]$ManifestUrl,
    [switch]$PreTag,
    [switch]$SkipAsset
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$signer = Join-Path $repoRoot 'target\release\bubble-sign.exe'

function Get-CargoVersion {
    $match = Select-String -LiteralPath (Join-Path $repoRoot 'Cargo.toml') `
        -Pattern '^\s*version\s*=\s*"([^"]+)"' | Select-Object -First 1
    if (-not $match) { throw '无法从 Cargo.toml 读取 [package] version' }
    return $match.Matches[0].Groups[1].Value
}

function Get-EmbeddedPubkey {
    $updater = Get-Content -LiteralPath (Join-Path $repoRoot 'src\core\updater.rs') -Raw
    if ($updater -notmatch 'pub const UPDATE_PUBKEY_HEX: &str =\s*"([0-9a-fA-F]{64})"') {
        throw '无法从 src\core\updater.rs 读取 UPDATE_PUBKEY_HEX'
    }
    return $Matches[1].ToLowerInvariant()
}

function Assert-ManifestSignature {
    param(
        [Parameter(Mandatory = $true)]$Manifest,
        [Parameter(Mandatory = $true)][string]$Pubkey
    )
    $canonical = '{0}|{1}|{2}' -f $Manifest.version, $Manifest.asset.sha256, $Manifest.channel
    & $signer verify-string --pubkey $Pubkey -- $canonical $Manifest.signature | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "latest.json 签名校验失败：$canonical" }
    return $canonical
}

# 1) 版本号
if ([string]::IsNullOrWhiteSpace($Version)) { $Version = Get-CargoVersion }
if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "版本号必须是三段式 semver：$Version" }

# 2) 内嵌公钥（客户端唯一信任锚）
$pubkey = Get-EmbeddedPubkey
if ($pubkey -eq ('0' * 64)) { throw 'UPDATE_PUBKEY_HEX 仍是占位值：按 docs/release-keys.md §3 替换后再发布' }

# 3) 打 tag 前检查
if ($PreTag) {
    Write-Host "标签：v$Version（将以此打 tag）"
    Write-Host "内嵌公钥：$pubkey"
    if (-not [string]::IsNullOrWhiteSpace($env:APP_SIGNING_KEY)) {
        if (-not (Test-Path -LiteralPath $signer -PathType Leaf)) {
            throw "缺少签名工具 $signer：先 cargo build --release --locked --bin bubble-sign"
        }
        $derived = (& $signer pubkey --key $env:APP_SIGNING_KEY --format hex | Out-String).Trim()
        if ($LASTEXITCODE -ne 0 -or $derived -notmatch '^[0-9a-f]{64}$') {
            throw 'APP_SIGNING_KEY 无法解析：应为 32 字节 ed25519 种子（hex 64 位或 base64）'
        }
        if ($derived.ToLowerInvariant() -ne $pubkey) {
            throw "APP_SIGNING_KEY 公钥 $derived 与内嵌 UPDATE_PUBKEY_HEX $pubkey 不一致：应用会拒绝清单"
        }
        Write-Host 'Secret 公钥与内嵌公钥一致'
    } else {
        Write-Host '未设置 APP_SIGNING_KEY，跳过 Secret 比对（CI 仍会校验）'
    }
    Write-Host '打 tag 前检查通过'
    return
}

# 4) 发布后验证
if ([string]::IsNullOrWhiteSpace($ManifestUrl)) {
    $ManifestUrl = "https://github.com/$Repo/releases/latest/download/latest.json"
}
Write-Host "清单：$ManifestUrl"
$manifestPath = Join-Path $env:TEMP 'bubbletool-verify-latest.json'
Invoke-WebRequest -Uri $ManifestUrl -OutFile $manifestPath -UseBasicParsing -TimeoutSec 30
$manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8 | ConvertFrom-Json

if ($manifest.version -ne $Version) {
    throw "清单版本 $($manifest.version) 与发布版本 $Version 不一致"
}
$canonical = Assert-ManifestSignature -Manifest $manifest -Pubkey $pubkey
Write-Host "签名有效：$canonical"

if (-not $SkipAsset) {
    $assetPath = Join-Path $env:TEMP 'bubbletool-verify-asset.exe'
    Write-Host "资产：$($manifest.asset.url)"
    Invoke-WebRequest -Uri $manifest.asset.url -OutFile $assetPath -UseBasicParsing -TimeoutSec 300
    $size = (Get-Item -LiteralPath $assetPath).Length
    if ($size -ne $manifest.asset.size) {
        throw "资产大小不符：实际 $size，清单 $($manifest.asset.size)"
    }
    $hash = (Get-FileHash -LiteralPath $assetPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($hash -ne $manifest.asset.sha256.ToLowerInvariant()) {
        throw "资产 SHA256 不符：实际 $hash，清单 $($manifest.asset.sha256)"
    }
    Write-Host "资产校验通过：$size 字节，SHA256 $hash"
}

Write-Host '发布验证通过'
