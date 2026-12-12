param([switch]$Login, [switch]$PrepareApiTest, [string]$Executable)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'Requires Windows and PowerShell 7.' }
Add-Type -Path (Join-Path $PSScriptRoot 'AntigravityWorker.cs')
$worker = [AntigravityWorker]::new()
try {
    $private = Join-Path $env:LOCALAPPDATA 'Packages\Strix.Antigravity.Review\LocalState'
    if ($Login -or $PrepareApiTest) {
        $directory = [IO.Directory]::CreateDirectory($private)
        if ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Invalid worker profile.' }
        & icacls.exe $private /grant ('*' + $worker.Sid + ':(OI)(CI)M') | Out-Null
        if ($LASTEXITCODE) { throw 'Cannot grant access to the private profile.' }
        & icacls.exe $private /setintegritylevel '(OI)(CI)L' | Out-Null
        if ($LASTEXITCODE) { throw 'Cannot set the private profile integrity level.' }
    }
    if ($PrepareApiTest) {
        $config = $private
        foreach ($part in 'api-test', '.gemini', 'antigravity-cli') {
            $config = Join-Path $config $part
            $directory = [IO.Directory]::CreateDirectory($config)
            if ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Invalid test directory.' }
        }
        $settings = Join-Path $config 'settings.json'
        if (-not (Test-Path -LiteralPath $settings)) {
            $stream = [IO.File]::Open($settings, [IO.FileMode]::CreateNew)
            try { $stream.Write([Text.Encoding]::UTF8.GetBytes('{"modelProvider":"gemini"}')) }
            finally { $stream.Dispose() }
        }
        Write-Host 'Prepared the isolated Gemini API test profile.'
        return
    }
    $exe = if ($Executable) {
        (Get-Item -LiteralPath $Executable).FullName
    } else {
        (Get-Command agy.exe -CommandType Application).Source
    }
    if ([IO.Path]::GetExtension($exe) -ne '.exe') { throw 'Choose the native agy.exe executable.' }
    if ($Login) {
        $worker.Login($exe, $private)
        Write-Host 'Signed in to the isolated Strix profile.'
    } else {
        $worker.Serve($exe, $private)
    }
} finally {
    $worker.Dispose()
}
