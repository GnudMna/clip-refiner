# ========================================================================
# Script Name : pnpm.ps1
# Description : Node.js / pnpm コマンドの共通ラッパー (ドットソース用)
# Usage       : . (Join-Path $PSScriptRoot 'pnpm.ps1')
# Requires    : PowerShell 7.0+, Node.js (pnpm)
# ========================================================================

#requires -Version 7.0

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot 'assert.ps1')

# Node.js のディレクトリを PATH に追加する (インストール済みだが PATH 未設定の場合)
function Initialize-NodeJsPath {
    [CmdletBinding()]
    param()

    if (Get-Command node -ErrorAction SilentlyContinue) {
        return
    }

    $candidateDirs = @()

    if ($env:ProgramFiles) {
        $candidateDirs += Join-Path $env:ProgramFiles 'nodejs'
    }

    if (${env:ProgramFiles(x86)}) {
        $candidateDirs += Join-Path ${env:ProgramFiles(x86)} 'nodejs'
    }

    if ($env:LOCALAPPDATA) {
        $candidateDirs += Join-Path $env:LOCALAPPDATA 'Programs\nodejs'
    }

    if ($env:NVM_SYMLINK) {
        $candidateDirs += $env:NVM_SYMLINK
    }

    if ($env:VOLTA_HOME) {
        $candidateDirs += Join-Path $env:VOLTA_HOME 'bin'
    }

    foreach ($dir in $candidateDirs) {
        if (-not $dir) {
            continue
        }

        $nodeExe = Join-Path $dir 'node.exe'
        if (Test-Path -LiteralPath $nodeExe) {
            $env:PATH = "$dir;$env:PATH"
            return
        }
    }
}

# pnpm が利用可能であることを検証する
function Assert-PnpmInstalled {
    [CmdletBinding()]
    param()

    Initialize-NodeJsPath

    if (-not (Get-Command pnpm -ErrorAction SilentlyContinue)) {
        throw @(
            'エラー: pnpm が見つかりません',
            'Node.js と pnpm をインストールしてください: https://pnpm.io/installation'
        ) -join [Environment]::NewLine
    }
}

# Node.js が利用可能であることを検証する
function Assert-NodeInstalled {
    [CmdletBinding()]
    param()

    Initialize-NodeJsPath

    if (-not (Get-Command node -ErrorAction SilentlyContinue)) {
        throw @(
            'エラー: node が見つかりません',
            'Node.js と pnpm をインストールしてください: https://pnpm.io/installation'
        ) -join [Environment]::NewLine
    }

    node --version
    Assert-LastExitCode -CommandLabel 'node --version'
}

# 最後にインストールした時点の依存定義のハッシュを記録するファイル
$script:PnpmInstallStampPath = Join-Path 'node_modules' '.clip-refiner-install-hash'

# インストール結果に影響する入力の SHA-256 を返す
#
# 入力は、pnpm-lock.yaml (なければ package.json)・pnpm-workspace.yaml (allowBuilds など)・
# Node.js のメジャー版 (ネイティブ依存のビルド結果が変わる)
function Get-PnpmDependencyHash {
    [CmdletBinding()]
    param()

    $source = if (Test-Path -LiteralPath 'pnpm-lock.yaml') { 'pnpm-lock.yaml' } else { 'package.json' }
    $parts = @((Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash)

    if (Test-Path -LiteralPath 'pnpm-workspace.yaml') {
        $parts += (Get-FileHash -LiteralPath 'pnpm-workspace.yaml' -Algorithm SHA256).Hash
    }

    Initialize-NodeJsPath
    if (-not (Get-Command node -ErrorAction SilentlyContinue)) {
        throw @(
            'エラー: node が見つかりません',
            'Node.js と pnpm をインストールしてください: https://pnpm.io/installation'
        ) -join [Environment]::NewLine
    }

    $nodeVersion = (node --version)
    Assert-LastExitCode -CommandLabel 'node --version'
    $parts += 'node-major:' + ($nodeVersion.TrimStart('v').Split('.')[0])

    $bytes = [System.Text.Encoding]::UTF8.GetBytes($parts -join '|')
    return [System.BitConverter]::ToString([System.Security.Cryptography.SHA256]::HashData($bytes)).Replace('-', '')
}

# node_modules がない、または前回のインストール後に依存定義 (Get-PnpmDependencyHash の入力) が変わっていれば
# pnpm install --frozen-lockfile で依存関係をインストールする
function Install-PnpmDependenciesIfNeeded {
    [CmdletBinding()]
    param()

    Assert-PnpmInstalled

    $currentHash = Get-PnpmDependencyHash
    if (Test-Path -LiteralPath $script:PnpmInstallStampPath) {
        $installedHash = (Get-Content -LiteralPath $script:PnpmInstallStampPath -Raw).Trim()
        if ($installedHash -eq $currentHash) {
            return
        }
    }

    Write-Host 'pnpm 依存関係をインストールしています...'
    if (Test-Path -LiteralPath 'pnpm-lock.yaml') {
        pnpm install --frozen-lockfile
        Assert-LastExitCode -CommandLabel 'pnpm install --frozen-lockfile'
    }
    else {
        pnpm install
        Assert-LastExitCode -CommandLabel 'pnpm install'
    }

    Set-Content -LiteralPath $script:PnpmInstallStampPath -Value $currentHash -NoNewline
    Write-Host ''
}

# package.json の pnpm script を実行する
function Invoke-PnpmScript {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [string]$Name
    )

    Install-PnpmDependenciesIfNeeded
    pnpm run $Name
    Assert-LastExitCode -CommandLabel "pnpm run $Name"
}

# 設定 / セレクター UI バンドルがソースからの再生成結果と一致することを検証する
#
# `*.bundle.js` は `include_str!` で埋め込むためリポジトリにコミットする。
# ソースだけ更新してバンドルを忘れると配布物の UI が古いままになるため、
# 作業ツリーを書き換えずに再生成結果と比較し、差分があれば失敗させる。
# コミット済みのバンドルとソースの整合は `cargo test` (`tests/flow/ui_bundle.rs`) が Node なしで検証する
function Assert-UiBundlesSynced {
    [CmdletBinding()]
    param()

    Invoke-PnpmScript -Name 'build:ui:check'
}

# ESLint・Prettier 整形チェック・TypeScript 型チェック・未使用 export の検出 (knip)・
# UI ロジックテストのカバレッジの下限の検証を実行する
function Invoke-TypeScriptLintCheck {
    [CmdletBinding()]
    param()

    Assert-UiBundlesSynced
    Invoke-PnpmScript -Name 'lint'
    Invoke-PnpmScript -Name 'format:check'
    Invoke-PnpmScript -Name 'typecheck'
    Invoke-PnpmScript -Name 'knip'
    Invoke-PnpmScript -Name 'test:ui:coverage'
}

# pnpm 依存の既知の脆弱性を監査する (high 以上で失敗する)
#
# low / moderate は失敗にしない。現状の low は markdownlint-cli2 経由の katex (開発専用)。
# `pnpm audit --fix` は markdownlint-cli2 を旧版へ戻すため使わない
function Invoke-PnpmAudit {
    [CmdletBinding()]
    param()

    Invoke-PnpmScript -Name 'audit:deps'
}

# markdownlint で Markdown の書式 (表の書き方など) を検証する
function Invoke-MarkdownLintCheck {
    [CmdletBinding()]
    param()

    Invoke-PnpmScript -Name 'lint:md'
}

# markdownlint で Markdown の自動修正できる違反を直す
function Invoke-MarkdownLintFix {
    [CmdletBinding()]
    param()

    Invoke-PnpmScript -Name 'lint:md:fix'
}

# Prettier で TypeScript などを整形する
function Invoke-TypeScriptFormat {
    [CmdletBinding()]
    param()

    Invoke-PnpmScript -Name 'format'
}
