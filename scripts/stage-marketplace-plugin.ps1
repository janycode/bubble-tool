# 为官方插件生成集市发布产物：打包 zip、计算校验值并回写集市仓库的 index.json 条目。
#
# 在 bubble-tool 仓库根目录执行（集市仓库需已克隆到本地）：
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\stage-marketplace-plugin.ps1 `
#       -PluginId nacos.monitor -MarketplaceRepoPath ..\bubble-tool-marketplace
#
# 脚本只做「准备」：不签名、不推送、不创建 Release。产出后按 docs/marketplace-release-runbook.md
# §2 的 2/4/5/6 步完成发布（gh release create → sign-marketplace-index.ps1 → 提交两个文件）。
# 兼容 Windows PowerShell 5.1；写入 UTF-8 无 BOM + LF。

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$PluginId,
    [string]$Version = '',
    [string]$MarketplaceRepoPath = '..',
    [string]$DistPath = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Resolve-FromWorkingDirectory([string]$Path) {
    if ([System.IO.Path]::IsPathRooted($Path)) { return $Path }
    return (Join-Path (Get-Location).Path $Path)
}

$repoRoot = (Get-Location).Path
$officialRoot = Join-Path $repoRoot 'plugins\official'
if (-not (Test-Path -LiteralPath $officialRoot -PathType Container)) {
    throw "未找到 $officialRoot"
}

# 包目录发现规则与 src/core/plugins/seed.rs 一致：直接含 manifest.json，或一层子目录下。
$packageDir = $null
foreach ($dir in Get-ChildItem -LiteralPath $officialRoot -Directory) {
    if ((Test-Path -LiteralPath (Join-Path $dir.FullName 'manifest.json') -PathType Leaf) -and
        (Get-Content -LiteralPath (Join-Path $dir.FullName 'manifest.json') -Raw -Encoding UTF8 | ConvertFrom-Json).id -eq $PluginId) {
        $packageDir = $dir.FullName
        break
    }
    foreach ($child in Get-ChildItem -LiteralPath $dir.FullName -Directory -ErrorAction SilentlyContinue) {
        $candidate = Join-Path $child.FullName 'manifest.json'
        if ((Test-Path -LiteralPath $candidate -PathType Leaf) -and
            (Get-Content -LiteralPath $candidate -Raw -Encoding UTF8 | ConvertFrom-Json).id -eq $PluginId) {
            $packageDir = $child.FullName
            break
        }
    }
    if ($packageDir) { break }
}
if (-not $packageDir) {
    throw "在 $officialRoot 下找不到 id 为 $PluginId 的官方包"
}

$manifest = Get-Content -LiteralPath (Join-Path $packageDir 'manifest.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if (-not $Version) { $Version = [string]$manifest.version }
if ("$($manifest.version)" -ne $Version) {
    throw "清单版本 $($manifest.version) 与 -Version $Version 不一致"
}

$marketRoot = Resolve-FromWorkingDirectory $MarketplaceRepoPath
$indexPath = Join-Path $marketRoot 'index.json'
if (-not (Test-Path -LiteralPath $indexPath -PathType Leaf)) {
    throw "未找到集市索引 $indexPath；请先克隆 bubble-tool-marketplace 仓库"
}
$distDir = if ($DistPath) { Resolve-FromWorkingDirectory $DistPath } else { Join-Path $marketRoot 'dist' }
New-Item -ItemType Directory -Force -Path $distDir | Out-Null
$zipPath = Join-Path $distDir "$PluginId-$Version.zip"
if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
Compress-Archive -Path (Join-Path $packageDir '*') -DestinationPath $zipPath -CompressionLevel Optimal

$zip = Get-Item -LiteralPath $zipPath
$sha = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$size = $zip.Length
$methods = @($manifest.permissions.http.methods | Where-Object { $_ -in @('GET', 'POST', 'PUT') } | Sort-Object -Unique)

$index = Get-Content -LiteralPath $indexPath -Raw -Encoding UTF8 | ConvertFrom-Json
$entry = $index.plugins | Where-Object { $_.id -eq $PluginId }
if (-not $entry) {
    $entry = [pscustomobject]@{
        id = $PluginId
        kind = [string]$manifest.kind
        name = [string]$manifest.name
        summary = [string]$manifest.description
        version = $Version
        apiVersion = [int]$manifest.apiVersion
        minAppVersion = [string]$manifest.minAppVersion
        zip = ''
        sha256 = ''
        size = 0
        permissions = [pscustomobject]@{ http = [pscustomobject]@{ hosts = @($manifest.permissions.http.hosts); methods = @() } }
    }
    $index.plugins += $entry
}
$entry.version = $Version
$entry.summary = [string]$manifest.description
if ($entry.PSObject.Properties.Name -notcontains 'category') { $entry | Add-Member -NotePropertyName category -NotePropertyValue ([string]$manifest.category) }
else { $entry.category = [string]$manifest.category }
if ($entry.PSObject.Properties.Name -notcontains 'kind' -or -not $entry.kind) { $entry.kind = [string]$manifest.kind }
$releaseTag = "$PluginId-v$Version"
$entry.zip = "https://github.com/janycode/bubble-tool-marketplace/releases/download/$releaseTag/$PluginId-$Version.zip"
$entry.sha256 = $sha
$entry.size = $size
$entry.permissions.http.hosts = @($manifest.permissions.http.hosts)
$entry.permissions.http.methods = $methods

# 规范化为 LF + 无 BOM：签名覆盖文件原始字节，行尾不一致会导致验签失败。
$json = $index | ConvertTo-Json -Depth 12
[System.IO.File]::WriteAllText($indexPath, ($json -replace "`r`n", "`n"), (New-Object System.Text.UTF8Encoding($false)))

Write-Host "插件包目录：$packageDir"
Write-Host "zip：$zipPath（$size 字节）"
Write-Host "sha256：$sha"
Write-Host "方法：$($methods -join ',')"
Write-Host "已回写索引条目：$indexPath（_release tag: $releaseTag）"
Write-Host '下一步：'
Write-Host "  gh release create $releaseTag `"$zipPath`" --title `"$PluginId $Version`"   # 在集市仓库执行"
Write-Host '  powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-marketplace-index.ps1 -IndexPath <集市仓库>\index.json -SignerPath target\release\bubble-sign.exe'
Write-Host '  提交 index.json 与 index.json.sig（必须同时），再跑 scripts\check-marketplace-sync.ps1 -RequireAll 验证。'
