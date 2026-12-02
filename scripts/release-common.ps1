# 发布打包公共函数（#31）：installer/build.ps1 与 scripts/package-portable.ps1 复用。
# 兼容 Windows PowerShell 5.1（不使用 PS7 语法）。

Set-StrictMode -Version Latest

function Get-AppVersion {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$RepoRoot,
        [string]$Override
    )

    if (-not [string]::IsNullOrWhiteSpace($Override)) {
        $value = $Override.Trim()
        if ($value.StartsWith('v') -or $value.StartsWith('V')) {
            $value = $value.Substring(1)
        }
        if ([string]::IsNullOrWhiteSpace($value)) {
            throw "版本号不能为空"
        }
        return $value
    }

    $cargoToml = Join-Path $RepoRoot 'Cargo.toml'
    if (-not (Test-Path -LiteralPath $cargoToml)) {
        throw "未找到 $cargoToml"
    }
    $match = Select-String -LiteralPath $cargoToml -Pattern '^\s*version\s*=\s*"([^"]+)"' |
        Select-Object -First 1
    if (-not $match) {
        throw "无法从 $cargoToml 读取 [package] version"
    }
    return $match.Matches[0].Groups[1].Value
}

# NSIS VIProductVersion 只接受四段纯数字版本号。
function Get-NumericVersion {
    [CmdletBinding()]
    param([Parameter(Mandatory = $true)][string]$Version)

    $core = ($Version.Trim() -split '[-+]', 2)[0]
    $core = $core.TrimStart('v', 'V')
    $parts = @()
    foreach ($raw in @($core -split '\.')) {
        if ($parts.Count -ge 4) {
            break
        }
        $number = 0
        if ($raw -match '^\d+$') {
            $number = [int]$raw
        }
        if ($number -gt 65535) {
            $number = 65535
        }
        $parts += $number
    }
    while ($parts.Count -lt 4) {
        $parts += 0
    }
    return ($parts -join '.')
}

function Invoke-CargoReleaseBuild {
    [CmdletBinding()]
    param([Parameter(Mandatory = $true)][string]$RepoRoot)

    $cargo = Get-Command cargo -ErrorAction SilentlyContinue
    if (-not $cargo) {
        throw "未找到 cargo：请先安装 Rust（MSVC x64 工具链）并加入 PATH"
    }
    Push-Location -LiteralPath $RepoRoot
    try {
        Write-Host "cargo build --release --locked"
        & $cargo.Source build --release --locked
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release --locked 失败（退出码 $LASTEXITCODE）"
        }
    }
    finally {
        Pop-Location
    }
}

# staging 结构（NSIS 与便携 zip 共用）：
#   target\installer\payload\
#   ├─ BubbleTool.exe
#   ├─ README.txt
#   └─ plugins\official\<官方包>...
function New-InstallerPayload {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$RepoRoot,
        [Parameter(Mandatory = $true)][string]$Version
    )

    $exe = Join-Path $RepoRoot 'target\release\BubbleTool.exe'
    if (-not (Test-Path -LiteralPath $exe)) {
        throw "未找到 $exe；请先 cargo build --release（或去掉 -SkipBuild）"
    }
    $plugins = Join-Path $RepoRoot 'plugins\official'
    if (-not (Test-Path -LiteralPath $plugins)) {
        throw "未找到官方插件目录 $plugins"
    }
    $usage = Join-Path $RepoRoot 'installer\usage.txt'
    if (-not (Test-Path -LiteralPath $usage)) {
        throw "未找到随包使用说明 $usage"
    }

    $payload = Join-Path $RepoRoot 'target\installer\payload'
    if (Test-Path -LiteralPath $payload) {
        Remove-Item -LiteralPath $payload -Recurse -Force
    }
    New-Item -ItemType Directory -Path $payload -Force | Out-Null

    Copy-Item -LiteralPath $exe -Destination (Join-Path $payload 'BubbleTool.exe') -Force

    $payloadPlugins = Join-Path $payload 'plugins\official'
    New-Item -ItemType Directory -Path $payloadPlugins -Force | Out-Null
    Copy-Item -Path (Join-Path $plugins '*') -Destination $payloadPlugins -Recurse -Force

    $manifests = @(Get-ChildItem -LiteralPath $payloadPlugins -Filter 'manifest.json' -Recurse -File)
    if ($manifests.Count -eq 0) {
        throw "官方插件 staging 为空（$payloadPlugins 下没有 manifest.json）"
    }

    $readme = (Get-Content -LiteralPath $usage -Raw -Encoding UTF8).Replace('{{VERSION}}', $Version)
    # 统一为 CRLF，便于 Windows 记事本/写字板直接阅读。
    $readme = $readme.Replace("`r`n", "`n").Replace("`n", "`r`n")
    Set-Content -LiteralPath (Join-Path $payload 'README.txt') -Value $readme -Encoding UTF8

    return $payload
}

function Resolve-Makensis {
    [CmdletBinding()]
    param([string]$ExplicitPath)

    if (-not [string]::IsNullOrWhiteSpace($ExplicitPath)) {
        if (-not (Test-Path -LiteralPath $ExplicitPath)) {
            throw "指定的 makensis 不存在：$ExplicitPath"
        }
        return (Resolve-Path -LiteralPath $ExplicitPath).Path
    }

    $command = Get-Command makensis.exe -ErrorAction SilentlyContinue
    if (-not $command) {
        $command = Get-Command makensis -ErrorAction SilentlyContinue
    }
    if ($command) {
        return $command.Source
    }

    $candidates = @()
    foreach ($root in @($env:ProgramFiles, ${env:ProgramFiles(x86)})) {
        if (-not [string]::IsNullOrWhiteSpace($root)) {
            $candidates += (Join-Path $root 'NSIS\makensis.exe')
        }
    }
    if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        $candidates += (Join-Path $env:LOCALAPPDATA 'Programs\NSIS\makensis.exe')
    }
    if (-not [string]::IsNullOrWhiteSpace($env:ChocolateyInstall)) {
        $candidates += (Join-Path $env:ChocolateyInstall 'bin\makensis.exe')
    }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }
    return $null
}

function Write-MakensisHint {
    Write-Host ''
    Write-Host '未找到 makensis（需要 NSIS 3.x）。任选一种方式安装后重试：' -ForegroundColor Yellow
    Write-Host '  winget install --id NSIS.NSIS -e'
    Write-Host '  choco install nsis -y'
    Write-Host '  或从 https://nsis.sourceforge.io/Download 下载安装'
    Write-Host '也可以用 -MakensisPath 指定 makensis.exe 的绝对路径。'
    Write-Host 'CI（#32）需在 Windows runner 上预装 NSIS 3.x；详见 installer/README.md。'
}
