# 校验远程集市索引与本仓库官方插件清单同步（防「改了清单忘了发布」）。
#
# 在 bubble-tool 仓库根目录执行：
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\check-marketplace-sync.ps1
#   powershell ... -IndexUrl https://raw.githubusercontent.com/janycode/bubble-tool-marketplace/main/index.json
#   powershell ... -RequireAll   # 本地有而索引没有的插件也判为失败（发布前推荐）
#
# 判定规则：
#   - 同名插件：索引 version 必须 >= 官方清单 version；低于即失败（本次 nacos 1.1.1 事故形态）。
#   - 同名插件：permissions.http.methods 对齐（官方清单里的 PUT 等集市不支持的方法忽略）。
#   - 本地有、索引无：默认告警；加 -RequireAll 后失败。
#   - 索引有、本地无：仅提示（可能已下架或不在随包范围）。
# 退出码非零表示存在需要处理的落后项；兼容 Windows PowerShell 5.1。

[CmdletBinding()]
param(
    [string]$IndexUrl = '',
    [string]$OfficialRoot = 'plugins\official',
    [switch]$RequireAll,
    [string]$CacheBust = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($IndexUrl)) {
    $IndexUrl = $env:BUBBLETOOL_MARKETPLACE_URL
}
if ([string]::IsNullOrWhiteSpace($IndexUrl)) {
    $IndexUrl = 'https://raw.githubusercontent.com/janycode/bubble-tool-marketplace/main/index.json'
}
if ($CacheBust) {
    $separator = if ($IndexUrl -match '\?') { '&' } else { '?' }
    $IndexUrl = "$IndexUrl${separator}cachebust=$CacheBust"
}

function Resolve-FromWorkingDirectory([string]$Path) {
    if ([System.IO.Path]::IsPathRooted($Path)) { return $Path }
    return (Join-Path (Get-Location).Path $Path)
}

$officialRootFull = Resolve-FromWorkingDirectory $OfficialRoot
if (-not (Test-Path -LiteralPath $officialRootFull -PathType Container)) {
    throw "未找到官方插件目录 $officialRootFull"
}

# 官方包发现规则与 src/core/plugins/seed.rs 的 discover_package_dirs 保持一致：
# 直接含 manifest.json 的目录，或一层子目录下的包（如 weather/open-meteo）。
$manifests = @()
foreach ($dir in Get-ChildItem -LiteralPath $officialRootFull -Directory) {
    if (Test-Path -LiteralPath (Join-Path $dir.FullName 'manifest.json') -PathType Leaf) {
        $manifests += (Join-Path $dir.FullName 'manifest.json')
        continue
    }
    foreach ($child in Get-ChildItem -LiteralPath $dir.FullName -Directory -ErrorAction SilentlyContinue) {
        if (Test-Path -LiteralPath (Join-Path $child.FullName 'manifest.json') -PathType Leaf) {
            $manifests += (Join-Path $child.FullName 'manifest.json')
        }
    }
}
if ($manifests.Count -eq 0) {
    throw "在 $officialRootFull 下没有发现任何官方插件清单"
}

$official = @{}
foreach ($manifestPath in ($manifests | Sort-Object)) {
    $manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
    # 与客户端索引校验口径一致：允许 GET/POST/PUT，且必须与包内 manifest 完全一致。
    $methods = @($manifest.permissions.http.methods | ForEach-Object { $_.ToUpperInvariant() } |
        Where-Object { $_ -in @('GET', 'POST', 'PUT') } | Sort-Object -Unique)
    $official[$manifest.id] = [pscustomobject]@{
        Version = [string]$manifest.version
        Methods = $methods
        Path    = $manifestPath
    }
}

Write-Host "拉取集市索引：$IndexUrl"
$index = Invoke-RestMethod -Uri $IndexUrl -Headers @{ 'Cache-Control' = 'no-cache' }
$entries = @{}
foreach ($entry in $index.plugins) {
    $entries[$entry.id] = [pscustomobject]@{
        Version = [string]$entry.version
        Methods = @($entry.permissions.http.methods | Sort-Object -Unique)
    }
}

function Compare-VersionText([string]$left, [string]$right) {
    # 返回 1（左新）、0（相等）、-1（左旧）；无法解析时按字符串比较，避免误报。
    $l = @($left.Split('.') | ForEach-Object { if ($_ -match '^\d+$') { [int]$_ } else { $null } })
    $r = @($right.Split('.') | ForEach-Object { if ($_ -match '^\d+$') { [int]$_ } else { $null } })
    if ($l.Count -eq $r.Count -and -not ($l -contains $null) -and -not ($r -contains $null)) {
        for ($i = 0; $i -lt $l.Count; $i++) {
            if ($l[$i] -gt $r[$i]) { return 1 }
            if ($l[$i] -lt $r[$i]) { return -1 }
        }
        return 0
    }
    if ($left -eq $right) { return 0 }
    return 2
}

$failures = [System.Collections.Generic.List[string]]::new()
$warnings = [System.Collections.Generic.List[string]]::new()
$okCount = 0

foreach ($id in ($official.Keys | Sort-Object)) {
    $local = $official[$id]
    if (-not $entries.ContainsKey($id)) {
        $warnings.Add("未发布：$id 本地 $($local.Version)，索引中没有该条目（$($local.Path)）")
        continue
    }
    $remote = $entries[$id]
    $cmp = Compare-VersionText $local.Version $remote.Version
    if ($cmp -eq 2) {
        $warnings.Add("版本号无法解析，请人工核对：$id 本地 $($local.Version) / 索引 $($remote.Version)")
        continue
    }
    if ($cmp -gt 0) {
        $failures.Add("版本落后：$id 本地 $($local.Version)，索引 $($remote.Version) —— 需发布后回写索引")
        continue
    }
    $missingMethods = @($local.Methods | Where-Object { $remote.Methods -notcontains $_ })
    if ($missingMethods.Count -gt 0) {
        $failures.Add("权限落后：$id 本地方法 [$($local.Methods -join ',')]，索引 [$($remote.Methods -join ',')] 缺少 $($missingMethods -join ',')")
        continue
    }
    $okCount++
}

foreach ($id in ($entries.Keys | Sort-Object)) {
    if (-not $official.ContainsKey($id)) {
        $warnings.Add("索引独有：$id $($entries[$id].Version)（本地官方目录没有该包，确认是否已下架）")
    }
}

Write-Host ''
Write-Host ("同步正常 {0} 项" -f $okCount)
foreach ($message in $warnings) { Write-Host "  [警告] $message" }
foreach ($message in $failures) { Write-Host "  [失败] $message" -ForegroundColor Red }

if ($failures.Count -gt 0) {
    Write-Host ("`n集市索引落后于官方清单 {0} 项；按 docs/marketplace-release-runbook.md §2 发布并回写索引。" -f $failures.Count)
    exit 1
}
$unpublished = @($warnings | Where-Object { $_ -like '未发布：*' })
if ($RequireAll -and $unpublished.Count -gt 0) {
    Write-Host ("`n-RequireAll：{0} 个本地插件尚未发布到集市。" -f $unpublished.Count)
    exit 1
}
Write-Host '`n集市索引与官方清单同步检查通过。'
exit 0
