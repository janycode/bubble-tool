# 气泡工具 Bubble Tool 安装包构建脚本（#31）。
#
# 用法（仓库根目录）：
#   powershell -NoProfile -ExecutionPolicy Bypass -File installer\build.ps1
#   powershell ... -File installer\build.ps1 -SkipBuild          # 复用已有 release 产物
#   powershell ... -File installer\build.ps1 -StageOnly          # 只生成 staging，不调 makensis
#   powershell ... -File installer\build.ps1 -Version 0.2.0      # 覆盖版本（默认读 Cargo.toml）
#   powershell ... -File installer\build.ps1 -MakensisPath "C:\Program Files (x86)\NSIS\makensis.exe"
#
# 产物：
#   target\installer\payload\                      staging（exe + plugins\official + README.txt）
#   target\installer\BubbleTool-Setup-<version>.exe
#
# NSIS 未安装时给出安装指引并以退出码 1 结束；CI 安装方式见 installer/README.md（#32）。

[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$StageOnly,
    [string]$Version,
    [string]$MakensisPath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot '..\scripts\release-common.ps1')

$appVersion = Get-AppVersion -RepoRoot $repoRoot -Override $Version
$numericVersion = Get-NumericVersion -Version $appVersion
Write-Host "气泡工具 Bubble Tool $appVersion（NSIS 每用户安装包）"

if (-not $SkipBuild) {
    Invoke-CargoReleaseBuild -RepoRoot $repoRoot
}

$payload = New-InstallerPayload -RepoRoot $repoRoot -Version $appVersion
Write-Host "staging：$payload"

if ($StageOnly) {
    Write-Host '已跳过 NSIS（-StageOnly），staging 可直接用于便携包或检查目录结构。'
    exit 0
}

$makensis = Resolve-Makensis -ExplicitPath $MakensisPath
if (-not $makensis) {
    Write-MakensisHint
    exit 1
}

$outputDir = Join-Path $repoRoot 'target\installer'
New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
$outputFile = Join-Path $outputDir ("BubbleTool-Setup-{0}.exe" -f $appVersion)
if (Test-Path -LiteralPath $outputFile) {
    Remove-Item -LiteralPath $outputFile -Force
}

$makensisArgs = @(
    '/V2',
    ("/DAPP_VERSION={0}" -f $appVersion),
    ("/DAPP_VERSION4={0}" -f $numericVersion),
    ("/DSOURCE_EXE={0}" -f (Join-Path $repoRoot 'target\release\BubbleTool.exe')),
    ("/DSTAGING_DIR={0}" -f $payload),
    ("/DOUTPUT_FILE={0}" -f $outputFile)
)
$icon = Join-Path $repoRoot 'assets\bubbletool.ico'
if (Test-Path -LiteralPath $icon) {
    $makensisArgs += ("/DAPP_ICON={0}" -f $icon)
}

$scriptPath = Join-Path $PSScriptRoot 'BubbleTool.nsi'
Write-Host "makensis：$makensis"
& $makensis @makensisArgs $scriptPath
if ($LASTEXITCODE -ne 0) {
    throw "makensis 失败（退出码 $LASTEXITCODE）"
}
if (-not (Test-Path -LiteralPath $outputFile)) {
    throw "makensis 成功返回但未生成 $outputFile"
}

$info = Get-Item -LiteralPath $outputFile
Write-Host ("安装包：{0}（{1:N1} MB）" -f $info.FullName, ($info.Length / 1MB))
