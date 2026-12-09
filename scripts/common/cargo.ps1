# ========================================================================
# Script Name : cargo.ps1
# Description : Cargo コマンドの共通ラッパー (fmt / clippy / test / llvm-cov)
# Usage       : . (Join-Path $PSScriptRoot 'cargo.ps1')
# Requires    : PowerShell 7.0+, Rust / Cargo
#               Invoke-CargoLlvmCov は cargo-llvm-cov と llvm-tools-preview も必要
# ========================================================================

#requires -Version 7.0

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot 'assert.ps1')
. (Join-Path $PSScriptRoot 'windows-target.ps1')

$script:CargoTestFeatures = 'test-helpers'

# fmt 以外は --locked で実行し、Cargo.lock の更新漏れをエラーにする

# リンカーがライブラリを開けない一過性の失敗 (LNK1104) のときだけ 1 回再実行する
#
# 並列リンク中に `msvcrt.lib` などを開けず失敗することがある (ウイルス対策ソフトのスキャンによるロックと推定)。
# 再実行ではビルド済みの成果物を再利用し、失敗したバイナリだけをリンクし直す。
# 判定のため出力を行単位で中継するので、cargo の進捗バーと色は出ない
function Invoke-CargoWithLinkRetry {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [string[]]$CargoArgs,

        [Parameter(Mandatory = $true)]
        [string]$CommandLabel
    )

    $maxAttempts = 2
    for ($attempt = 1; $attempt -le $maxAttempts; $attempt++) {
        $linkFileLocked = $false
        cargo @CargoArgs 2>&1 | ForEach-Object {
            $line = "$_"
            Write-Host $line
            if ($line -match '\bLNK1104\b') {
                $linkFileLocked = $true
            }
        }

        if ($LASTEXITCODE -eq 0 -or -not $linkFileLocked -or $attempt -eq $maxAttempts) {
            break
        }

        Write-Host ''
        Write-Host "note: リンカーがファイルを開けなかったため (LNK1104) $CommandLabel を再実行します"
        Write-Host ''
    }
    Assert-LastExitCode -CommandLabel $CommandLabel
}

# rustfmt でコードを整形する
function Invoke-CargoFmt {
    [CmdletBinding()]
    param()

    cargo fmt
    Assert-LastExitCode -CommandLabel 'cargo fmt'
}

# rustfmt による整形差分がないことを検証する
function Invoke-CargoFmtCheck {
    [CmdletBinding()]
    param()

    cargo fmt --check
    Assert-LastExitCode -CommandLabel 'cargo fmt --check'
}

# Clippy を実行する
function Invoke-CargoClippy {
    [CmdletBinding()]
    param()

    cargo clippy --locked --all-targets --features $script:CargoTestFeatures -- -D warnings
    Assert-LastExitCode -CommandLabel 'cargo clippy'

    cargo clippy --locked -p clip-refiner-core --no-default-features --all-targets --features test-helpers -- -D warnings
    Assert-LastExitCode -CommandLabel 'cargo clippy -p clip-refiner-core --no-default-features'
}

# rustdoc の警告 (壊れた intra-doc リンクなど) をエラーとして API ドキュメントを生成する
function Invoke-CargoDoc {
    [CmdletBinding()]
    param()

    $previous = $env:RUSTDOCFLAGS
    $env:RUSTDOCFLAGS = '-D warnings'
    try {
        cargo doc --locked --workspace --no-deps --features $script:CargoTestFeatures
        Assert-LastExitCode -CommandLabel 'cargo doc'

        cargo doc --locked -p clip-refiner-core --no-default-features --no-deps
        Assert-LastExitCode -CommandLabel 'cargo doc -p clip-refiner-core --no-default-features'
    }
    finally {
        $env:RUSTDOCFLAGS = $previous
    }
}

# テストを実行する
function Invoke-CargoTest {
    [CmdletBinding()]
    param(
        [switch]$IncludeDocTests
    )

    # cargo-nextest があれば使う (テストを並列に走らせて速い)。無ければ cargo test に戻る。
    # nextest は doctests を実行しないため、doctests は下の Invoke-CargoDocTest が担う
    $runner = @(if (Get-Command cargo-nextest -ErrorAction SilentlyContinue) { 'nextest'; 'run' } else { 'test' })
    $label = "cargo $($runner -join ' ')"

    Invoke-CargoWithLinkRetry -CommandLabel $label -CargoArgs (
        $runner + @('--locked', '--all-targets', '--features', $script:CargoTestFeatures)
    )

    Invoke-CargoWithLinkRetry -CommandLabel "$label -p clip-refiner-core --no-default-features" -CargoArgs (
        $runner + @('--locked', '-p', 'clip-refiner-core', '--no-default-features', '--all-targets', '--features', 'test-helpers')
    )

    if ($IncludeDocTests) {
        Invoke-CargoDocTest
    }
}

# 実機のグローバルホットキーを登録する `#[ignore]` 付きテストを実行する
#
# 常駐中の ClipRefiner や他アプリが同じキーを使っていると失敗するため、通常のテストには含めない。
# リリース前に release.ps1 が呼び、`FakeRegistrar` と実際の OS 登録の挙動のずれを検出する
function Invoke-CargoIgnoredTest {
    [CmdletBinding()]
    param()

    Invoke-CargoWithLinkRetry -CommandLabel 'cargo test -- --ignored' -CargoArgs @(
        'test', '--locked', '-p', 'clip-refiner', '--lib', '--features', $script:CargoTestFeatures,
        '--', '--ignored'
    )
}

# doctests を実行する
function Invoke-CargoDocTest {
    [CmdletBinding()]
    param()

    Invoke-CargoWithLinkRetry -CommandLabel 'cargo test --doc' -CargoArgs @(
        'test', '--locked', '--doc', '--features', $script:CargoTestFeatures
    )
}

# ベンチマーク (criterion) を実行し、基準との比較で悪化したベンチ名を返す
#
# -SaveBaseline は結果を指定名の基準として保存し、-Baseline は保存済みの基準と比較する。
# 計測値はマシン負荷でぶれるため、悪化の判定は目安として扱う (終了コードには反映しない)
function Invoke-CargoBench {
    [CmdletBinding()]
    param(
        [string]$SaveBaseline,
        [string]$Baseline,
        [string]$Filter
    )

    $benchArgs = @('bench', '-p', 'clip-refiner-core', '--bench', 'transforms')
    $criterionArgs = @()
    if ($Filter) {
        $criterionArgs += $Filter
    }
    if ($SaveBaseline) {
        $criterionArgs += @('--save-baseline', $SaveBaseline)
    }
    if ($Baseline) {
        $criterionArgs += @('--baseline', $Baseline)
    }
    if ($criterionArgs.Count -gt 0) {
        $benchArgs += '--'
        $benchArgs += $criterionArgs
    }

    $regressed = [System.Collections.Generic.List[string]]::new()
    $current = ''
    cargo @benchArgs | ForEach-Object {
        Write-Host $_
        # ベンチ名は単独行か `time:` と同じ行の先頭に出る
        if ($_ -match '^(\S+/\d+)(\s|$)') {
            $current = $Matches[1]
        }
        if ($_ -match 'Performance has regressed') {
            $regressed.Add($current)
        }
    }
    Assert-LastExitCode -CommandLabel 'cargo bench'

    return $regressed.ToArray()
}

# デバッグバイナリをビルドする (E2E 用など)
#
# 対象と feature を `cargo test` と揃え、互いのビルド結果を無効にし合わないようにする。
# `-p clip-refiner` だけでは dev-dependencies の feature が統合されず、依存クレートの構成がずれる
function Invoke-CargoBuild {
    [CmdletBinding()]
    param()

    Invoke-CargoWithLinkRetry -CommandLabel 'cargo build --all-targets' -CargoArgs @(
        'build', '--locked', '--all-targets', '--features', $script:CargoTestFeatures
    )
}

# cargo-llvm-cov と llvm-tools-preview が使えることを検証する
function Assert-CargoLlvmCovReady {
    [CmdletBinding()]
    param()

    if (-not (Get-Command cargo-llvm-cov -ErrorAction SilentlyContinue)) {
        throw @(
            'エラー: cargo-llvm-cov が見つかりません',
            'インストール: cargo install cargo-llvm-cov --locked',
            'あわせて: rustup component add llvm-tools-preview'
        ) -join [Environment]::NewLine
    }

    $installed = rustup component list --installed 2>$null
    Assert-LastExitCode -CommandLabel 'rustup component list --installed'
    $hasLlvmTools = $installed | Where-Object {
        $_ -match '^llvm-tools(-preview)?(-|$)'
    }
    if (-not $hasLlvmTools) {
        throw @(
            'エラー: rustup の llvm-tools-preview が未インストールです',
            'インストール: rustup component add llvm-tools-preview'
        ) -join [Environment]::NewLine
    }
}

# カバレッジの下限 (%)。cargo-llvm-cov は全体の合計でのみ判定する。
# 実測 (2026-11: 行 85% / 関数 87% / 領域 85%) より約 5 ポイント緩く置き、逆行だけを検出する。
# 実測が上がったら引き上げる (docs/dev/testing.md の「Rust カバレッジ」も更新する)
$script:CoverageFailUnderLines = 80
$script:CoverageFailUnderFunctions = 82
$script:CoverageFailUnderRegions = 80

# テストをカバレッジ計測付きで実行し、レポートを出力する
#
# 既定は端末向けテキスト要約。統合テスト・test_helpers・*_tests.rs は集計から除外する。
# doctests は cargo-llvm-cov では不安定のため含めない (呼び出し側で別途実行する)
function Invoke-CargoLlvmCov {
    [CmdletBinding()]
    param(
        [switch]$Html,
        [switch]$Open
    )

    Assert-CargoLlvmCovReady

    # 本番コードの厚みを見るため、テスト専用パスを除外する
    $ignoreFilenameRegex = '(^|[/\\])(tests|test_helpers)([/\\]|$)|[/\\][^/\\]*_tests\.rs$|[/\\]tests\.rs$'

    $llvmCovArgs = @(
        'llvm-cov',
        '--locked',
        '--all-targets',
        '--features', $script:CargoTestFeatures,
        '--ignore-filename-regex', $ignoreFilenameRegex,
        '--fail-under-lines', $script:CoverageFailUnderLines,
        '--fail-under-functions', $script:CoverageFailUnderFunctions,
        '--fail-under-regions', $script:CoverageFailUnderRegions
    )

    if ($Open) {
        $llvmCovArgs += '--open'
    }
    elseif ($Html) {
        $llvmCovArgs += '--html'
    }

    Invoke-CargoWithLinkRetry -CargoArgs $llvmCovArgs -CommandLabel 'cargo llvm-cov'

    if ($Open -or $Html) {
        $targetRoot = Get-CargoTargetDirectory -ProjectRoot (Get-Location).Path
        $reportPath = Join-Path $targetRoot 'llvm-cov\html\index.html'
        if (Test-Path -LiteralPath $reportPath) {
            Write-Host "HTML レポート: $reportPath"
        }
    }
}
