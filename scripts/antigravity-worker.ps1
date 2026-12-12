param([switch]$Login)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'Requires Windows and PowerShell 7.' }
Add-Type -Path (Join-Path $PSScriptRoot 'AntigravityWorker.cs')
$worker = [AntigravityWorker]::new()
try {
    $private = Join-Path $env:LOCALAPPDATA 'Packages\Strix.Antigravity.Review\LocalState'
    if ($Login) {
        $directory = [IO.Directory]::CreateDirectory($private)
        if ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Invalid worker profile.' }
        & icacls.exe $private /grant ('*' + $worker.Sid + ':(OI)(CI)M') | Out-Null
        if ($LASTEXITCODE) { throw 'Cannot grant access to the private profile.' }
        & icacls.exe $private /setintegritylevel '(OI)(CI)L' | Out-Null
        if ($LASTEXITCODE) { throw 'Cannot set the private profile integrity level.' }
    }
    $exe = (Get-Command agy.exe -CommandType Application).Source
    if ($Login) {
        $worker.Login($exe, $private)
        Write-Host 'Signed in to the isolated Strix profile.'
    } else {
        $worker.Serve($exe, $private)
    }
} finally {
    $worker.Dispose()
}
