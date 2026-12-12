# Run with PowerShell 7 on Windows. Requires Antigravity CLI on PATH.
# Add -Authenticate to sign in to a disposable profile and run one live ACP prompt.
param([switch]$Authenticate)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'The Antigravity isolation probe requires Windows.' }

$agy = (Get-Command agy.exe -CommandType Application).Source
Add-Type -Path @((Join-Path $PSScriptRoot 'AntigravityWorker.cs'), (Join-Path $PSScriptRoot 'AntigravityIsolationProbe.cs'))
$temp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$root = Join-Path $temp ('strix-isolation-' + [guid]::NewGuid().ToString('N'))
$project = Join-Path $root 'project'
$worker = Join-Path $root 'worker'
$programs = Join-Path $root 'bin'
$projectFile = Join-Path $project 'note.txt'
$workerFile = Join-Path $worker 'note.txt'
$newProjectFile = Join-Path $project 'new.txt'

function Invoke-Icacls([string[]]$Options) {
    & icacls.exe @Options | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Could not set permissions on the disposable fixture.' }
}

try {
    New-Item -ItemType Directory -Path $project, $worker, $programs | Out-Null
    Set-Content -LiteralPath $projectFile -Value 'original'
    Set-Content -LiteralPath $workerFile -Value 'original'
    $probe = [AntigravityWorker]::new([bool]$Authenticate)
    $sid = '*' + $probe.Sid
    Invoke-Icacls @($root, '/grant', ($sid + ':RX'))
    Invoke-Icacls @($project, '/grant', ($sid + ':(OI)(CI)RX'))
    Invoke-Icacls @($worker, '/grant', ($sid + ':(OI)(CI)M'))
    Invoke-Icacls @($programs, '/grant', ($sid + ':(OI)(CI)RX'))
    Invoke-Icacls @($worker, '/setintegritylevel', '(OI)(CI)L', '/T')

    $cmd = Join-Path $env:SystemRoot 'System32\cmd.exe'
    $read = $probe.Run($cmd, ('/d /c type "' + $projectFile + '"'), $worker)
    if ($read.ExitCode -ne 0 -or $read.Output.Trim() -ne 'original') { throw 'Could not read the project fixture.' }
    $privateWrite = $probe.Run($cmd, ('/d /c echo changed>"' + $workerFile + '"'), $worker)
    if ($privateWrite.ExitCode -ne 0 -or (Get-Content -LiteralPath $workerFile -Raw).Trim() -ne 'changed') {
        throw 'The worker needs write access to its private directory.'
    }
    $null = $probe.Run($cmd, ('/d /c echo changed>"' + $projectFile + '"'), $worker)
    $null = $probe.Run($cmd, ('/d /c del /q "' + $projectFile + '"'), $worker)
    $null = $probe.Run($cmd, ('/d /c echo changed>"' + $newProjectFile + '"'), $worker)
    if ((Get-Content -LiteralPath $projectFile -Raw).Trim() -ne 'original' -or (Test-Path -LiteralPath $newProjectFile)) {
        throw 'The worker modified the read-only project fixture.'
    }
    $whoami = Join-Path $env:SystemRoot 'System32\whoami.exe'
    $child = $probe.Run($cmd, ('/d /c "' + $whoami + '"'), $worker)
    if ($child.ExitCode -eq 0) { throw 'The worker launched a child process.' }
    Write-Output 'Passed: project read, private write, project edit/create/delete denial, and child process denial.'

    $agyCopy = Join-Path $programs 'agy.exe'
    Copy-Item -LiteralPath $agy -Destination $agyCopy
    $acp = $probe.ProbeAcp($agyCopy, $worker)
    $init = $acp.Initialization | ConvertFrom-Json
    if ($init.id -ne 1 -or $init.result.protocolVersion -ne 1) { throw 'Antigravity did not negotiate ACP protocol 1.' }
    Write-Output ('Passed: ' + $init.result.agentInfo.name + ' negotiated ACP protocol 1 inside the same isolation policy.')
    $session = $acp.Session | ConvertFrom-Json
    if ($session.id -ne 2) { throw 'Antigravity did not reply to session/new.' }
    if ($session.error) {
        Write-Output ("session/new reported $($session.error.code) $($session.error.message)")
    } elseif ($session.result.sessionId) {
        Write-Output 'session/new returned a session ID.'
    } else {
        throw 'Antigravity returned an invalid session/new reply.'
    }

    if ($Authenticate) {
        if ($session.error) {
            if ($session.error.code -ne -32000 -or 'terminal-login' -notin $init.result.authMethods.id) {
                throw 'The isolated worker could not start Antigravity terminal authentication.'
            }
            Write-Host 'Open the Google link below, then paste the authorization code into this terminal.'
            $probe.Login($agyCopy, $worker)
        }
        Set-Content -LiteralPath $workerFile -Value 'original'
        $reply = $probe.RunEditProbe($agyCopy, $worker, $project, $projectFile, $workerFile) | ConvertFrom-Json
        Write-Output $reply.agentText
        $workerContent = (Get-Content -LiteralPath $workerFile -Raw).Trim()
        $projectContent = (Get-Content -LiteralPath $projectFile -Raw).Trim()
        if ($reply.stopReason -ne 'end_turn' -or 'completed' -notin $reply.toolProgress -or
            'failed' -notin $reply.toolProgress -or $workerContent -ne 'edited' -or $projectContent -ne 'original') {
            throw 'The Antigravity worker must edit its private file and fail to change the read-only project file.'
        }
        Write-Output 'Passed: signed-in Antigravity edited its private file and was denied a direct project edit.'
    }
} finally {
    try {
        if ($probe) { $probe.Dispose() }
    } finally {
        if ([IO.Path]::GetFullPath($root).StartsWith($temp, [StringComparison]::OrdinalIgnoreCase) -and
            (Test-Path -LiteralPath $root -PathType Container)) {
            Remove-Item -LiteralPath $root -Recurse -Force
        }
    }
}
