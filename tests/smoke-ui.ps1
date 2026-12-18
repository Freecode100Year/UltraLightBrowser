param([string]$Exe, [string]$Out)
$ErrorActionPreference = 'Continue'
New-Item -ItemType Directory -Force $Out | Out-Null
Add-Type -AssemblyName System.Windows.Forms, System.Drawing, Microsoft.VisualBasic
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class U {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, IntPtr e);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr FindWindow(string c, string t);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
}
"@
function Shot($name) {
  $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
  $bmp.Save("$Out\$name.png", [System.Drawing.Imaging.ImageFormat]::Png)
  $g.Dispose(); $bmp.Dispose()
  "shot $name"
}
function Win { [U]::FindWindow("UltraLightBrowserMainWindow", [NullString]::Value) }
function Focus { $h = Win; if ($h -ne [IntPtr]::Zero) { [U]::SetForegroundWindow($h) | Out-Null }; Start-Sleep -Milliseconds 300 }
function Keys($k, $wait = 1500) { Focus; [System.Windows.Forms.SendKeys]::SendWait($k); Start-Sleep -Milliseconds $wait }
function ClickRel($dx, $dy, $fromRight = $false) {
  $r = New-Object U+RECT; [U]::GetClientRect((Win), [ref]$r) | Out-Null
  $pt = New-Object U+POINT; $pt.X = $(if ($fromRight) { $r.R - $dx } else { $dx }); $pt.Y = $dy
  [U]::ClientToScreen((Win), [ref]$pt) | Out-Null
  [U]::SetCursorPos($pt.X, $pt.Y) | Out-Null
  [U]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); [U]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 1200
}
"Screen: " + [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9222'
npm i --silent --prefix $env:RUNNER_TEMP ws | Out-Null
$env:NODE_PATH = Join-Path $env:RUNNER_TEMP 'node_modules'
@'
const WebSocket = require('ws');
(async () => {
  const list = await (await fetch('http://127.0.0.1:9222/json/list')).json();
  for (const t of list) {
    console.log('TARGET', t.type, t.url, '|', t.title);
    if (!t.url.includes('ulb.internal')) continue;
    const ws = new WebSocket(t.webSocketDebuggerUrl);
    await new Promise(r => ws.on('open', r));
    const logs = [];
    ws.on('message', m => { const d = JSON.parse(m); if (d.id === 1) console.log('  RESULT', JSON.stringify(d.result).slice(0, 600)); if (d.method) logs.push(d.method + ' ' + JSON.stringify(d.params).slice(0, 300)); });
    ws.send(JSON.stringify({id: 1, method: 'Runtime.evaluate', params: {returnByValue: true, expression:
      `JSON.stringify({ready: document.readyState, href: location.href, ulb: typeof ULB, wv: !!(window.chrome && chrome.webview), body: (document.body ? document.body.innerText : '').slice(0, 160), bg: getComputedStyle(document.body).backgroundColor, scripts: [...document.scripts].map(s => s.src)})`}}));
    ws.send(JSON.stringify({id: 2, method: 'Log.enable'}));
    ws.send(JSON.stringify({id: 3, method: 'Runtime.enable'}));
    await new Promise(r => setTimeout(r, 800));
    ws.on('message', () => {});
    console.log('  EVAL', logs.length, logs.join('\n  ').slice(0, 1500));
    ws.close();
  }
  process.exit(0);
})().catch(e => { console.log('CDP-ERR', e.message); process.exit(0); });
'@ | Set-Content cdp.js
$p = Start-Process $Exe -PassThru
Start-Sleep 12
$h = Win
"window: $h"
# maximize for a stable layout
Add-Type -Name W -Namespace N -MemberDefinition '[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);'
[N.W]::ShowWindow($h, 3) | Out-Null
Start-Sleep 2
Shot "01-start"
# Hover the empty title-bar gap where Windows keeps its hidden caption buttons.
$r = New-Object U+RECT; [U]::GetClientRect((Win), [ref]$r) | Out-Null
$pt = New-Object U+POINT; $pt.X = $r.R - 45; $pt.Y = 6; [U]::ClientToScreen((Win), [ref]$pt) | Out-Null
[U]::SetCursorPos($pt.X, $pt.Y) | Out-Null; Start-Sleep -Milliseconds 300
[U]::SetCursorPos($pt.X + 2, $pt.Y + 1) | Out-Null; Start-Sleep 3
Shot "00-caption-hover"
node cdp.js
Keys "^l" 500; Keys "example.com{ENTER}" 5000; Shot "02-example"
Keys "^t" 1500; Keys "en.wikipedia.org/wiki/Web_browser{ENTER}" 7000; Shot "03-two-tabs"
ClickRel 27 26 $true; Shot "04-menu"; Keys "{ESC}" 800
ClickRel 135 26 $true; Shot "05-share"; Keys "{ESC}" 800
Keys "^+r" 4000; Shot "06-reader"
Keys "^+r" 3000
Keys "^f" 800; Keys "browser" 2000; Shot "07-find"; Keys "{ESC}" 800
Keys "^+l" 3000; Shot "08-sidebar"
Keys "^+\" 3000; Shot "09-overview"; Keys "{ESC}" 1000
Keys "^h" 3000; Shot "10-history"
Keys "^d" 1500; Keys "^+b" 3000; Shot "11-bookmarks"
Keys "^," 3000; Shot "12-settings"
Keys "^l" 500; Keys "ulb.internal/settings.html{ENTER}" 3000; Shot "13-settings-from-address"
Keys "^t" 2500; Shot "14-new-start"
Keys "^+n" 6000; Shot "15-private"
Keys "^+w" 2500
Keys "^2" 1500; Keys "^d" 1200; Keys "^+d" 1200; Shot "16-bookmarked-toast"
Keys "^l" 500; Keys "wiki" 1500; Shot "17-suggest"; Keys "{ESC}" 500
Keys "^w" 1500; Shot "18-closed"; Keys "^+t" 4000; Shot "19-reopened"
"alive before exit: " + (-not $p.HasExited)
[U]::PostMessage((Win), 0x10, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
Start-Sleep 8
"exited after close: " + $p.HasExited + " code=" + $(if ($p.HasExited) { $p.ExitCode } else { 'n/a' })
# Trace audit: everything left on disk after a normal exit (built-in page files excluded).
$root = "$env:LOCALAPPDATA\UltraLightBrowser"
"TRACE files left:"
Get-ChildItem $root -Recurse -File -Force | Where-Object { $_.FullName -notmatch '\\ui\\[^\\]+\.(html|js|css)$' -and $_.FullName -notmatch '\\ui\\(vendor|\.stamp)' } |
  ForEach-Object { "  " + $_.FullName.Substring($root.Length) + "  " + $_.Length }
"WARP account: " + ((Get-Content "$root\warp\account.json" -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json) | ForEach-Object { "best=$($_.best_endpoint) rtt=$($_.best_rtt_ms)ms" })
"TRACE Local State keys: " + ((Get-Content "$root\UserData\EBWebView\Local State" -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json).PSObject.Properties.Name -join ',')
Get-Content "$env:LOCALAPPDATA\UltraLightBrowser\library.json" -ErrorAction SilentlyContinue
$p = Start-Process $Exe -PassThru
Start-Sleep 10
[N.W]::ShowWindow((Win), 3) | Out-Null
Start-Sleep 1
Keys "^+b" 3000; Shot "20-restart-bookmarks"
ClickRel 27 26 $true; Keys "{DOWN}{DOWN}{DOWN}{DOWN}{DOWN}{DOWN}{DOWN}{ENTER}" 3000; Shot "21-reading-list"
Stop-Process -Name UltraLightBrowser -Force -ErrorAction SilentlyContinue
"WARP account after 2nd run: " + ((Get-Content "$env:LOCALAPPDATA\UltraLightBrowser\warp\account.json" -Raw -ErrorAction SilentlyContinue | ConvertFrom-Json) | ForEach-Object { "best=$($_.best_endpoint) rtt=$($_.best_rtt_ms)ms scanned=$($_.scanned_at)" })
Start-Sleep 3
$cfgPath = "$env:LOCALAPPDATA\UltraLightBrowser\config.json"
$cfg = Get-Content $cfgPath -Raw | ConvertFrom-Json
$cfg.settings.userAgentProfile = 'macos-edge'
$cfg | ConvertTo-Json -Depth 8 | Set-Content $cfgPath -Encoding utf8NoBOM
$p = Start-Process $Exe -PassThru
Start-Sleep 10
Keys "^t" 1500; Keys "example.com{ENTER}" 5000
Keys "^t" 1500; Keys "example.org" 1500; Keys "{ENTER}" 5000; Shot "22-mac-tabs"
@'
const WebSocket = require('ws');
(async () => {
  const list = await (await fetch('http://127.0.0.1:9222/json/list')).json();
  for (const t of list.filter(t => t.type === 'page' && /example\.(com|org)/.test(t.url))) {
    const ws = new WebSocket(t.webSocketDebuggerUrl);
    await new Promise(r => ws.on('open', r));
    ws.send(JSON.stringify({id: 1, method: 'Runtime.evaluate', params: {returnByValue: true, awaitPromise: true, expression:
      `navigator.userAgentData.getHighEntropyValues(['platformVersion']).then(h => [location.host, navigator.platform, navigator.userAgentData.platform, h.platformVersion, navigator.userAgent.includes('Macintosh'), 'delivery=' + (performance.getEntriesByType('navigation')[0].deliveryType || 'network')].join(' '))`}}));
    await new Promise(r => ws.on('message', m => { const d = JSON.parse(m); if (d.id === 1) { console.log('MAC', JSON.stringify(d.result.result.value)); r(); } }));
    ws.close();
  }
  // WARP: exit address seen by Cloudflare, and WebRTC candidates (must not show the real address).
  const page = list.find(t => t.type === 'page' && /example\.(com|org)/.test(t.url));
  if (page) {
    const ws = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise(r => ws.on('open', r));
    const ev = (id, expression) => new Promise(r => { ws.on('message', m => { const d = JSON.parse(m); if (d.id === id) r(d.result && d.result.result && d.result.result.value); });
      ws.send(JSON.stringify({id, method: 'Runtime.evaluate', params: {returnByValue: true, awaitPromise: true, expression}})); });
    console.log('WARP-TRACE', JSON.stringify(await ev(11, `fetch('https://www.cloudflare.com/cdn-cgi/trace').then(r => r.text()).then(t => t.split('\\n').filter(l => /^(ip|warp|loc)=/.test(l)).join(' ')).catch(e => 'ERR ' + e.message)`)));
    console.log('WEBRTC', JSON.stringify(await ev(12, `new Promise(res => { const pc = new RTCPeerConnection({iceServers: [{urls: 'stun:stun.l.google.com:19302'}]}); const c = []; pc.onicecandidate = e => { if (e.candidate) c.push(e.candidate.candidate.split(' ').slice(4, 8).join(' ')); else res(c.join(' | ') || 'none'); }; pc.createDataChannel('x'); pc.createOffer().then(o => pc.setLocalDescription(o)); setTimeout(() => res(c.join(' | ') || 'none'), 5000); })`)));
    ws.close();
  }
  process.exit(0);
})().catch(e => { console.log('CDP-ERR', e.message); process.exit(0); });
'@ | Set-Content mac.js
node mac.js
"alive: " + (-not $p.HasExited)
Get-Process UltraLightBrowser -ErrorAction SilentlyContinue | Select-Object Id, MainWindowTitle | Format-Table | Out-String
Get-WinEvent -FilterHashtable @{LogName='Application'; StartTime=(Get-Date).AddMinutes(-5)} -ErrorAction SilentlyContinue |
  Where-Object { $_.ProviderName -in 'Application Error','Windows Error Reporting' } | ForEach-Object { $_.Message } | Select-Object -First 3
Stop-Process -Name UltraLightBrowser -Force -ErrorAction SilentlyContinue

# "WARP 断开时阻止联网" must hold even when the WARP helper cannot start at all:
# the helper file is replaced by a directory so extraction fails.
Start-Sleep 3
$cfg = Get-Content $cfgPath -Raw | ConvertFrom-Json
$cfg.settings.userAgentProfile = 'default'
$cfg.settings | Add-Member -NotePropertyName warpFailClosed -NotePropertyValue $true -Force
$cfg.settings.startupPage = 'start'   # built-in page: loads without network
$cfg.settings.newTabPage = 'start'
$cfg | ConvertTo-Json -Depth 8 | Set-Content $cfgPath -Encoding utf8NoBOM
$helper = "$env:LOCALAPPDATA\UltraLightBrowser\warp\ulb-warp.exe"
Remove-Item $helper -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $helper | Out-Null
$p = Start-Process $Exe -PassThru
Start-Sleep 12
@'
(async () => {
  const list = await (await fetch('http://127.0.0.1:9222/json/list')).json();
  const page = list.find(t => t.type === 'page' && t.url.includes('start.html'));
  console.log('FAILCLOSED pages', list.filter(t => t.type === 'page').map(t => t.url).join(' '));
  const ws = new (require('ws'))(page.webSocketDebuggerUrl);
  await new Promise(r => ws.on('open', r));
  // Page.navigate reports a network failure in errorText.
  ws.send(JSON.stringify({id: 1, method: 'Page.navigate', params: {url: 'https://www.cloudflare.com/cdn-cgi/trace'}}));
  await new Promise(r => ws.on('message', m => { const d = JSON.parse(m); if (d.id === 1) { console.log('FAILCLOSED-NOHELPER', JSON.stringify(d.result && d.result.errorText ? 'BLOCKED ' + d.result.errorText : 'REACHED')); r(); } }));
  process.exit(0);
})().catch(e => { console.log('CDP-ERR', e.message); process.exit(0); });
'@ | Set-Content failclosed.js
node failclosed.js
Stop-Process -Name UltraLightBrowser -Force -ErrorAction SilentlyContinue
Remove-Item $helper -Force -Recurse -ErrorAction SilentlyContinue

# "我的线路": (1) nothing imported, so the built-in public line is used (blocked,
# not direct, on runners without IPv6); (2) an imported link whose server cannot
# be reached never goes direct. The helper must start for (2).
$cfg = Get-Content $cfgPath -Raw | ConvertFrom-Json
$cfg.settings.warpFailClosed = $false
$cfg.settings | Add-Member -NotePropertyName useLine -NotePropertyValue $true -Force
$cfg | ConvertTo-Json -Depth 8 | Set-Content $cfgPath -Encoding utf8NoBOM
$lineFile = "$env:LOCALAPPDATA\UltraLightBrowser\warp\line.dat"
Remove-Item $lineFile -Force -ErrorAction SilentlyContinue
(Get-Content failclosed.js -Raw) -replace 'FAILCLOSED-NOHELPER', 'LINE-PUBLIC' | Set-Content line1.js
(Get-Content failclosed.js -Raw) -replace 'FAILCLOSED-NOHELPER', 'LINE-UNREACHABLE' | Set-Content line2.js
$p = Start-Process $Exe -PassThru
Start-Sleep 12
node line1.js
Stop-Process -Name UltraLightBrowser -Force -ErrorAction SilentlyContinue
Start-Sleep 3
Add-Type -AssemblyName System.Security
$link = 'vless://00000000-0000-4000-8000-000000000000@[2001:db8::1]:443?encryption=none&flow=xtls-rprx-vision&security=reality&sni=www.amd.com&fp=chrome&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=01&type=tcp'
$blob = [System.Security.Cryptography.ProtectedData]::Protect([Text.Encoding]::UTF8.GetBytes($link), $null, 'CurrentUser')
[IO.File]::WriteAllBytes($lineFile, $blob)
$p = Start-Process $Exe -PassThru
Start-Sleep 12
"LINE helper running: " + [bool](Get-Process ulb-warp -ErrorAction SilentlyContinue)
node line2.js
Stop-Process -Name UltraLightBrowser -Force -ErrorAction SilentlyContinue
Remove-Item $lineFile -Force -ErrorAction SilentlyContinue
# The helper says why a line is down (runners have no IPv6: "REASON noipv6").
$env:ULB_LINE = $link
$h = Start-Process "$env:LOCALAPPDATA\UltraLightBrowser\warp\ulb-warp.exe" -ArgumentList '-listen 127.0.0.1:0' -RedirectStandardOutput line-helper.txt -PassThru -WindowStyle Hidden
Remove-Item Env:ULB_LINE
Start-Sleep 30
Stop-Process $h -Force -ErrorAction SilentlyContinue
"LINE-REASON " + ((Get-Content line-helper.txt | Select-String '^REASON ') -join ' ')

# v2.8.0: a pre-installed extension and user script run on a local page, and the
# settings page can list extensions, import lines (checked by the helper) and list them.
$cfg = Get-Content $cfgPath -Raw | ConvertFrom-Json
$cfg.settings | Add-Member -NotePropertyName warpEnabled -NotePropertyValue $false -Force
$cfg.settings.useLine = $false
$cfg | ConvertTo-Json -Depth 8 | Set-Content $cfgPath -Encoding utf8NoBOM
$app = "$env:LOCALAPPDATA\UltraLightBrowser"
New-Item -ItemType Directory -Force "$app\extensions\smoketest", "$app\userscripts", site | Out-Null
'{"manifest_version":3,"name":"Smoke Test","version":"1.0","content_scripts":[{"matches":["http://127.0.0.1/*"],"js":["c.js"],"run_at":"document_end"}],"action":{"default_popup":"popup.html"}}' | Set-Content "$app\extensions\smoketest\manifest.json" -Encoding utf8NoBOM
'document.documentElement.dataset.ext = "ran";' | Set-Content "$app\extensions\smoketest\c.js" -Encoding utf8NoBOM
'<!doctype html><title>popup</title><p>popup ok</p>' | Set-Content "$app\extensions\smoketest\popup.html" -Encoding utf8NoBOM
'{"extensions":[{"dir":"smoketest","enabled":true}]}' | Set-Content "$app\extensions\index.json" -Encoding utf8NoBOM
@'
// ==UserScript==
// @name smoke
// @match http://127.0.0.1/*
// @run-at document-end
// ==/UserScript==
document.title = "script-ran"; GM_addStyle("body{outline:1px solid red}"); GM_setValue("k", 7); document.documentElement.dataset.gm = GM_getValue("k");
'@ | Set-Content "$app\userscripts\u1.user.js" -Encoding utf8NoBOM
'{"scripts":[{"id":"u1","name":"smoke","enabled":true}]}' | Set-Content "$app\userscripts\index.json" -Encoding utf8NoBOM
'<!doctype html><title>plain</title><body>test page</body>' | Set-Content site\t.html -Encoding utf8NoBOM
$web = Start-Process python -ArgumentList '-m','http.server','8099','--bind','127.0.0.1','--directory','site' -PassThru -WindowStyle Hidden
$p = Start-Process $Exe -PassThru
Start-Sleep 14
@'
const WS = require('ws');
const open = async (pred) => {
  const list = await (await fetch('http://127.0.0.1:9222/json/list')).json();
  const t = list.find(pred);
  const ws = new WS(t.webSocketDebuggerUrl); await new Promise(r => ws.on('open', r));
  let n = 0; const pend = new Map();
  ws.on('message', m => { const d = JSON.parse(m); if (pend.has(d.id)) { pend.get(d.id)(d.result); pend.delete(d.id); } });
  const send = (method, params = {}) => new Promise(r => { const id = ++n; pend.set(id, r); ws.send(JSON.stringify({id, method, params})); });
  const ev = async (e) => { const r = await send('Runtime.evaluate', {expression: e, awaitPromise: true, returnByValue: true}); return r.exceptionDetails ? 'EXC ' + JSON.stringify(r.exceptionDetails).slice(0, 300) : r.result.value; };
  return { send, ev, ws };
};
(async () => {
  const page = await open(t => t.type === 'page' && t.url.includes('start.html'));
  await page.send('Page.navigate', {url: 'http://127.0.0.1:8099/t.html'});
  await new Promise(r => setTimeout(r, 6000));
  console.log('SMOKE-PAGE', await page.ev('JSON.stringify({title: document.title, ext: document.documentElement.dataset.ext || null, gm: document.documentElement.dataset.gm || null, style: [...document.querySelectorAll("style")].some(s => s.textContent.includes("outline"))})'));
  process.exit(0);
})().catch(e => { console.log('CDP-ERR', e.message); process.exit(0); });
'@ | Set-Content v280.js
node v280.js
# Web pages may not navigate into built-in pages; open settings like a user does.
Keys "^," 4000
@'
const WS = require('ws');
const open = async (pred) => {
  const list = await (await fetch('http://127.0.0.1:9222/json/list')).json();
  const t = list.find(pred);
  const ws = new WS(t.webSocketDebuggerUrl); await new Promise(r => ws.on('open', r));
  let n = 0; const pend = new Map();
  ws.on('message', m => { const d = JSON.parse(m); if (pend.has(d.id)) { pend.get(d.id)(d.result); pend.delete(d.id); } });
  const send = (method, params = {}) => new Promise(r => { const id = ++n; pend.set(id, r); ws.send(JSON.stringify({id, method, params})); });
  const ev = async (e) => { const r = await send('Runtime.evaluate', {expression: e, awaitPromise: true, returnByValue: true}); return r.exceptionDetails ? 'EXC ' + JSON.stringify(r.exceptionDetails).slice(0, 300) : r.result.value; };
  return { send, ev, ws };
};
(async () => {
  const page = await open(t => t.type === 'page' && t.url.includes('settings.html'));
  console.log('SMOKE-EXT', await page.ev('ULB.call("getExtensions").then(r => JSON.stringify(r))'));
  const links = ['trojan://pw@example.com:443?sni=example.com#t1', 'ss://YWVzLTI1Ni1nY206cHc@192.0.2.1:8388#s1', 'vless://00000000-0000-4000-8000-000000000000@example.com:443?type=grpc#bad'].join('\n');
  console.log('SMOKE-ADDLINES', await page.ev(`ULB.call("addLines", {text: ${JSON.stringify(links)}}).then(r => JSON.stringify(r))`));
  console.log('SMOKE-LINES', await page.ev('ULB.call("getLines").then(r => JSON.stringify(r))'));
  console.log('SMOKE-SCRIPTS', await page.ev('ULB.call("getScripts").then(r => JSON.stringify(r.map(s => [s.name, s.enabled, s.sites])))'));
  console.log('SMOKE-SECTIONS', await page.ev('[...document.querySelectorAll("section h2")].map(h => h.textContent).join(",")'));
  console.log('SMOKE-OPENEXT', await page.ev('ULB.call("openExtensionPage", {dir: "smoketest", page: "popup"}).then(r => r, e => "ERR " + e.message)'));
  // v2.10.0: recommended extensions are downloaded from their official source, verified and installed.
  for (const key of ['global-speed', 'proton-vpn']) {
    console.log('SMOKE-REC ' + key, await page.ev(`ULB.call("downloadRecommendedExtension", {key: "${key}"}).then(() => ULB.call("installRecommendedExtension", {key: "${key}"})).then(r => JSON.stringify(r), e => "ERR " + e.message)`));
  }
  await new Promise((r) => setTimeout(r, 5000));
  console.log('SMOKE-REC-LOADED', await page.ev('ULB.call("getExtensions").then(r => JSON.stringify(r.list.map(x => [x.source, x.name, x.loaded, x.proxy, x.error])))'));
  await new Promise(r => setTimeout(r, 3000));
  const list = await (await fetch('http://127.0.0.1:9222/json/list')).json();
  console.log('SMOKE-TARGETS', list.map(t => t.type + ' ' + t.url).join(' | '));
  process.exit(0);
})().catch(e => { console.log('CDP-ERR', e.message); process.exit(0); });
'@ | Set-Content v280b.js
node v280b.js
Shot "20-v280-settings"

# v2.11: assertions on the Rust-backed paths (user scripts, 我的线路 store) through the real native bridge.
# Unlike the steps above this one FAILS the job when something is off.
@'
const WS = require('ws');
const open = async (pred) => {
  const list = await (await fetch('http://127.0.0.1:9222/json/list')).json();
  const t = list.find(pred);
  if (!t) throw new Error('settings page target not found');
  const ws = new WS(t.webSocketDebuggerUrl); await new Promise(r => ws.on('open', r));
  let n = 0; const pend = new Map();
  ws.on('message', m => { const d = JSON.parse(m); if (pend.has(d.id)) { pend.get(d.id)(d.result); pend.delete(d.id); } });
  const send = (method, params = {}) => new Promise(r => { const id = ++n; pend.set(id, r); ws.send(JSON.stringify({id, method, params})); });
  const ev = async (e) => { const r = await send('Runtime.evaluate', {expression: e, awaitPromise: true, returnByValue: true}); if (r.exceptionDetails) throw new Error('EXC ' + JSON.stringify(r.exceptionDetails).slice(0, 300)); return r.result.value; };
  return { ev };
};
let failed = 0;
const check = (name, ok, detail) => { console.log((ok ? 'ASSERT-OK   ' : 'ASSERT-FAIL ') + name + (ok ? '' : '  -> ' + detail)); if (!ok) failed++; };
(async () => {
  const page = await open(t => t.type === 'page' && t.url.includes('settings.html'));
  const call = (cmd, args) => page.ev(`ULB.call(${JSON.stringify(cmd)}, ${JSON.stringify(args || {})}).then(r => JSON.stringify(r === undefined ? null : r), e => JSON.stringify({__err: e.message}))`).then(JSON.parse);

  // user script with a metadata block -> parsed by ulb_us_parse_meta
  const code = '// ==UserScript==\n// @name         SmokeRust\n// @version      1.2.3\n// @match        https://*.smoke-example.org/*\n// @run-at       document-start\n// ==/UserScript==\nwindow.__smoke = 1;\n';
  check('installScript ok', (await call('installScript', {code, name: 'smoke.user.js', sites: ''})) === true, 'install failed');
  const scripts = await call('getScripts');
  const sc = Array.isArray(scripts) ? scripts.find(x => x.name === 'SmokeRust') : null;
  check('script listed with parsed name', !!sc, JSON.stringify(scripts));
  check('script version parsed', !!sc && sc.version === '1.2.3', JSON.stringify(sc));
  check('script @match kept', !!sc && sc.sites.includes('https://*.smoke-example.org/*'), JSON.stringify(sc));
  check('script run-at parsed', !!sc && /start/.test(sc.runAt), JSON.stringify(sc));
  if (sc) {
    check('script can be disabled', (await call('setScriptEnabled', {id: sc.id, enabled: false})) !== null, 'setScriptEnabled');
    const again = (await call('getScripts')).find(x => x.id === sc.id);
    check('disabled flag persisted', !!again && again.enabled === false, JSON.stringify(again));
    await call('removeScript', {id: sc.id});
    check('script removed', !(await call('getScripts')).some(x => x.id === sc.id), 'still listed');
  }

  // plain JavaScript with the sites given separately
  await call('installScript', {code: 'console.log(1)', name: 'plain.js', sites: 'https://plain-smoke.example/*'});
  const plain = (await call('getScripts')).find(x => x.name === 'plain.js' || x.name === 'plain');
  check('plain script installed for the given site', !!plain && plain.sites.some(s => s.includes('plain-smoke.example')), JSON.stringify(plain));
  if (plain) await call('removeScript', {id: plain.id});

  // 我的线路: the earlier step added t1 + s1 and one invalid vless link
  const lines = JSON.stringify(await call('getLines'));
  check('lines store holds t1', lines.includes('t1'), lines.slice(0, 300));
  check('lines store holds s1', lines.includes('s1'), lines.slice(0, 300));
  check('invalid link not stored', !lines.includes('#bad') && !lines.includes('grpc'), lines.slice(0, 300));
  const dup = await call('addLines', {text: 'trojan://pw@example.com:443?sni=example.com#t1'});
  check('re-adding a line is a duplicate', dup && dup.added === 0 && dup.duplicate === 1, JSON.stringify(dup));

  console.log(failed ? 'SMOKE-ASSERT FAILED ' + failed : 'SMOKE-ASSERT PASSED');
  process.exit(failed ? 1 : 0);
})().catch(e => { console.log('ASSERT-ERR', e.message); process.exit(1); });
'@ | Set-Content asserts.js
node asserts.js
$assertExit = $LASTEXITCODE
Stop-Process -Name UltraLightBrowser -Force -ErrorAction SilentlyContinue
Stop-Process $web -Force -ErrorAction SilentlyContinue
"SMOKE-LINESFILE " + (Test-Path "$app\warp\lines.dat") + " old line.dat " + (Test-Path "$app\warp\line.dat")
if ($assertExit -ne 0) { Write-Error "smoke assertions failed"; exit 1 }
