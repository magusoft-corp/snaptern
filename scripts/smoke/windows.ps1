# Smoke test of the installed Windows package (run on a GitHub windows runner after the
# MSI is installed). Exercises first launch, launch at login, capture → clipboard → corner
# card → editor, and opening images through the registered file association.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing, UIAutomationClient, UIAutomationTypes
Add-Type @"
using System; using System.Runtime.InteropServices;
using System.Collections.Generic; using System.Text;
public static class U {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(int f, int x, int y, int d, IntPtr e);
    public static void Click(int x, int y) {
        SetCursorPos(x, y); System.Threading.Thread.Sleep(150);
        mouse_event(2, 0, 0, 0, IntPtr.Zero); System.Threading.Thread.Sleep(120);
        mouse_event(4, 0, 0, 0, IntPtr.Zero);
    }
    delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern int GetWindowThreadProcessId(IntPtr h, out int pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    public static string[] Titles(int[] pids) {
        var list = new List<string>();
        var set = new HashSet<int>(pids);
        EnumWindows((h, l) => {
            int pid; GetWindowThreadProcessId(h, out pid);
            if (set.Contains(pid) && IsWindowVisible(h)) {
                var sb = new StringBuilder(256); GetWindowText(h, sb, 256);
                list.Add(sb.ToString());
            }
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }
}
"@
[U]::SetProcessDPIAware() | Out-Null

$out = Join-Path $env:RUNNER_TEMP 'smoke'
New-Item -ItemType Directory -Force $out | Out-Null
$exe = 'C:\Program Files\Snaptern\snaptern.exe'
$log = Join-Path $out 'snaptern.log'
$env:SNAPTERN_LOG = $log
$env:SNAPTERN_CONFIG_DIR = Join-Path $out 'config'
$env:SNAPTERN_DATA_DIR = Join-Path $out 'data'
$env:SNAPTERN_CACHE_DIR = Join-Path $out 'cache'
$failures = @()

function Shot($name) {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    [System.Drawing.Graphics]::FromImage($bmp).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $bmp.Save((Join-Path $out "$name.png"))
}
function WaitLog($pattern, $secs = 30) {
    for ($i = 0; $i -lt $secs * 4; $i++) {
        if (Test-Path $log) {
            $m = Select-String -Path $log -Pattern $pattern | Select-Object -Last 1
            if ($m) { return $m.Line }
        }
        Start-Sleep -Milliseconds 250
    }
    return $null
}
function Check($ok, $what) {
    if ($ok) { Write-Host "PASS  $what" } else { Write-Host "FAIL  $what"; $script:failures += $what }
}
function Invoke-Button($name, $secs = 15) {
    $cond = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::NameProperty, $name)
    for ($i = 0; $i -lt $secs * 2; $i++) {
        $el = [Windows.Automation.AutomationElement]::RootElement.FindFirst([Windows.Automation.TreeScope]::Descendants, $cond)
        if ($el) {
            $el.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
            return $true
        }
        Start-Sleep -Milliseconds 500
    }
    return $false
}
function WindowTitles {
    $pids = [int[]]@(Get-Process snaptern -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
    ([U]::Titles($pids)) -join ' | '
}

# Two test images in one folder.
$images = Join-Path $out 'images'
New-Item -ItemType Directory -Force $images | Out-Null
foreach ($n in 1, 2) {
    $bmp = New-Object System.Drawing.Bitmap 640, 400
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.Clear([System.Drawing.Color]::White)
    $g.DrawString("Smoke test image $n", (New-Object System.Drawing.Font 'Segoe UI', 28), [System.Drawing.Brushes]::Black, 30, 150)
    $bmp.Save((Join-Path $images "image$n.png"))
}

# --- 1. Registry: Open With / Default Apps.
$cmd = (Get-ItemProperty 'HKLM:\Software\Classes\Snaptern.Image\shell\open\command').'(default)'
Check ($cmd -like '*snaptern.exe*%1*') "Snaptern.Image open command: $cmd"
$progids = Get-ItemProperty 'HKLM:\Software\Classes\.png\OpenWithProgids'
Check ($null -ne $progids.'Snaptern.Image') '.png lists Snaptern under Open With'
$reg = (Get-ItemProperty 'HKLM:\Software\RegisteredApplications').Snaptern
Check ($reg -eq 'Software\Magusoft\Snaptern\Capabilities') 'Snaptern is a registered application (Default Apps)'

# --- 2. First launch: welcome window; Get Started registers the login item.
Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name Snaptern -ErrorAction SilentlyContinue
$app = Start-Process $exe -PassThru
Check ([bool](WaitLog 'welcome window shown')) 'welcome window shown on first launch'
Start-Sleep 2
Shot '1-welcome'
Check (Invoke-Button 'Get Started') 'pressed Get Started'
Check ([bool](WaitLog 'login item registered')) 'login item registered'
$run = (Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -ErrorAction SilentlyContinue).Snaptern
Check ($run -like '*snaptern.exe*') "Run key: $run"
$settings = Get-Content (Join-Path $env:SNAPTERN_CONFIG_DIR 'settings.json') -Raw | ConvertFrom-Json
Check ($settings.onboarded -and $settings.launch_at_login) 'settings: onboarded, launch at login'
Check ($settings.save_dir -like '*\Pictures\Screenshots') "screenshot folder: $($settings.save_dir)"
Check ($settings.video_dir -like '*\Videos\Screen Recordings') "recordings folder: $($settings.video_dir)"
Check ($settings.hotkeys.capture_area -eq 'Alt+Shift+4') "area shortcut: $($settings.hotkeys.capture_area)"
Start-Sleep 1
Shot '2-home'

# --- 3. Capture: clipboard + corner card, no editor until clicked.
[System.Windows.Forms.Clipboard]::Clear()
& $exe screen
$card = WaitLog 'notice card shown'
Check ([bool]$card) "capture card shown ($card)"
Start-Sleep 1
Shot '3-capture-card'
Check ([System.Windows.Forms.Clipboard]::ContainsImage()) 'screenshot is on the clipboard'
$titles = WindowTitles
Check (-not ($titles -match 'Screenshot')) "no editor opened by the capture (windows: $titles)"
Check (Invoke-Button 'Open screenshot in editor') 'clicked the capture card'
Check ([bool](WaitLog 'notification \d+ activated: default')) 'card click handled'
Start-Sleep 2
Shot '4-editor-from-card'
Check ((WindowTitles) -match 'Screenshot') "editor opened (windows: $(WindowTitles))"

Start-Sleep 6
Shot '4b-editor-later'
$alive = [bool](Get-Process snaptern -ErrorAction SilentlyContinue)
Check $alive 'Snaptern still running after the editor opened'
if (-not $alive) {
    Write-Host "--- exit code: $($app.ExitCode)"
    Write-Host '--- log so far'; Get-Content $log
    Write-Host '--- crash events'
    Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = (Get-Date).AddMinutes(-10) } -ErrorAction SilentlyContinue |
        Where-Object { $_.Message -match 'snaptern' } | Select-Object -First 5 | ForEach-Object { $_.TimeCreated; $_.Message }
    Get-ChildItem "$env:LOCALAPPDATA\CrashDumps" -ErrorAction SilentlyContinue
}

# --- 4. File association: the registered command opens the viewer with the folder.
$first = Join-Path $images 'image1.png'
$target = ($cmd -replace '^"([^"]+)".*$', '$1')
$cmdArgs = $cmd.Substring($cmd.IndexOf('"', 1) + 1).Trim().Replace('%1', $first)
$opener = Start-Process -FilePath $target -ArgumentList $cmdArgs -PassThru
$opener | Wait-Process -Timeout 20 -ErrorAction SilentlyContinue
Check ([bool](WaitLog 'opening 1 file\(s\)')) 'association command forwarded the file'
Start-Sleep 3
Shot '5-viewer'
Check ((WindowTitles) -match 'image1') "viewer shows image1 (windows: $(WindowTitles))"

# --- 5. AI agents: CLI and MCP against the viewer window, no dialog, JSON paths.
function Agent([string[]]$a) {
    $t = [Diagnostics.Stopwatch]::StartNew()
    $text = & $exe @a 2>$null | Select-Object -Last 1
    $code = $LASTEXITCODE
    $t.Stop()
    $body = $null
    try { $body = $text | ConvertFrom-Json } catch { }
    [pscustomobject]@{ Code = $code; Body = $body; Text = $text; Secs = $t.Elapsed.TotalSeconds }
}
# Agents never capture Snaptern's own windows: use Notepad.
$notepad = Start-Process notepad -PassThru
$win = $null
for ($i = 0; $i -lt 40 -and -not $win; $i++) {
    Start-Sleep -Milliseconds 500
    $targets = Agent @('targets', '--json')
    $win = $targets.Body.windows | Where-Object { $_.title -match 'Notepad' } | Select-Object -First 1
}
Check ([bool]$win) "agent: targets lists Notepad ($($targets.Text))"
$shotPath = Join-Path $out 'agent-window.png'
$r = Agent @('window', '--target', 'window:Notepad', '--out', $shotPath, '--no-editor', '--json')
Check ($r.Code -eq 0 -and $r.Body.path -eq $shotPath -and (Test-Path $shotPath)) "agent: window screenshot ($($r.Text))"
Check ($r.Secs -lt 2) "agent: screenshot returned in $([math]::Round($r.Secs, 2)) s"
$r = Agent @('window', '--target', 'window:no such window 123', '--json')
Check ($r.Code -eq 4 -and $r.Body.error.code -eq 'target_not_found') "agent: unknown window is target_not_found ($($r.Code))"
$video = Join-Path $out 'agent.mp4'
$r = Agent @('record', 'start', '--target', 'window:Notepad', '--out', $video, '--fps', '30', '--show-clicks', '--max', '8s', '--json')
Check ($r.Code -eq 0 -and $r.Body.id -and $r.Body.path -eq $video) "agent: record start ($($r.Text))"
Check ($r.Secs -lt 2) "agent: record start returned in $([math]::Round($r.Secs, 2)) s"
$clicks = @()
if ($win -and $r.Code -eq 0) {
    $started = [Diagnostics.Stopwatch]::StartNew()
    $elapsed0 = (Agent @('record', 'status', '--json')).Body.recordings[0].elapsed
    $bx, $by, $bw, $bh = $win.bounds
    foreach ($i in 0, 1) {
        while ($started.Elapsed.TotalSeconds -lt 2 + 3 * $i) { Start-Sleep -Milliseconds 50 }
        $cx = [int]($bx + $bw * (0.3 + 0.4 * $i)); $cy = [int]($by + $bh * 0.6)
        $clicks += , @(($started.Elapsed.TotalSeconds + $elapsed0), ($cx - $bx), ($cy - $by))
        [U]::Click($cx, $cy)
    }
    Start-Sleep 7
}
$r = Agent @('record', 'stop', '--json')
Check ($r.Code -eq 0 -and $r.Body.path -eq $video -and $r.Body.size -gt 1000) "agent: record stop ($($r.Text))"
Check ($r.Secs -lt 2) "agent: record stop returned in $([math]::Round($r.Secs, 2)) s"
Check ($r.Body.duration -ge 7 -and $r.Body.duration -le 9) "agent: recording is $($r.Body.duration) s (max 8 s)"
$ffmpeg = Join-Path (Split-Path $exe) 'ffmpeg.exe'
foreach ($c in $clicks) {
    $png = Join-Path $out "agent-click-$([math]::Round($c[0], 1)).png"
    & $ffmpeg -v error -y -ss ([string]($c[0] + 0.45)) -i $video -frames:v 1 $png
    $amber = 0
    if (Test-Path $png) {
        $img = [System.Drawing.Bitmap]::FromFile($png)
        $kx = $img.Width / $win.bounds[2]; $ky = $img.Height / $win.bounds[3]
        for ($y = [math]::Max(0, [int]($c[2] * $ky) - 50); $y -lt [math]::Min($img.Height, [int]($c[2] * $ky) + 50); $y++) {
            for ($x = [math]::Max(0, [int]($c[1] * $kx) - 50); $x -lt [math]::Min($img.Width, [int]($c[1] * $kx) + 50); $x++) {
                $p = $img.GetPixel($x, $y)
                if ($p.R -gt 200 -and $p.G -gt 110 -and $p.G -lt 225 -and $p.B -lt 100) { $amber++ }
            }
        }
        $img.Dispose()
    }
    Check ($amber -gt 40) "agent: click ring at $([math]::Round($c[0], 1)) s ($amber amber pixels)"
}
$mcpIn = @(
    '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}}}',
    '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'
) -join "`n"
# Started with pipes, as agents start MCP servers (PowerShell's own pipe doesn't feed a
# GUI-subsystem program).
$psi = New-Object Diagnostics.ProcessStartInfo $exe, 'mcp'
$psi.UseShellExecute = $false
$psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true
$mcp = [Diagnostics.Process]::Start($psi)
$errTask = $mcp.StandardError.ReadToEndAsync()
$mcp.StandardInput.WriteLine($mcpIn)
$tools = @(); $mcpOut = @()
$t = [Diagnostics.Stopwatch]::StartNew()
while ($t.Elapsed.TotalSeconds -lt 20 -and -not $tools) {
    $lineTask = $mcp.StandardOutput.ReadLineAsync()
    if (-not $lineTask.Wait(20000) -or $null -eq $lineTask.Result) { break }
    $mcpOut += $lineTask.Result
    try { $m = $lineTask.Result | ConvertFrom-Json; if ($m.id -eq 2) { $tools = $m.result.tools.name } } catch { }
}
$mcp.StandardInput.Close()
if (-not $mcp.WaitForExit(10000)) { $mcp.Kill() }
$mcpErr = $errTask.Result
$mcpOut | Set-Content (Join-Path $out 'mcp-stdout.txt'); $mcpErr | Set-Content (Join-Path $out 'mcp-stderr.txt')
$shown = ($mcpOut -join ' '); $shown = $shown.Substring(0, [math]::Min(300, $shown.Length))
Check (($tools -contains 'record_start') -and ($tools -contains 'list_targets')) "agent: snaptern mcp lists the agent tools ($($tools.Count); stdout: $shown; stderr: $mcpErr)"
Stop-Process -Id $notepad.Id -Force -ErrorAction SilentlyContinue
$audit = Get-ChildItem -Recurse $env:SNAPTERN_DATA_DIR -Filter agent-audit.jsonl -ErrorAction SilentlyContinue | Select-Object -First 1
Check ($audit -and (Select-String -Path $audit.FullName -Pattern 'record_start' -Quiet)) 'agent: captures are in the audit log'

Stop-Process -Name snaptern -Force -ErrorAction SilentlyContinue
Write-Host '--- log'; Get-Content $log
Write-Host '--- crash events'
Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = (Get-Date).AddMinutes(-15) } -ErrorAction SilentlyContinue |
    Where-Object { $_.Message -match 'snaptern' } | Select-Object -First 5 | ForEach-Object { $_.TimeCreated; $_.Message }
if ($failures.Count) { Write-Host "FAILED: $($failures -join '; ')"; exit 1 }
