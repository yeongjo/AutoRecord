// Plays a joined timeline across its source boundaries in the real app and measures what the viewer sees.
// Build first: npm run tauri -- build --debug --no-bundle --config <{"identifier":"com.autorecord.qa"}>
// PROJECT=<name.json in <repo>/bookmarks> node checks/boundary-playback.mjs
// Use copies of real recordings: the clips view autosaves into that project.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';

const output = fileURLToPath(new URL('../.checks/', import.meta.url));
const app = process.env.APP_PATH || process.env.USERPROFILE + '/.cargo-target/debug/autorecord-desktop.exe';
const name = (process.env.PROJECT || 'real.json').replace(/\.json$/, '');
await mkdir(output, { recursive: true });

const port = 9334;
const child = spawn(app, [], { stdio: 'ignore', env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --autoplay-policy=no-user-gesture-required` } });
let socket;
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
try {
  let target;
  for (let i = 0; i < 100 && !target; i++) {
    await sleep(200);
    try { target = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find(t => t.type === 'page'); } catch { /* not listening yet */ }
  }
  assert.ok(target, 'app did not expose its page');
  socket = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise(resolve => socket.addEventListener('open', resolve, { once: true }));
  let id = 0;
  const pending = new Map(), errors = [];
  socket.addEventListener('message', event => {
    const message = JSON.parse(event.data);
    if (message.method === 'Runtime.exceptionThrown') errors.push(message.params.exceptionDetails.text + ' ' + message.params.exceptionDetails.exception?.description);
    const job = pending.get(message.id);
    if (!job) return;
    pending.delete(message.id);
    message.error ? job.reject(new Error(JSON.stringify(message.error))) : job.resolve(message.result);
  });
  const call = (method, params = {}) => new Promise((resolve, reject) => { pending.set(++id, { resolve, reject }); socket.send(JSON.stringify({ id, method, params })); });
  const evaluate = async expression => {
    const result = await call('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
    if (result.exceptionDetails) throw new Error(JSON.stringify(result.exceptionDetails));
    return result.result.value;
  };
  const until = async (expression, seconds = 60) => {
    for (let i = 0; i < seconds * 10; i++) { if (await evaluate(expression)) return; await sleep(100); }
    throw new Error('Condition timed out: ' + expression + '\n' + await evaluate('document.body.innerText'));
  };
  const key = async (key, code, keyCode) => { await evaluate('document.activeElement?.blur()'); for (const type of ['rawKeyDown', 'keyUp']) await call('Input.dispatchKeyEvent', { type, key, code, windowsVirtualKeyCode: keyCode }); };
  const shot = async file => writeFile(output + file, Buffer.from((await call('Page.captureScreenshot', { format: 'png' })).data, 'base64'));

  await call('Runtime.enable'); await call('Page.enable');
  await call('Emulation.setDeviceMetricsOverride', { width: 1360, height: 960, deviceScaleFactor: 1, mobile: false });
  await until(`!!document.querySelector('.sidebar-recording[title="${name}"]')`);
  await evaluate(`document.querySelector('.sidebar-recording[title="${name}"]').click()`);
  await until('!!document.querySelector(".timeline-clip") && !!document.querySelector(".video-stage video")?.duration', 120);
  await until('document.querySelectorAll(".audio-timeline-row").length > 0', 180);
  await evaluate('document.querySelector("#timeline-tab-clips").click()');
  await sleep(3000);

  // Per animation frame: what is on screen, and where the timeline is.
  await evaluate(`(() => {
    const canvas = document.createElement('canvas'); canvas.width = 16; canvas.height = 9;
    const context = canvas.getContext('2d', { willReadFrequently: true });
    window.__probe = () => {
      const videos = [...document.querySelectorAll('.video-stage video')];
      const shown = videos.find(v => v.style.zIndex === '1') ?? videos[0];
      context.clearRect(0, 0, 16, 9);
      if (shown) context.drawImage(shown, 0, 0, 16, 9);
      return { now: performance.now(), // A seek in place keeps the old picture on screen although it cannot be read back then.
        frame: context.getImageData(8, 4, 1, 1).data[3] > 0 || (shown.seeking && shown.readyState > 0),
        clock: document.querySelector('.timeline-heading span').textContent, src: shown?.currentSrc.split('/').slice(-1)[0], at: shown?.currentTime,
        paused: shown?.paused, rate: shown?.playbackRate, muted: shown?.muted, ready: shown?.readyState,
        active: document.querySelector('.timeline-clip.active')?.getAttribute('aria-label') ?? null,
        left: parseFloat(document.querySelector('.playhead')?.style.left ?? 'NaN') };
    };
    window.__log = [];
    requestAnimationFrame(function tick() { window.__log.push(window.__probe()); requestAnimationFrame(tick); });
    return true;
  })()`);

  const run = async rate => {
    // Back to the first clip.
    await evaluate('document.querySelector(".timeline-clip").dispatchEvent(new MouseEvent("dblclick", {bubbles:true, clientX: document.querySelector(".timeline-clip").getBoundingClientRect().x + 1, clientY: document.querySelector(".timeline-track").getBoundingClientRect().y + 100}))');
    await sleep(500);
    await evaluate('window.__log.length = 0');
    const clips = await evaluate('document.querySelectorAll(".timeline-clip").length');
    let shotTaken = false;
    for (let i = 0; i < 1200; i++) {
      await sleep(100);
      const state = await evaluate('window.__probe()');
      if (!shotTaken && state.active === '클립 2') { await shot(`boundary-${rate}x.png`); shotTaken = true; }
      if (i > 20 && state.paused && state.active === `클립 ${clips}`) break;
    }
    const log = await evaluate('window.__log');
    // A stall is a stretch where the picture did not move while playback should be running.
    const moving = log.slice(0, log.findLastIndex((row, i) => i && row.at !== log[i - 1].at) + 1);
    const stalls = [];
    let since = moving[0];
    for (let i = 1; i < moving.length; i++) {
      if (moving[i].at !== since.at || moving[i].src !== since.src) { if (moving[i].now - since.now > 250) stalls.push({ ms: Math.round(moving[i].now - since.now), clock: since.clock, src: since.src }); since = moving[i]; }
    }
    const report = {
      rate, frames: moving.length, seconds: +((moving.at(-1).now - moving[0].now) / 1000).toFixed(1),
      blankFrames: moving.filter(row => !row.frame).length,
      stalls, reached: log.at(-1).active, rates: [...new Set(moving.map(row => row.rate))],
      sources: moving.map(row => row.src).filter((src, i, all) => src !== all[i - 1]),
      clipsSeen: moving.map(row => row.active).filter((active, i, all) => active !== all[i - 1]),
    };
    console.log(JSON.stringify(report));
    assert.equal(report.reached, `클립 ${clips}`, `${rate}x stopped before the last clip`);
    assert.deepEqual(report.rates, [rate], 'playback rate was not kept');
    return report;
  };

  const reports = [];
  reports.push(await run(1));
  await key('s', 'KeyS', 83); await key('s', 'KeyS', 83);
  reports.push(await run(1.6));
  assert.deepEqual(errors, []);
  if (!process.env.MEASURE_ONLY) for (const report of reports) {
    assert.equal(report.blankFrames, 0, `${report.rate}x showed blank frames`);
    assert.deepEqual(report.stalls, [], `${report.rate}x stalled`);
  }
  console.log('Done.');
} finally {
  socket?.close();
  child.kill();
}
