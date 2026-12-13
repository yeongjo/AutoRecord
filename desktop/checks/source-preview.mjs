import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtemp, readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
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
  const css = await readFile(new URL('../src/style.css', import.meta.url), 'utf8');
  const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="160" height="320"><rect width="160" height="320" fill="white"/></svg>';
  const html = `<style>${css}</style><button class="source-card" style="width:240px"><span class="source-preview"><img src="data:image/svg+xml,${encodeURIComponent(svg)}"></span><span class="source-name">Portrait window</span></button>`;
  const { frameTree } = await call('Page.getFrameTree');
  await call('Page.setDocumentContent', { frameId: frameTree.frame.id, html });
  const result = await evaluate(`new Promise(resolve => { const img = document.querySelector('img'); const check = () => { const outer = img.parentElement.getBoundingClientRect(), inner = img.getBoundingClientRect(); resolve({ outer: { width: outer.width, height: outer.height }, inner: { width: inner.width, height: inner.height }, fit: getComputedStyle(img).objectFit, loaded: img.naturalHeight }); }; if (img.complete) check(); else img.onload = check; })`);
  assert.equal(result.loaded, 320);
  assert.equal(result.fit, 'contain');
  assert.ok(Math.abs(result.outer.width / result.outer.height - 16 / 9) < .01);
  assert.ok(result.inner.height <= result.outer.height + 1);
  console.log('Portrait source preview fits completely inside the card:', result);
} finally { socket?.close(); browser.kill(); }
