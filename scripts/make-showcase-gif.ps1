#requires -Version 5.1
<#
.SYNOPSIS
    Builds an animated README showcase GIF from the real screenshots in
    docs/screenshots using Windows' built-in WPF GifBitmapEncoder (no ffmpeg or
    Python dependencies required).

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/make-showcase-gif.ps1
#>
param(
    [string]$ShotsDir = "docs\screenshots",
    [string]$FramesDir = "",
    [string]$OutFile = "docs\screenshots\anuket-showcase.gif",
    [int]$Width = 960,
    [int]$DelayCs = 160,
    [int]$MaxFrames = 90
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName PresentationCore,WindowsBase

$repoRoot = Split-Path -Parent $PSScriptRoot
$outPath = Join-Path $repoRoot $OutFile

$frames = New-Object System.Collections.Generic.List[string]
if ($FramesDir) {
    $all = Get-ChildItem -Path $FramesDir -Filter "frame-*.png" | Sort-Object Name
    if ($all.Count -eq 0) {
        throw "No frame-*.png files found in $FramesDir"
    }
    # Evenly sample down to MaxFrames so the GIF stays compact and fast on GitHub
    # while preserving the full start-to-finish interactive flow.
    $total = $all.Count
    $keep = [Math]::Min($total, $MaxFrames)
    for ($k = 0; $k -lt $keep; $k++) {
        $idx = [int][Math]::Floor($k * ($total / [double]$keep))
        $frames.Add($all[$idx].FullName)
    }
    Write-Host "==> sampled $($frames.Count) of $total live frames from $FramesDir"
} else {
    $inDir = Join-Path $repoRoot $ShotsDir
    $ordered = @(
        "01-development.png",
        "02-command-center.png",
        "03-intelligence.png",
        "04-task-review.png",
        "05-ide.png",
        "08-command-palette.png",
        "10-ide-extensions.png",
        "11-ide-terminal.png",
        "06-git-studio.png",
        "12-git-history.png",
        "07-api-client.png",
        "09-notifications.png"
    )
    foreach ($name in $ordered) {
        $full = Join-Path $inDir $name
        if (Test-Path $full) {
            $frames.Add($full)
        }
    }
    if ($frames.Count -eq 0) {
        throw "No screenshot PNGs found in $inDir"
    }
}

Write-Host "==> encoding $($frames.Count) frames at ${Width}px wide -> $outPath"

$encoder = New-Object System.Windows.Media.Imaging.GifBitmapEncoder
$tempPngs = New-Object System.Collections.Generic.List[string]

try {
    foreach ($path in $frames) {
        $src = [System.Drawing.Bitmap]::FromFile($path)
        try {
            $newH = [int][Math]::Round($src.Height * ($Width / [double]$src.Width))
            $scaled = New-Object System.Drawing.Bitmap($Width, $newH)
            try {
                $g = [System.Drawing.Graphics]::FromImage($scaled)
                try {
                    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
                    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
                    $g.DrawImage($src, 0, 0, $Width, $newH)
                } finally {
                    $g.Dispose()
                }
                $tmp = Join-Path $env:TEMP ("anuket-gif-" + [guid]::NewGuid().ToString("N") + ".png")
                $scaled.Save($tmp, [System.Drawing.Imaging.ImageFormat]::Png)
                $tempPngs.Add($tmp)
            } finally {
                $scaled.Dispose()
            }
        } finally {
            $src.Dispose()
        }

        $uri = New-Object System.Uri($tmp)
        $bmp = New-Object System.Windows.Media.Imaging.BitmapImage
        $bmp.BeginInit()
        $bmp.CacheOption = [System.Windows.Media.Imaging.BitmapCacheOption]::OnLoad
        $bmp.UriSource = $uri
        $bmp.EndInit()
        $bmp.Freeze()
        $encoder.Frames.Add([System.Windows.Media.Imaging.BitmapFrame]::Create($bmp))
    }

    $ms = New-Object System.IO.MemoryStream
    $encoder.Save($ms)
    [byte[]]$raw = $ms.ToArray()
    $ms.Dispose()

    # Proper GIF89a block-level walker: inject Netscape 2.0 infinite loop
    # right after the Global Color Table, and patch ONLY real Graphic Control
    # Extensions (never bytes inside LZW compressed pixel data!).
    $delayLo = [byte]($DelayCs -band 0xFF)
    $delayHi = [byte](($DelayCs -shr 8) -band 0xFF)

    $packed = $raw[10]
    $hasGct = ($packed -band 0x80) -ne 0
    $gctSize = if ($hasGct) { 3 * (1 -shl (($packed -band 0x07) + 1)) } else { 0 }
    $pos = 13 + $gctSize

    [byte[]]$netscape = @(
        0x21, 0xFF, 0x0B,
        0x4E, 0x45, 0x54, 0x53, 0x43, 0x41, 0x50, 0x45, 0x32, 0x2E, 0x30,
        0x03, 0x01, 0x00, 0x00, 0x00
    )

    $out = New-Object System.IO.MemoryStream
    $out.Write($raw, 0, $pos)
    $out.Write($netscape, 0, $netscape.Length)

    $gceCount = 0
    $frameCount = 0
    while ($pos -lt $raw.Length) {
        $intro = $raw[$pos]
        if ($intro -eq 0x3B) {
            # Trailer
            $out.WriteByte(0x3B)
            break
        } elseif ($intro -eq 0x21) {
            # Extension block
            $label = $raw[$pos + 1]
            if ($label -eq 0xF9 -and $raw[$pos + 2] -eq 0x04) {
                # Graphic Control Extension (fixed 8 bytes)
                $out.WriteByte(0x21)
                $out.WriteByte(0xF9)
                $out.WriteByte(0x04)
                $out.WriteByte(0x04) # disposal = do not dispose
                $out.WriteByte($delayLo)
                $out.WriteByte($delayHi)
                $out.WriteByte($raw[$pos + 6])
                $out.WriteByte(0x00)
                $pos += 8
                $gceCount++
            } else {
                # Copy other extension + its sub-blocks verbatim
                $start = $pos
                $pos += 2
                while ($pos -lt $raw.Length) {
                    $blockLen = [int]$raw[$pos]
                    $pos++
                    if ($blockLen -eq 0) { break }
                    $pos += $blockLen
                }
                $out.Write($raw, $start, $pos - $start)
            }
        } elseif ($intro -eq 0x2C) {
            # Image descriptor (10 bytes) + optional LCT + LZW min code + sub-blocks
            $start = $pos
            $lPacked = $raw[$pos + 9]
            $hasLct = ($lPacked -band 0x80) -ne 0
            $lctSize = if ($hasLct) { 3 * (1 -shl (($lPacked -band 0x07) + 1)) } else { 0 }
            $pos += 10 + $lctSize
            # LZW minimum code size byte
            $pos++
            while ($pos -lt $raw.Length) {
                $blockLen = [int]$raw[$pos]
                $pos++
                if ($blockLen -eq 0) { break }
                $pos += $blockLen
            }
            $out.Write($raw, $start, $pos - $start)
            $frameCount++
        } else {
            # Unexpected byte — copy remainder safely and stop
            $out.Write($raw, $pos, $raw.Length - $pos)
            break
        }
    }

    $bytes = $out.ToArray()
    $out.Dispose()
    [System.IO.File]::WriteAllBytes($outPath, $bytes)
    $mb = [Math]::Round($bytes.Length / 1MB, 2)
    Write-Host "==> saved $outPath ($mb MB, $frameCount frames, $gceCount GCE blocks patched)"
}
finally {
    foreach ($tmp in $tempPngs) {
        Remove-Item -Force $tmp -ErrorAction SilentlyContinue
    }
}
