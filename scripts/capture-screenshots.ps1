#requires -Version 5.1
<#
.SYNOPSIS
    Captures real screenshots of the Anuket GPUI shell for the README.

.DESCRIPTION
    Prepares a deterministic demo scenario, launches the app on the demo
    workspace, drives it with synthetic keyboard/mouse input and saves PNG
    captures of each surface into docs/screenshots.

    What the script sets up (and cleans up afterwards):
      * starts scripts/demo-api-server.py on 127.0.0.1:8787 when not running
      * seeds examples/demo-workspace/.anuket/api/workspace.json
      * creates a temporary nested git repository inside the demo workspace
        with a small history, a branch, staged/unstaged/untracked changes
      * runs two warm-up agent sessions in a temp SQLite database so the task
        list, run review and pending-approval states are populated
      * launches `anuket.exe --ui`, captures each surface and closes the app

    Pass -Only development,command-center,... to capture a subset.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts/capture-screenshots.ps1
#>
param(
    [string]$Exe = "target\debug\anuket.exe",
    [string]$OutDir = "docs\screenshots",
    [string[]]$Only = @(),
    [int]$MaxWidth = 1800,
    [switch]$KeepApp,
    [switch]$SkipGitSetup,
    [switch]$KeepGit,
    [string]$RecordFramesDir = "",
    [int]$RecordIntervalMs = 250,
    [int]$RecordMaxWidth = 960
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
$demo = Join-Path $repoRoot "examples\demo-workspace"
$shotsDir = Join-Path $repoRoot $OutDir
$script:hwnd = [IntPtr]::Zero
$script:proc = $null
$script:serverProc = $null

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class AnuketCapture
{
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int X; public int Y; }

    private delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")] private static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] private static extern bool SystemParametersInfo(uint uiAction, uint uiParam, out RECT pvParam, uint fWinIni);
    [DllImport("user32.dll")] private static extern bool MoveWindow(IntPtr hWnd, int x, int y, int width, int height, bool repaint);
    [DllImport("dwmapi.dll")] private static extern int DwmGetWindowAttribute(IntPtr hwnd, int dwAttribute, out RECT pvAttribute, int cbAttribute);
    [DllImport("user32.dll")] private static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
    [DllImport("user32.dll")] private static extern uint MapVirtualKey(uint uCode, uint uMapType);
    [DllImport("user32.dll")] private static extern bool SetCursorPos(int X, int Y);
    [DllImport("user32.dll")] private static extern void mouse_event(uint dwFlags, uint dx, uint dy, uint dwData, UIntPtr dwExtraInfo);
    [DllImport("user32.dll")] private static extern bool ClientToScreen(IntPtr hWnd, ref POINT point);
    [DllImport("user32.dll")] private static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
    [DllImport("user32.dll")] private static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetWindowText(IntPtr hWnd, StringBuilder text, int max);

    public static void Init()
    {
        SetProcessDPIAware();
    }

    public static string ForegroundTitle()
    {
        IntPtr fg = GetForegroundWindow();
        StringBuilder sb = new StringBuilder(256);
        GetWindowText(fg, sb, sb.Capacity);
        return sb.ToString();
    }

    // Centers the window inside the physical work area (excludes the taskbar)
    // so captures never include the taskbar.
    public static string PlaceWindow(IntPtr hwnd, int width, int height)
    {
        RECT wa;
        if (!SystemParametersInfo(0x0030, 0, out wa, 0))
        {
            wa.Left = 0; wa.Top = 0; wa.Right = 2560; wa.Bottom = 1440;
        }
        int ww = wa.Right - wa.Left;
        int wh = wa.Bottom - wa.Top;
        int w = Math.Min(width, ww - 24);
        int h = Math.Min(height, wh - 24);
        int x = wa.Left + Math.Max(0, (ww - w) / 2);
        int y = wa.Top + Math.Max(0, (wh - h) / 2);
        MoveWindow(hwnd, x, y, w, h, true);
        Thread.Sleep(400);
        return x + "," + y + " " + w + "x" + h + " in work area " + ww + "x" + wh;
    }

    public static IntPtr FindWindowForProcess(int pid, string exactTitle)
    {
        IntPtr exact = IntPtr.Zero;
        IntPtr partial = IntPtr.Zero;
        EnumWindows(delegate(IntPtr h, IntPtr l)
        {
            uint owner;
            GetWindowThreadProcessId(h, out owner);
            if (owner != (uint)pid || !IsWindowVisible(h)) return true;
            StringBuilder sb = new StringBuilder(256);
            GetWindowText(h, sb, sb.Capacity);
            string title = sb.ToString();
            if (title == exactTitle) { exact = h; return false; }
            if (partial == IntPtr.Zero && title.IndexOf(exactTitle, StringComparison.OrdinalIgnoreCase) >= 0)
            {
                partial = h;
            }
            return true;
        }, IntPtr.Zero);
        return exact != IntPtr.Zero ? exact : partial;
    }

    private static byte VkFor(string key)
    {
        switch (key.ToLowerInvariant())
        {
            case "ctrl": case "control": return 0x11;
            case "shift": return 0x10;
            case "alt": return 0x12;
            case "enter": case "return": return 0x0D;
            case "esc": case "escape": return 0x1B;
            case "space": return 0x20;
            case "tab": return 0x09;
            case "backspace": return 0x08;
            case "up": return 0x26;
            case "down": return 0x28;
            case "left": return 0x25;
            case "right": return 0x27;
            case "pageup": return 0x21;
            case "pagedown": return 0x22;
            case "home": return 0x24;
            case "end": return 0x23;
            case "delete": return 0x2E;
            case "f1": return 0x70;
            case "`": case "backtick": return 0xC0;
        }
        if (key.Length == 1)
        {
            char c = key[0];
            if (c >= 'a' && c <= 'z') return (byte)(c - 'a' + 'A');
            if (c >= 'A' && c <= 'Z') return (byte)c;
            if (c >= '0' && c <= '9') return (byte)c;
            if (c == '.') return 0xBE;
            if (c == '-') return 0xBD;
            if (c == '/') return 0xBF;
            if (c == ',') return 0xBC;
            if (c == ';') return 0xBA;
            if (c == '=') return 0xBB;
            if (c == ' ') return 0x20;
        }
        throw new ArgumentException("unsupported key: " + key);
    }

    private static bool IsExtended(byte vk)
    {
        return vk == 0x26 || vk == 0x28 || vk == 0x25 || vk == 0x27 ||
               vk == 0x21 || vk == 0x22 || vk == 0x24 || vk == 0x23 || vk == 0x2E;
    }

    private static void SendKey(byte vk, bool up)
    {
        byte scan = (byte)MapVirtualKey(vk, 0);
        uint flags = 0;
        if (IsExtended(vk)) flags |= 1;
        if (up) flags |= 2;
        keybd_event(vk, scan, flags, UIntPtr.Zero);
    }

    public static void Chord(string chord)
    {
        string[] parts = chord.Split('+');
        List<byte> mods = new List<byte>();
        for (int i = 0; i < parts.Length - 1; i++) mods.Add(VkFor(parts[i]));
        string key = parts[parts.Length - 1];
        for (int i = 0; i < mods.Count; i++) { SendKey(mods[i], false); Thread.Sleep(25); }
        byte vk = VkFor(key);
        SendKey(vk, false); Thread.Sleep(40);
        SendKey(vk, true); Thread.Sleep(25);
        for (int i = mods.Count - 1; i >= 0; i--) { SendKey(mods[i], true); Thread.Sleep(25); }
        Thread.Sleep(50);
    }

    public static void TypeText(string text, int delayMs)
    {
        foreach (char c in text)
        {
            byte vk = VkFor(c.ToString());
            SendKey(vk, false); Thread.Sleep(18);
            SendKey(vk, true); Thread.Sleep(delayMs);
        }
        Thread.Sleep(50);
    }

    public static void ClickClient(IntPtr hwnd, int x, int y)
    {
        POINT pt = new POINT();
        pt.X = x; pt.Y = y;
        ClientToScreen(hwnd, ref pt);
        SetCursorPos(pt.X, pt.Y);
        Thread.Sleep(140);
        mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
        Thread.Sleep(45);
        mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
        Thread.Sleep(160);
    }

    public static bool Focus(IntPtr hwnd)
    {
        ShowWindow(hwnd, 9);
        bool ok = SetForegroundWindow(hwnd);
        Thread.Sleep(160);
        if (!ok || GetForegroundWindow() != hwnd)
        {
            // Alt tap nudges the foreground lock so SetForegroundWindow succeeds.
            keybd_event(0x12, 0, 0, UIntPtr.Zero);
            keybd_event(0x12, 0, 2, UIntPtr.Zero);
            Thread.Sleep(80);
            SetForegroundWindow(hwnd);
            Thread.Sleep(160);
        }
        return GetForegroundWindow() == hwnd;
    }

    private static RECT VisibleRect(IntPtr hwnd)
    {
        RECT r;
        int hr = DwmGetWindowAttribute(hwnd, 9, out r, Marshal.SizeOf(typeof(RECT)));
        if (hr != 0 || r.Right <= r.Left || r.Bottom <= r.Top)
        {
            GetWindowRect(hwnd, out r);
        }
        return r;
    }

    public static string Capture(IntPtr hwnd, string path, int maxWidth)
    {
        Focus(hwnd);
        Thread.Sleep(260);
        RECT r = VisibleRect(hwnd);
        int w = r.Right - r.Left;
        int h = r.Bottom - r.Top;
        using (Bitmap bmp = new Bitmap(w, h, PixelFormat.Format24bppRgb))
        {
            using (Graphics g = Graphics.FromImage(bmp))
            {
                g.CopyFromScreen(r.Left, r.Top, 0, 0, new Size(w, h), CopyPixelOperation.SourceCopy);
            }
            if (maxWidth > 0 && w > maxWidth)
            {
                int nh = (int)Math.Round(h * (double)maxWidth / w);
                using (Bitmap scaled = new Bitmap(maxWidth, nh, PixelFormat.Format24bppRgb))
                {
                    using (Graphics g = Graphics.FromImage(scaled))
                    {
                        g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                        g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                        g.SmoothingMode = SmoothingMode.HighQuality;
                        g.DrawImage(bmp, 0, 0, maxWidth, nh);
                    }
                    scaled.Save(path, ImageFormat.Png);
                }
            }
            else
            {
                bmp.Save(path, ImageFormat.Png);
            }
        }
        return w + "x" + h;
    }

    private static volatile bool _recording = false;
    private static Thread _recThread = null;
    private static int _recCount = 0;

    public static void StartRecording(IntPtr hwnd, string dir, int intervalMs, int maxWidth)
    {
        if (_recording) return;
        System.IO.Directory.CreateDirectory(dir);
        _recCount = 0;
        _recording = true;
        _recThread = new Thread(delegate()
        {
            while (_recording)
            {
                var sw = System.Diagnostics.Stopwatch.StartNew();
                try
                {
                    RECT r = VisibleRect(hwnd);
                    int w = r.Right - r.Left;
                    int h = r.Bottom - r.Top;
                    if (w > 100 && h > 100)
                    {
                        using (Bitmap bmp = new Bitmap(w, h, PixelFormat.Format24bppRgb))
                        {
                            using (Graphics g = Graphics.FromImage(bmp))
                            {
                                g.CopyFromScreen(r.Left, r.Top, 0, 0, new Size(w, h), CopyPixelOperation.SourceCopy);
                            }
                            int idx = Interlocked.Increment(ref _recCount);
                            string path = System.IO.Path.Combine(dir, string.Format("frame-{0:D5}.png", idx));
                            if (maxWidth > 0 && w > maxWidth)
                            {
                                int nh = (int)Math.Round(h * (double)maxWidth / w);
                                using (Bitmap scaled = new Bitmap(maxWidth, nh, PixelFormat.Format24bppRgb))
                                {
                                    using (Graphics g = Graphics.FromImage(scaled))
                                    {
                                        g.InterpolationMode = InterpolationMode.HighQualityBilinear;
                                        g.DrawImage(bmp, 0, 0, maxWidth, nh);
                                    }
                                    scaled.Save(path, ImageFormat.Png);
                                }
                            }
                            else
                            {
                                bmp.Save(path, ImageFormat.Png);
                            }
                        }
                    }
                }
                catch { }
                sw.Stop();
                int wait = intervalMs - (int)sw.ElapsedMilliseconds;
                if (wait > 10) Thread.Sleep(wait);
            }
        });
        _recThread.IsBackground = true;
        _recThread.Start();
    }

    public static int StopRecording()
    {
        _recording = false;
        if (_recThread != null)
        {
            _recThread.Join(3000);
            _recThread = null;
        }
        return _recCount;
    }
}
'@ -Language CSharp -ReferencedAssemblies @("System.Drawing")

[AnuketCapture]::Init()

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

function Write-Utf8NoBom([string]$Path, [string]$Text)
{
    $dir = Split-Path -Parent $Path
    if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    [System.IO.File]::WriteAllText($Path, $Text, (New-Object System.Text.UTF8Encoding($false)))
}

function Invoke-DemoGit
{
    param([string[]]$GitArgs, [string]$Date)
    $saved = @{}
    if ($Date)
    {
        $saved["GIT_AUTHOR_DATE"] = [Environment]::GetEnvironmentVariable("GIT_AUTHOR_DATE", "Process")
        $saved["GIT_COMMITTER_DATE"] = [Environment]::GetEnvironmentVariable("GIT_COMMITTER_DATE", "Process")
        [Environment]::SetEnvironmentVariable("GIT_AUTHOR_DATE", $Date, "Process")
        [Environment]::SetEnvironmentVariable("GIT_COMMITTER_DATE", $Date, "Process")
    }
    try
    {
        & git -C $demo @GitArgs | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "git $($GitArgs -join ' ') failed with exit code $LASTEXITCODE" }
    }
    finally
    {
        foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key, $saved[$key], "Process") }
    }
}

function Add-DemoCommit
{
    param([string[]]$Files, [string]$Message, [string]$Date)
    Invoke-DemoGit -GitArgs (@("add", "--") + $Files)
    Invoke-DemoGit -GitArgs @("commit", "-m", $Message) -Date $Date
}

function Write-DemoApiWorkspace
{
    $json = @'
{
  "collections": [
    {
      "id": "b6f1c0d4-4d3e-4a5b-9f8e-1c2d3e4f5a6b",
      "name": "Anuket Demo API",
      "requests": [
        {
          "id": "req-health-0001",
          "name": "Health Check",
          "method": "Get",
          "url": "{{base_url}}/api/v1/health",
          "params": [],
          "headers": [
            { "key": "Accept", "value": "application/json", "enabled": true }
          ],
          "body_mode": "None",
          "body": ""
        },
        {
          "id": "req-create-project-0002",
          "name": "Create Project",
          "method": "Post",
          "url": "{{base_url}}/api/v1/projects",
          "params": [],
          "headers": [
            { "key": "Content-Type", "value": "application/json", "enabled": true }
          ],
          "body_mode": "Json",
          "body": "{\n  \"name\": \"anuket-demo\",\n  \"language\": \"rust\",\n  \"template\": \"local-first\"\n}"
        },
        {
          "id": "req-list-tasks-0003",
          "name": "List Tasks",
          "method": "Get",
          "url": "{{base_url}}/api/v1/tasks",
          "params": [
            { "key": "limit", "value": "20", "enabled": true }
          ],
          "headers": [],
          "body_mode": "None",
          "body": ""
        }
      ]
    }
  ],
  "environments": [
    {
      "name": "Local",
      "variables": [
        { "key": "base_url", "value": "http://127.0.0.1:8787", "enabled": true },
        { "key": "api_token", "value": "demo-token", "enabled": true }
      ]
    },
    {
      "name": "Staging",
      "variables": [
        { "key": "base_url", "value": "http://127.0.0.1:9", "enabled": true }
      ]
    }
  ],
  "active_environment": "Local",
  "history": [],
  "active_request_id": "req-health-0001"
}
'@
    Write-Utf8NoBom (Join-Path $demo ".anuket\api\workspace.json") $json
}

function Prepare-DemoGit
{
    $dotGit = Join-Path $demo ".git"
    if (Test-Path $dotGit) { Remove-Item -Recurse -Force $dotGit }
    foreach ($stale in @("docs\health-check.md", "docs\api-notes.md", "anuket-demo\hello.txt"))
    {
        $path = Join-Path $demo $stale
        if (Test-Path $path) { Remove-Item -Force $path }
    }
    Invoke-DemoGit -GitArgs @("init", "-b", "main")
    Invoke-DemoGit -GitArgs @("config", "user.name", "Demo Maintainer")
    Invoke-DemoGit -GitArgs @("config", "user.email", "demo@anuket.local")
    Invoke-DemoGit -GitArgs @("config", "commit.gpgsign", "false")

    Add-DemoCommit -Files @(".gitignore", "Cargo.toml", "anuket.toml", "src/lib.rs", "src/storage.rs", "data/schema.sql") `
        -Message "Scaffold demo workspace with journal storage" -Date "2026-12-09T10:15:00+05:30"
    Add-DemoCommit -Files @("src/agent.rs", "src/main.rs") `
        -Message "Add plan/act agent loop with approval gating" -Date "2026-12-10T15:42:00+05:30"
    Add-DemoCommit -Files @("web/app.ts", "web/styles.css", "scripts/check.py", "docs/notes.md", "README.md") `
        -Message "Add journal viewer, checker and workspace docs" -Date "2026-12-11T11:08:00+05:30"
    Invoke-DemoGit -GitArgs @("tag", "-a", "v0.1.0", "-m", "Demo workspace baseline") -Date "2026-12-11T11:20:00+05:30"

    Invoke-DemoGit -GitArgs @("switch", "-c", "feature/api-collection")
    $apiNotes = @'
# API Collection Notes

The demo API collection lives in `.anuket/api/workspace.json` and is loaded by
the API Client surface.

- `Local` environment: `base_url = http://127.0.0.1:8787`
- `Staging` environment: placeholder endpoint for failure-path checks
- Requests: Health Check, Create Project, List Tasks
'@
    Write-Utf8NoBom (Join-Path $demo "docs\api-notes.md") $apiNotes
    Add-DemoCommit -Files @("docs/api-notes.md") -Message "Draft API collection notes for the demo server" -Date "2026-12-12T09:30:00+05:30"
    Invoke-DemoGit -GitArgs @("switch", "main")

    # Staged change: docs/notes.md
    $notesPath = Join-Path $demo "docs\notes.md"
    $notes = [System.IO.File]::ReadAllText($notesPath)
    $notes = $notes.TrimEnd() + @'


## API checks

- `GET {{base_url}}/api/v1/health` verifies the local demo server.
- `POST {{base_url}}/api/v1/projects` exercises a JSON request body.
- Switch environments with `base_url` variables instead of editing URLs.
'@
    Write-Utf8NoBom $notesPath ($notes + "`n")
    Invoke-DemoGit -GitArgs @("add", "--", "docs/notes.md")

    # Unstaged change: src/agent.rs
    $agentPath = Join-Path $demo "src\agent.rs"
    $agent = [System.IO.File]::ReadAllText($agentPath)
    $anchor = "    pub fn plan(&self, task: &str) -> Vec<ToolCall> {"
    $replacement = @"
    pub fn is_approved(&self) -> bool {
        self.approved
    }

    pub fn plan(&self, task: &str) -> Vec<ToolCall> {
"@
    if (-not $agent.Contains($anchor)) { throw "anchor not found in src/agent.rs" }
    $agent = $agent.Replace($anchor, $replacement.TrimEnd())
    Write-Utf8NoBom $agentPath $agent

    # Unstaged change: web/app.ts
    $appPath = Join-Path $demo "web\app.ts"
    $appText = [System.IO.File]::ReadAllText($appPath)
    $appText = $appText.TrimEnd() + @'


export function countByKind(entries: JournalEntry[], kind: string): number {
  return entries.filter((entry) => entry.kind === kind).length;
}
'@
    Write-Utf8NoBom $appPath ($appText + "`n")

    # Untracked file: docs/health-check.md
    $healthDoc = @'
# Workspace Health Check

Run these checks after touching the journal schema or the viewer:

1. `python scripts/check.py` validates assets, schema columns and viewer helpers.
2. Send `GET {{base_url}}/api/v1/health` from the Anuket API Client.
3. Confirm the new journal entry ends with a `summary` record.

Expected result: every check passes and the API returns `200 OK` with
`"status": "ok"`.
'@
    Write-Utf8NoBom (Join-Path $demo "docs\health-check.md") $healthDoc
}

function Restore-DemoGit
{
    $dotGit = Join-Path $demo ".git"
    if (Test-Path $dotGit)
    {
        if (-not $KeepGit)
        {
            & git -C $demo checkout -- . *> $null
            & git -C $demo reset --hard HEAD *> $null
            Remove-Item -Recurse -Force $dotGit
            foreach ($stale in @("docs\health-check.md", "docs\api-notes.md"))
            {
                $path = Join-Path $demo $stale
                if (Test-Path $path) { Remove-Item -Force $path }
            }
        }
    }
}

function Wait-ForAppWindow([System.Diagnostics.Process]$Process, [int]$TimeoutSeconds = 40)
{
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline)
    {
        Start-Sleep -Milliseconds 250
        try { $Process.Refresh() } catch { }
        if ($Process.HasExited)
        {
            $err = ""
            if (Test-Path $script:uiErr) { $err = Get-Content $script:uiErr -Raw }
            throw "anuket exited before opening a window (exit $($Process.ExitCode)): $err"
        }
        $handle = [AnuketCapture]::FindWindowForProcess($Process.Id, "Anuket")
        if ($handle -ne [IntPtr]::Zero) { return $handle }
    }
    throw "timed out waiting for the Anuket window"
}

function Test-Stage([string]$Name)
{
    return ($Only.Count -eq 0) -or ($Only -contains $Name)
}

function Ensure-Focus
{
    if (-not [AnuketCapture]::Focus($script:hwnd))
    {
        $shell = New-Object -ComObject WScript.Shell
        [void]$shell.AppActivate($script:proc.Id)
        Start-Sleep -Milliseconds 300
        [void][AnuketCapture]::Focus($script:hwnd)
    }
}

function Send-Chord([string]$Chord, [int]$WaitMs = 500)
{
    Ensure-Focus
    [AnuketCapture]::Chord($Chord)
    Start-Sleep -Milliseconds $WaitMs
}

function Send-Text([string]$Text, [int]$WaitMs = 500, [int]$CharDelayMs = 35)
{
    Ensure-Focus
    [AnuketCapture]::TypeText($Text, $CharDelayMs)
    Start-Sleep -Milliseconds $WaitMs
}

function Invoke-Palette([string]$Query, [int]$WaitMs = 700)
{
    Send-Chord "ctrl+shift+p" 450
    Send-Text $Query 600
    Send-Chord "enter" $WaitMs
}

function Save-Shot([string]$Name)
{
    $path = Join-Path $script:shotsDir ($Name + ".png")
    $size = [AnuketCapture]::Capture($script:hwnd, $path, $MaxWidth)
    Write-Host ("   saved {0} ({1})" -f $path, $size)
}

# ---------------------------------------------------------------------------
# Setup
# ---------------------------------------------------------------------------

New-Item -ItemType Directory -Force -Path $shotsDir | Out-Null
$exePath = (Resolve-Path (Join-Path $repoRoot $Exe)).Path
$saveGit = -not $SkipGitSetup -and -not $KeepGit
$script:uiOut = Join-Path $env:TEMP "anuket-shots-ui.out.log"
$script:uiErr = Join-Path $env:TEMP "anuket-shots-ui.err.log"
$dbPath = Join-Path $env:TEMP ("anuket-shots-" + [guid]::NewGuid().ToString("N") + ".db")
$workspaceJson = Join-Path $demo ".anuket\api\workspace.json"
$workspaceBackup = $null

try
{
    # 1. Demo API server -----------------------------------------------------
    $serverUp = $false
    try
    {
        $probe = Invoke-WebRequest -UseBasicParsing -TimeoutSec 2 "http://127.0.0.1:8787/api/v1/health"
        $serverUp = $probe.StatusCode -eq 200
    }
    catch { $serverUp = $false }
    if (-not $serverUp)
    {
        Write-Host "==> starting demo API server on 127.0.0.1:8787"
        $script:serverProc = Start-Process -FilePath "python" `
            -ArgumentList ("`"" + (Join-Path $PSScriptRoot "demo-api-server.py") + "`"") `
            -WindowStyle Hidden -PassThru `
            -RedirectStandardOutput (Join-Path $env:TEMP "anuket-demo-api.out.log") `
            -RedirectStandardError (Join-Path $env:TEMP "anuket-demo-api.err.log")
        Start-Sleep -Milliseconds 900
    }

    # 2. Demo workspace state ------------------------------------------------
    if (Test-Path $workspaceJson) { $workspaceBackup = Get-Content $workspaceJson -Raw }
    Write-DemoApiWorkspace
    if ($saveGit) { Prepare-DemoGit }
    foreach ($stale in @(".anuket\notifications.json", ".anuket\context.json", "anuket-demo\hello.txt"))
    {
        $path = Join-Path $demo $stale
        if (Test-Path $path) { Remove-Item -Force $path }
    }

    # 3. Warm-up agent sessions ----------------------------------------------
    Write-Host "==> warm-up agent sessions"
    $warm1 = @($demo, "--provider", "demo", "--auto-approve", "--prompt", "Add a health-check note and verify the workspace", "--title", "Demo: workspace notes", "--db", $dbPath)
    & $exePath @warm1 *> $null
    if ($LASTEXITCODE -ne 0) { throw "warm-up session 1 failed with exit code $LASTEXITCODE" }
    Remove-Item (Join-Path $demo "anuket-demo\hello.txt") -ErrorAction SilentlyContinue
    $warm2 = @($demo, "--provider", "demo", "--leave-pending", "--prompt", "Queue a gated release check for review", "--title", "Demo: release readiness check", "--db", $dbPath)
    & $exePath @warm2 *> $null
    if ($LASTEXITCODE -ne 0) { throw "warm-up session 2 failed with exit code $LASTEXITCODE" }
    Remove-Item (Join-Path $demo "anuket-demo\hello.txt") -ErrorAction SilentlyContinue

    # 4. Launch the GPUI shell ------------------------------------------------
    Write-Host "==> launching anuket.exe --ui"
    $uiArgs = @(
        "`"$demo`"",
        "--provider", "demo",
        "--auto-approve",
        "--prompt", "`"Add a health-check note and verify the workspace`"",
        "--title", "`"Demo: workspace health check`"",
        "--db", "`"$dbPath`"",
        "--ui"
    ) -join " "
    $script:proc = Start-Process -FilePath $exePath -ArgumentList $uiArgs -WorkingDirectory $repoRoot -PassThru `
        -RedirectStandardOutput $script:uiOut -RedirectStandardError $script:uiErr
    $script:hwnd = Wait-ForAppWindow $script:proc 45
    Write-Host ("   window handle: {0} (pid {1})" -f $script:hwnd, $script:proc.Id)
    $placed = [AnuketCapture]::PlaceWindow($script:hwnd, 2340, 1400)
    Write-Host "   placed at $placed"
    Start-Sleep -Milliseconds 2200
    Ensure-Focus
    if ($RecordFramesDir)
    {
        if (Test-Path $RecordFramesDir) { Remove-Item -Recurse -Force $RecordFramesDir }
        Write-Host "==> recording live frames to $RecordFramesDir every ${RecordIntervalMs}ms"
        [AnuketCapture]::StartRecording($script:hwnd, $RecordFramesDir, $RecordIntervalMs, $RecordMaxWidth)
    }

    # 5. Capture surfaces -----------------------------------------------------

    if (Test-Stage "development")
    {
        Write-Host "==> Development"
        Send-Chord "ctrl+1" 900
        Save-Shot "01-development"
    }

    if (Test-Stage "command-center")
    {
        Write-Host "==> Agent Command Center"
        Send-Chord "ctrl+2" 1000
        Save-Shot "02-command-center"
    }

    if (Test-Stage "intelligence")
    {
        Write-Host "==> Project Intelligence"
        Send-Chord "ctrl+3" 1100
        Save-Shot "03-intelligence"
    }

    if (Test-Stage "task-review")
    {
        Write-Host "==> Task Review"
        Send-Chord "ctrl+4" 1000
        Save-Shot "04-task-review"
    }

    if ((Test-Stage "ide") -or (Test-Stage "palette") -or (Test-Stage "extensions") -or (Test-Stage "terminal"))
    {
        Write-Host "==> IDE"
        Send-Chord "ctrl+5" 1100

        if (Test-Stage "palette")
        {
            Write-Host "   command palette overlay"
            Send-Chord "ctrl+shift+p" 500
            Send-Text "agent" 650
            Save-Shot "08-command-palette"
            Send-Chord "ctrl+u" 250
            Send-Text "agent.rs" 600
            Send-Chord "enter" 1100
        }
        elseif (Test-Stage "ide")
        {
            Invoke-Palette "agent.rs" 1100
        }
        elseif (Test-Stage "terminal")
        {
            Invoke-Palette "agent.rs" 1100
        }

        if ((Test-Stage "palette") -or (Test-Stage "ide"))
        {
            Start-Sleep -Milliseconds 500
            Save-Shot "05-ide"
        }

        if (Test-Stage "extensions")
        {
            Write-Host "   extensions panel"
            Send-Chord "ctrl+shift+x" 900
            Save-Shot "10-ide-extensions"
        }

        if (Test-Stage "terminal")
        {
            Write-Host "   integrated terminal"
            # The IDE opens with the terminal visible but unfocused; run the
            # "New Terminal" command from the palette to spawn and focus a PTY,
            # then execute the demo workspace checker.
            Invoke-Palette "new terminal" 1800
            Send-Text "python scripts/check.py" 450
            Send-Chord "enter" 2400
            Save-Shot "11-ide-terminal"
        }
    }

    if ((Test-Stage "git") -or (Test-Stage "git-history"))
    {
        Write-Host "==> Git Studio"
        Send-Chord "ctrl+6" 1600
        if (Test-Stage "git")
        {
            Ensure-Focus
            # Click a changed file row (src/agent.rs) so the diff pane shows a diff.
            [AnuketCapture]::ClickClient($script:hwnd, 220, 560)
            Start-Sleep -Milliseconds 700
            Save-Shot "06-git-studio"
        }
        if (Test-Stage "git-history")
        {
            # Open a commit that exists on main (the demo's API-notes commit lives
            # on the feature branch and is not part of the main history listing).
            Invoke-Palette "agent loop" 1400
            Save-Shot "12-git-history"
        }
    }

    if ((Test-Stage "api") -or (Test-Stage "notifications"))
    {
        Write-Host "==> API Client"
        Send-Chord "ctrl+7" 1500
        if (Test-Stage "notifications")
        {
            Write-Host "   staging failure for an error notification"
            Invoke-Palette "environment staging" 900
            Send-Chord "ctrl+enter" 1300
            Start-Sleep -Milliseconds 600
        }
        if (Test-Stage "api")
        {
            Invoke-Palette "environment local" 900
            Send-Chord "ctrl+enter" 1600
            Start-Sleep -Milliseconds 500
            Save-Shot "07-api-client"
        }
        if (Test-Stage "notifications")
        {
            Write-Host "==> Notifications drawer"
            Send-Chord "ctrl+shift+n" 800
            Save-Shot "09-notifications"
            Send-Chord "escape" 300
        }
    }
}
finally
{
    if ($RecordFramesDir)
    {
        $recTotal = [AnuketCapture]::StopRecording()
        Write-Host "==> recorded $recTotal live frames in $RecordFramesDir"
    }
    if ($script:proc -and -not $script:proc.HasExited)
    {
        if ($KeepApp)
        {
            Write-Host "==> leaving app running (pid $($script:proc.Id))"
        }
        else
        {
            try { [void]$script:proc.CloseMainWindow() } catch { }
            if (-not $script:proc.WaitForExit(4000)) { try { $script:proc.Kill() } catch { } }
        }
    }
    if ($script:serverProc -and -not $script:serverProc.HasExited)
    {
        try { $script:serverProc.Kill() } catch { }
    }
    if ($workspaceBackup) { Write-Utf8NoBom $workspaceJson ($workspaceBackup.TrimEnd() + "`n") }
    if ($saveGit) { Restore-DemoGit }
    if (-not $KeepGit -and -not $SkipGitSetup)
    {
        foreach ($stale in @("docs\health-check.md", "docs\api-notes.md"))
        {
            $path = Join-Path $demo $stale
            if (Test-Path $path) { Remove-Item -Force $path }
        }
    }
    if (Test-Path $dbPath) { Remove-Item $dbPath -Force -ErrorAction SilentlyContinue }
}

Write-Host "==> done: $shotsDir"
