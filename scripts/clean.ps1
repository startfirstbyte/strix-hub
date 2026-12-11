<#
.SYNOPSIS
    Clean up the Strix artifact build (Rust + frontend) to free up the drive.

.DESCRIPTION
    Clearing levels (-Mode), the following level includes the preceding level:
      Light: Delete the foreign directories in the target.
                        flycheck...), keep debug and release; delete dist; if load-sweep is installed
                        The next time you build it, it's still going up.
      Hub: Light + `cargo clean -p strix-hub`. Used when Cargo runs a binary test
                        (Code correction with test number unchanged)
      Debug: Light + delete target\debug (keep target\release).
                        translate the whole thing.
      Full: `cargo clean`, dist, src-tauri
    -NodeModules are deleted. node_modules\ (needs) `npm install` (Laughter)

.PARAMETER Mode
    Clearance levels: Light (default), Hub, Debug, Full.

.PARAMETER Days
    With cargo-sweep: delete artifact not used during these dates (default 14).

.PARAMETER NodeModules
    Add the node_modules.

.PARAMETER Force
    Ignore the progress checks running from the target.

.PARAMETER Help
    Print out the short instructions and get out.

.EXAMPLE
    ./scripts/clean.ps1 # cleanse slightly
    ./scripts/clean.ps1 -Mode Hub # fix the test running the old binary
    ./scripts/clean.ps1 -Mode Full -WhatIf # see what to delete, not really delete
#>
[CmdletBinding(SupportsShouldProcess)]
param(
    [ValidateSet("Light", "Hub", "Debug", "Full")]
    [string]$Mode = "Light",
    # cargo-sweep: deleting artifact is not allowed on these days.
    [ValidateRange(1, 365)]
    [int]$Days = 14,
    [switch]$NodeModules,
    # Ignore the progress checks running from the target.
    [switch]$Force,
    [Alias("h")]
    [switch]$Help
)

$ErrorActionPreference = "Stop"

if ($Help) {
    Write-Host @"
Dọn artifact build của Strix.

Cách dùng:  ./scripts/clean.ps1 [-Mode <mức>] [-Days <n>] [-NodeModules] [-Force] [-WhatIf]

Mức (-Mode), mức sau gồm cả mức trước:
  Light   (mặc định) xoá thư mục lạ trong target\ (giữ debug\, release\, tmp\), xoá dist\,
          chạy cargo-sweep nếu đã cài. Build sau vẫn tăng dần.
  Hub     Light + cargo clean -p strix-hub. Dùng khi test chạy binary cũ
          (sửa code mà số test không đổi).
  Debug   Light + xoá target\debug (giữ target\release). Build dev sau biên dịch lại toàn bộ.
  Full    cargo clean + dist\ + src-tauri\target\.

Tuỳ chọn:
  -Days <n>      cargo-sweep xoá artifact không dùng quá n ngày (mặc định 14)
  -NodeModules   xoá thêm node_modules\ (cần npm install lại)
  -Force         bỏ qua kiểm tra tiến trình đang chạy từ target\
  -WhatIf        chỉ liệt kê sẽ xoá gì, không xoá thật
  -Help, -h      in hướng dẫn này

Ví dụ:
  ./scripts/clean.ps1
  ./scripts/clean.ps1 -Mode Hub
  ./scripts/clean.ps1 -Mode Full -WhatIf

Xem chi tiết: Get-Help ./scripts/clean.ps1 -Detailed
"@
    return
}

# Quick repo is the parent directory of the scripts.
$root = Split-Path -Parent $PSScriptRoot
$cargoToml = Join-Path $root "Cargo.toml"
if (-not (Test-Path $cargoToml) -or -not (Select-String -Path $cargoToml -Pattern '^\[workspace\]' -Quiet)) {
    throw "Không thấy Cargo workspace ở $root; dừng để tránh xoá nhầm."
}
$target = Join-Path $root "target"

function Get-DirSize([string]$Path) {
    if (-not (Test-Path $Path)) { return 0 }
    $sum = (Get-ChildItem -LiteralPath $Path -Recurse -File -Force -ErrorAction SilentlyContinue |
        Measure-Object -Property Length -Sum).Sum
    if ($null -eq $sum) { 0 } else { [long]$sum }
}

function Format-Size([long]$Bytes) {
    if ($Bytes -ge 1GB) { "{0:N1} GB" -f ($Bytes / 1GB) }
    elseif ($Bytes -ge 1MB) { "{0:N0} MB" -f ($Bytes / 1MB) }
    else { "{0:N0} KB" -f ($Bytes / 1KB) }
}

function Remove-Dir([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    # Just erase the inside of the repository.
    $full = (Resolve-Path -LiteralPath $Path).Path
    if (-not $full.StartsWith($root, [StringComparison]::OrdinalIgnoreCase) -or $full -eq $root) {
        throw "Từ chối xoá ngoài repo: $full"
    }
    if ($PSCmdlet.ShouldProcess($full, "Xoá thư mục")) {
        Write-Host "  xoá $full"
        Remove-Item -LiteralPath $full -Recurse -Force
    }
}

function Invoke-Cargo([string[]]$CargoArgs) {
    $line = "cargo " + ($CargoArgs -join " ")
    if ($PSCmdlet.ShouldProcess($root, $line)) {
        Write-Host "  $line"
        # Run at the repo root (cargo-sweep not receiving --manifest-path).
        Push-Location $root
        try { & cargo @CargoArgs } finally { Pop-Location }
        if ($LASTEXITCODE -ne 0) { throw "$line thất bại (mã $LASTEXITCODE)." }
    }
}

# The .exe file in the target\ running (Hub, Tauri app, test) will erase the failure in the middle.
if (-not $Force -and (Test-Path $target)) {
    $running = Get-Process -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.StartsWith($target, [StringComparison]::OrdinalIgnoreCase) }
    if ($running) {
        $list = ($running | ForEach-Object { "$($_.ProcessName) (PID $($_.Id))" }) -join ", "
        throw "Đang có tiến trình chạy từ target\: $list. Tắt chúng trước, hoặc chạy lại với -Force."
    }
}

Write-Host "Strix clean: mức $Mode"
$before = Get-DirSize $target
Write-Host ("target\ trước khi dọn: {0}" -f (Format-Size $before))

if ($Mode -eq "Full") {
    Invoke-Cargo @("clean")
    Remove-Dir (Join-Path $root "src-tauri\target")
} else {
    # Strange folder in target: everything but debug, release,
    # tmpCARGO_TARGET_TMPDIR of the test) and Cargo's marking file.
    $keep = @("debug", "release", "tmp")
    Get-ChildItem -LiteralPath $target -Directory -Force -ErrorAction SilentlyContinue |
        Where-Object { $keep -notcontains $_.Name } |
        ForEach-Object { Remove-Dir $_.FullName }

    if (Get-Command cargo-sweep -ErrorAction SilentlyContinue) {
        Invoke-Cargo @("sweep", "--time", "$Days")
    } else {
        Write-Host "  (bỏ qua cargo-sweep: chưa cài. Cài bằng: cargo install cargo-sweep)"
    }

    if ($Mode -eq "Hub") { Invoke-Cargo @("clean", "-p", "strix-hub") }
    if ($Mode -eq "Debug") { Remove-Dir (Join-Path $target "debug") }
}

Remove-Dir (Join-Path $root "dist")
if ($NodeModules) { Remove-Dir (Join-Path $root "node_modules") }

if (-not $WhatIfPreference) {
    $after = Get-DirSize $target
    Write-Host ("target\ sau khi dọn: {0} (giải phóng {1})" -f (Format-Size $after), (Format-Size ($before - $after)))
}
