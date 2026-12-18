# Builds the transparent master PNG and multi-resolution Windows .ico
# for Anuket from a generated square source image.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts/make-icon.ps1 `
#     -Source assets/icons/anuket-source.png `
#     -OutPng assets/icons/anuket.png `
#     -OutIco assets/icons/anuket.ico
param(
    [string]$Source = "assets/icons/anuket-source.png",
    [string]$OutPng = "assets/icons/anuket.png",
    [string]$OutIco = "assets/icons/anuket.ico"
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;

public static class AnuketIconBuilder
{
    public static void Build(string srcPath, string outPng, string outIco)
    {
        using (var raw = new Bitmap(srcPath))
        using (var source = new Bitmap(raw))
        {
            Color bg = source.GetPixel(2, 2);
            int minX = source.Width, minY = source.Height, maxX = -1, maxY = -1;
            for (int y = 0; y < source.Height; y++)
            {
                for (int x = 0; x < source.Width; x++)
                {
                    Color c = source.GetPixel(x, y);
                    int diff = Math.Abs(c.R - bg.R) + Math.Abs(c.G - bg.G) + Math.Abs(c.B - bg.B);
                    if (diff > 40)
                    {
                        if (x < minX) minX = x;
                        if (y < minY) minY = y;
                        if (x > maxX) maxX = x;
                        if (y > maxY) maxY = y;
                    }
                }
            }
            if (maxX < 0)
            {
                throw new InvalidOperationException("Could not detect icon bounds in " + srcPath);
            }

            int side = Math.Max(maxX - minX + 1, maxY - minY + 1);
            float cx = (minX + maxX) / 2f;
            float cy = (minY + maxY) / 2f;
            float srcX = cx - side / 2f;
            float srcY = cy - side / 2f;

            const int canvas = 1024;
            using (var master = new Bitmap(canvas, canvas, PixelFormat.Format32bppArgb))
            {
                using (var g = Graphics.FromImage(master))
                {
                    g.Clear(Color.Transparent);
                    g.SmoothingMode = SmoothingMode.AntiAlias;
                    g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                    g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                    g.CompositingQuality = CompositingQuality.HighQuality;
                    float inset = canvas * 0.02f;
                    float radius = canvas * 0.20f;
                    using (var path = RoundedRect(new RectangleF(inset, inset, canvas - 2 * inset, canvas - 2 * inset), radius))
                    {
                        g.SetClip(path, CombineMode.Replace);
                        g.DrawImage(
                            source,
                            new RectangleF(0, 0, canvas, canvas),
                            new RectangleF(srcX, srcY, side, side),
                            GraphicsUnit.Pixel);
                        g.ResetClip();
                    }
                }
                master.Save(outPng, ImageFormat.Png);

                int[] sizes = { 256, 128, 64, 48, 32, 16 };
                var frames = new List<byte[]>();
                foreach (int size in sizes)
                {
                    using (var bmp = new Bitmap(size, size, PixelFormat.Format32bppArgb))
                    {
                        using (var g = Graphics.FromImage(bmp))
                        {
                            g.Clear(Color.Transparent);
                            g.SmoothingMode = SmoothingMode.AntiAlias;
                            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                            g.CompositingQuality = CompositingQuality.HighQuality;
                            g.DrawImage(
                                master,
                                new RectangleF(0, 0, size, size),
                                new RectangleF(0, 0, canvas, canvas),
                                GraphicsUnit.Pixel);
                        }
                        using (var ms = new MemoryStream())
                        {
                            bmp.Save(ms, ImageFormat.Png);
                            frames.Add(ms.ToArray());
                        }
                    }
                }

                using (var fs = new FileStream(outIco, FileMode.Create))
                using (var bw = new BinaryWriter(fs))
                {
                    bw.Write((ushort)0);
                    bw.Write((ushort)1);
                    bw.Write((ushort)sizes.Length);
                    int offset = 6 + 16 * sizes.Length;
                    for (int i = 0; i < sizes.Length; i++)
                    {
                        int size = sizes[i];
                        bw.Write((byte)(size == 256 ? 0 : size));
                        bw.Write((byte)(size == 256 ? 0 : size));
                        bw.Write((byte)0);
                        bw.Write((byte)0);
                        bw.Write((ushort)1);
                        bw.Write((ushort)32);
                        bw.Write((uint)frames[i].Length);
                        bw.Write((uint)offset);
                        offset += frames[i].Length;
                    }
                    foreach (var frame in frames)
                    {
                        bw.Write(frame);
                    }
                }
            }
        }
    }

    private static GraphicsPath RoundedRect(RectangleF r, float radius)
    {
        float d = radius * 2f;
        var path = new GraphicsPath();
        path.AddArc(r.X, r.Y, d, d, 180, 90);
        path.AddArc(r.Right - d, r.Y, d, d, 270, 90);
        path.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
        path.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
        path.CloseFigure();
        return path;
    }
}
"@

New-Item -ItemType Directory -Force -Path (Split-Path $OutPng) | Out-Null
New-Item -ItemType Directory -Force -Path (Split-Path $OutIco) | Out-Null
[AnuketIconBuilder]::Build((Resolve-Path $Source).Path, (Join-Path (Get-Location) $OutPng), (Join-Path (Get-Location) $OutIco))
Write-Host "Built $OutPng and $OutIco"
