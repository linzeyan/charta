# charta — the Windows counterpart of the Makefile: Windows ships without make,
# so the same targets live here under the same names. Keep the two in step; CI runs
# `make.ps1 test` on Windows, and LINT_RUST is read from the Makefile, not copied.
#
#   .\make.ps1 test       run Rust and Go tests
#   .\make.ps1 lint       same lint and format checks as the Makefile
#   .\make.ps1 run-gpui   open the gpui gallery
#
# The targets that run bash scripts (test-conformance, test-web, site, gallery) and
# check, which needs them, are Makefile-only.
#
# Windows PowerShell blocks scripts by default; once per machine:
#   Set-ExecutionPolicy -Scope CurrentUser RemoteSigned
# Written for Windows PowerShell 5.1, so no PowerShell 7-only syntax.

param(
    [Parameter(Position = 0)][string]$Target = 'help'
)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$LintRust = (Select-String -Path (Join-Path $PSScriptRoot 'Makefile') -Pattern '^LINT_RUST\s*:=\s*(\S+)').Matches[0].Groups[1].Value

if (-not $env:CARGO_PROFILE_RELEASE_LTO) { $env:CARGO_PROFILE_RELEASE_LTO = 'false' }
if (-not $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS) { $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '16' }

$Targets = [ordered]@{
    help        = 'Show this help'
    build       = 'Dev build (Rust workspace and Go packages)'
    test        = 'Rust and Go tests (native backends render headless)'
    lint        = 'Same lint and format checks as the Makefile'
    fmt         = 'Format in place'
    'run-egui'  = 'Open the egui gallery'
    'run-gpui'  = 'Open the gpui gallery (follows the system light/dark setting; arrow keys pick charts)'
    'run-slint' = 'Open the Slint gallery (GPL-3.0 app: Slint''s license)'
    'run-gio'   = 'Open the Gio gallery ($env:DARK=1 for the dark palette)'
    'run-fyne'  = 'Open the Fyne gallery (follows the system light/dark setting)'
    'run-mygo'  = 'Open the MyGo gallery (follows the system light/dark setting; no cgo)'
    clean       = 'Remove build output'
}

# Native commands do not throw on failure; stop on the first non-zero exit like make.
function Step {
    $exe, $rest = $args
    & $exe @rest
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

function Fail([string]$Message, [int]$Code) {
    [Console]::Error.WriteLine($Message)
    exit $Code
}

switch ($Target) {
    'help' {
        foreach ($k in $Targets.Keys) { Write-Host ('  {0,-12} {1}' -f $k, $Targets[$k]) }
    }
    'build' {
        Step cargo build --workspace --all-features
        Step go build ./...
    }
    # Go runs even when Rust fails, so one run reports both.
    'test' {
        & cargo test --workspace --all-features --no-fail-fast
        $rust = $LASTEXITCODE
        Step go test ./...
        exit $rust
    }
    'lint' {
        Step cargo "+$LintRust" fmt --all --check
        Step cargo "+$LintRust" clippy --workspace --all-targets --all-features -- -D warnings
        $unformatted = gofmt -l .
        if ($unformatted) { Fail ($unformatted -join "`n") 1 }
        Step go vet ./...
    }
    'fmt' {
        Step cargo "+$LintRust" fmt --all
        Step gofmt -w .
    }
    'run-egui'  { Step cargo run -p charta-egui-gallery }
    'run-gpui'  { Step cargo run -p charta-gpui-gallery }
    'run-slint' { Step cargo run -p charta-slint-gallery }
    'run-gio' {
        if ($env:DARK) { Step go run ./cmd/gio-gallery -dark } else { Step go run ./cmd/gio-gallery }
    }
    'run-fyne' { Step go run ./cmd/fyne-gallery }
    'run-mygo' { Step go run ./cmd/mygo-gallery }
    'clean' {
        foreach ($d in 'build', 'target') { if (Test-Path $d) { Remove-Item -Recurse -Force $d } }
    }
    default {
        Fail "Unknown target '$Target'. Run .\make.ps1 help" 2
    }
}
