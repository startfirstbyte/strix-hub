# Windows entry point for scripts/check.sh. Git for Windows ships the bash that Git hooks use, so
# both platforms run the same gates. Arguments pass through, e.g. .\scripts\check.ps1 --changed
$ErrorActionPreference = "Stop"
$bash = Get-Command bash -ErrorAction SilentlyContinue
if (-not $bash) {
    Write-Error "bash not found. Install Git for Windows or add its bin directory to PATH."
}
& $bash.Source (Join-Path $PSScriptRoot "check.sh") @args
exit $LASTEXITCODE
