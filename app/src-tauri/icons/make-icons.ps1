Add-Type -AssemblyName System.Drawing

$out = $PSScriptRoot
New-Item -ItemType Directory -Force $out | Out-Null

function New-Logo([int]$size) {
    $bmp = [System.Drawing.Bitmap]::new($size, $size)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias

    $rect = [System.Drawing.Rectangle]::new(0, 0, $size, $size)
    $c1 = [System.Drawing.Color]::FromArgb(255, 17, 24, 39)
    $c2 = [System.Drawing.Color]::FromArgb(255, 8, 47, 73)
    $brush = [System.Drawing.Drawing2D.LinearGradientBrush]::new($rect, $c1, $c2, [single]45)
    $g.FillRectangle($brush, $rect)

    $cx = [single]($size / 2)
    $w = [single]($size * 0.16)
    $top = [single]($size * 0.18)
    $mid = [single]($size * 0.50)
    $points = [System.Drawing.PointF[]]@(
        [System.Drawing.PointF]::new($cx - $w, $top),
        [System.Drawing.PointF]::new($cx + $w, $top),
        [System.Drawing.PointF]::new($cx + $w, $mid),
        [System.Drawing.PointF]::new($cx + $w * 1.9, $mid),
        [System.Drawing.PointF]::new($cx, [single]($size * 0.80)),
        [System.Drawing.PointF]::new($cx - $w * 1.9, $mid),
        [System.Drawing.PointF]::new($cx - $w, $mid)
    )
    $arrowBrush = [System.Drawing.SolidBrush]::new([System.Drawing.Color]::FromArgb(255, 34, 211, 238))
    $g.FillPolygon($arrowBrush, $points)

    $penWidth = [single][Math]::Max(1, $size * 0.045)
    $pen = [System.Drawing.Pen]::new([System.Drawing.Color]::FromArgb(255, 148, 163, 184), $penWidth)
    $g.DrawLine($pen, [single]($size * 0.22), [single]($size * 0.87), [single]($size * 0.78), [single]($size * 0.87))

    $g.Dispose()
    return $bmp
}

foreach ($size in 16, 24, 32, 48, 64, 128, 256, 512) {
    $bmp = New-Logo $size
    $bmp.Save((Join-Path $out "${size}x${size}.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    if ($size -eq 256) {
        $bmp.Save((Join-Path $out "128x128@2x.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    }
    if ($size -eq 512) {
        $bmp.Save((Join-Path $out "icon.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    }
    $bmp.Dispose()
}

$bmp = New-Logo 256
$icon = [System.Drawing.Icon]::FromHandle($bmp.GetHicon())
$fs = [System.IO.File]::Create((Join-Path $out "icon.ico"))
$icon.Save($fs)
$fs.Dispose()
$bmp.Dispose()

Write-Output "Generated icons in $out"
