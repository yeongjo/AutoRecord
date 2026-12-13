import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { copyFile, mkdir, mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';

// Run checks/preview.py and Vite before this browser regression check.
const output = fileURLToPath(new URL('../.checks/', import.meta.url));
await mkdir(output, { recursive: true });
// Serve the synthetic video from Vite so canvas thumbnails can read it.
const fixture = JSON.parse(await readFile(output + 'state.json', 'utf8'));
await copyFile(fixture.state.project.video, output + 'synthetic.mp4');
fixture.state.video_url = '/.checks/synthetic.mp4';
await writeFile(output + 'state.json', JSON.stringify(fixture));
const profile = await mkdtemp(fileURLToPath(new URL('../../.setup-temp/keyboard-browser-', import.meta.url)));
const browser = spawn(process.env.CHROME_PATH || 'C:/Program Files/Google/Chrome/Application/chrome.exe', [
  '--headless=new', '--no-first-run', '--no-default-browser-check', '--autoplay-policy=no-user-gesture-required',
  '--remote-debugging-port=0', '--user-data-dir=' + profile,
], { windowsHide: true, stdio: ['ignore', 'ignore', 'pipe'] });
let socket;
try {
  const endpoint = await new Promise((resolve, reject) => {
    let stderr = '';
    const timer = setTimeout(() => reject(new Error('Browser did not start: ' + stderr)), 15000);
    browser.on('error', error => { clearTimeout(timer); reject(error); });
    browser.on('exit', code => { clearTimeout(timer); reject(new Error(`Browser exited (${code}): ${stderr}`)); });
    browser.stderr.on('data', data => {
      stderr += data;
      const match = stderr.match(/DevTools listening on (ws:\/\/\S+)/);
      if (match) { clearTimeout(timer); resolve(match[1]); }
    });
  });
  const port = new URL(endpoint).port;
  const page = await fetch(`http://127.0.0.1:${port}/json/new?about:blank`, { method: 'PUT' }).then(r => r.json());
  socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise(resolve => socket.addEventListener('open', resolve, { once: true }));
  let id = 0;
  const pending = new Map();
  const dialogs = [];
  socket.addEventListener('message', event => {
    const message = JSON.parse(event.data);
    if (message.method === 'Page.javascriptDialogOpening') {
      dialogs.push(message.params.message);
      console.error('Browser dialog:', message.params.message);
      socket.send(JSON.stringify({ id: ++id, method: 'Page.handleJavaScriptDialog', params: { accept: false } }));
    }
    const job = pending.get(message.id);
    if (!job) return;
    pending.delete(message.id);
    clearTimeout(job.timer);
    if (message.error) job.reject(new Error(JSON.stringify(message.error)));
    else job.resolve(message.result);
  });
  const call = (method, params = {}) => new Promise((resolve, reject) => {
    const request = ++id;
    const timer = setTimeout(() => { pending.delete(request); reject(new Error(method + ' timed out')); }, 15000);
    pending.set(request, { resolve, reject, timer });
    socket.send(JSON.stringify({ id: request, method, params }));
  });
  const evaluate = async expression => {
    const result = await call('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
    if (result.exceptionDetails) throw new Error(JSON.stringify(result.exceptionDetails));
    return result.result.value;
  };
  await call('Page.enable');
  const until = async expression => {
    for (let attempt = 0; attempt < 100; attempt++) {
      if (await evaluate(expression)) return;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    throw new Error('Condition timed out: ' + expression + '\n' + await evaluate('JSON.stringify({url:location.href,body:document.body.innerText,video:document.querySelector("video")?.error?.message})'));
  };
  const key = async (key, code, autoRepeat = false, type = 'keyDown') => call('Input.dispatchKeyEvent', { type, key, code, autoRepeat });
  const space = async () => { await key(' ', 'Space'); await key(' ', 'Space', false, 'keyUp'); };
  const click = async selector => {
    const position = await evaluate(`(() => { const r = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect(); return {x:r.x+r.width/2,y:r.y+r.height/2}; })()`);
    await call('Input.dispatchMouseEvent', { type: 'mousePressed', ...position, button: 'left', clickCount: 1 });
    await call('Input.dispatchMouseEvent', { type: 'mouseReleased', ...position, button: 'left', clickCount: 1 });
  };
  await call('Emulation.setDeviceMetricsOverride', { width: 1440, height: 1000, deviceScaleFactor: 1, mobile: false });
  await call('Page.navigate', { url: (process.env.CHECK_URL || 'http://127.0.0.1:1420') + '/checks/timeline.html' });
  await until('document.querySelector("video")?.readyState >= 2');
  for (const tab of ['clips', 'source']) {
    await evaluate('document.querySelector("video").pause(); document.querySelector("video").currentTime = 1;');
    await click('#timeline-tab-' + tab);
    assert.equal(await evaluate('document.activeElement.id'), 'timeline-tab-' + tab);
    await space();
    await until('!document.querySelector("video").paused');
    await key(' ', 'Space', true);
    assert.equal(await evaluate('document.querySelector("video").paused'), false, 'Holding Space must not toggle repeatedly');
    await space();
    assert.equal(await evaluate('document.querySelector("video").paused'), true);
  }
  await key('ArrowRight', 'ArrowRight');
  assert.equal(await evaluate('document.activeElement.id'), 'timeline-tab-clips');
  assert.equal(await evaluate('document.activeElement.getAttribute("aria-selected")'), 'true');
  await space();
  await until('!document.querySelector("video").paused');
  await click('#timeline-tab-clips');
  assert.equal(await evaluate('document.querySelector("video").paused'), false, 'Clicking the selected tab must preserve playback');
  await space();
  await evaluate('document.querySelector(".timeline-heading input").focus()');
  await space();
  assert.equal(await evaluate('document.querySelector("video").paused'), true, 'Inputs retain their keyboard behavior');
  await evaluate('const modal = document.createElement("dialog"); modal.innerHTML = "<button>Close</button>"; document.body.append(modal); modal.showModal()');
  await space();
  assert.equal(await evaluate('document.querySelector("video").paused'), true, 'Modal must block editor shortcuts');
  await evaluate('document.querySelector("dialog").remove()');
  await click('.zoom-control button[aria-label="타임라인 확대"]');
  assert.equal(await evaluate('document.querySelector(".zoom-value").textContent'), '125%');
  await click('.zoom-value');
  assert.equal(await evaluate('document.querySelector(".zoom-value").textContent'), '100%');
  // Playhead selection, Delete without a click, multi-selection, IME-style keydown.
  const selected = () => evaluate('[...document.querySelectorAll(".timeline-clip.active strong")].map(e => e.textContent).join()');
  const count = () => evaluate('document.querySelectorAll(".timeline-clip").length');
  const at = seconds => evaluate(`document.querySelector("video").pause(); document.querySelector("video").currentTime = ${seconds}`);
  const expectSelected = async names => { for (let i = 0; i < 30 && await selected() !== names; i++) await new Promise(r => setTimeout(r, 100)); assert.equal(await selected(), names); };
  await click('#timeline-tab-source');
  await at(1); await expectSelected('클립 1');
  await at(5); await expectSelected('');
  await at(9); await expectSelected('클립 3');
  const clickClip = async (name, modifiers = 0) => {
    const position = await evaluate(`(() => { const r = document.querySelector('[aria-label="${name}"]').getBoundingClientRect(); return {x:r.x+r.width/2,y:r.y+r.height/2}; })()`);
    for (const type of ['mousePressed', 'mouseReleased']) await call('Input.dispatchMouseEvent', { type, ...position, button: 'left', clickCount: 1, modifiers });
  };
  await clickClip('클립 1'); await clickClip('클립 3', 8);
  await expectSelected('클립 1,클립 3');
  await at(1.5); await new Promise(r => setTimeout(r, 500));
  assert.equal(await selected(), '클립 1,클립 3', 'Seeking keeps a multi-selection');
  await clickClip('클립 1');
  await expectSelected('클립 1');
  await evaluate('document.querySelector(".timeline-heading input").focus()');
  await clickClip('클립 3');
  assert.notEqual(await evaluate('document.activeElement.type'), 'range', 'A timeline click releases field focus');
  await at(9); await expectSelected('클립 3');
  await evaluate('document.querySelector("video").playbackRate = 1');
  const ime = async code => { for (const type of ['rawKeyDown', 'keyUp']) await call('Input.dispatchKeyEvent', { type, key: 'Process', code, windowsVirtualKeyCode: 229 }); };
  await ime('KeyS');
  assert.equal(await evaluate('document.querySelector("video").playbackRate'), 1.3, 'IME keydown reaches the shortcut');
  await click('.zoom-value');
  await key('Delete', 'Delete');
  await until('document.querySelectorAll(".timeline-clip").length === 1');
  assert.equal(await count(), 1);
  await evaluate('document.querySelector(".auto-settings").open = true');
  await until('document.querySelectorAll(".timeline-clip .clip-thumbnails img").length >= 1');
  for (const width of [1440, 900, 640]) {
    await call('Emulation.setDeviceMetricsOverride', { width, height: 1000, deviceScaleFactor: 1, mobile: false });
    assert.equal(await evaluate('document.documentElement.scrollWidth <= innerWidth'), true, `Layout overflows at ${width}px`);
    if (width === 1440) {
      await call('Emulation.setDeviceMetricsOverride', { width, height: 1300, deviceScaleFactor: 1, mobile: false });
      const metrics = await call('Page.getLayoutMetrics');
      const shot = await call('Page.captureScreenshot', { format: 'png', captureBeyondViewport: true, clip: { x: 0, y: 0, width, height: metrics.cssContentSize.height, scale: 1 } });
      await writeFile(output + 'editor-refined.png', Buffer.from(shot.data, 'base64'));
    }
  }
  assert.deepEqual(dialogs, [], 'Playback must not produce error dialogs');
  console.log('Passed: tab click + Space, repeat, arrows, selected tab, input/modal guards, playhead selection, Delete, IME keys, and 3 viewport widths.');
} finally {
  socket?.close();
  browser.kill();
}
