// Drives the real desktop app: join recordings by dragging and by the + button, play across them, export.
// Build first: npm run tauri -- build --debug --no-bundle --config <{"identifier":"com.autorecord.qa"}>
// Uses synthetic recordings in <repo>/bookmarks (debug builds keep their data there), which must be empty.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { mkdir, readdir, readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const data = root + 'bookmarks/';
const output = fileURLToPath(new URL('../.checks/', import.meta.url));
const ffmpeg = root + 'desktop/src-tauri/resources/media/ffmpeg.exe';
const app = process.env.APP_PATH || process.env.USERPROFILE + '/.cargo-target/debug/autorecord-desktop.exe';
await mkdir(output, { recursive: true });
await mkdir(data, { recursive: true });
assert.deepEqual(await readdir(data), [], 'bookmarks/ must be empty so no real recording is touched');

const make = async (name, source, seconds, tracks, clips) => {
  const inputs = tracks.flatMap((_, i) => ['-f', 'lavfi', '-i', `sine=f=${300 + i * 200}:d=${seconds}`]);
  const maps = tracks.flatMap((track, i) => ['-map', String(i + 1), `-metadata:s:a:${i}`, `handler_name=${track}`]);
  const video = data + name + '.mp4';
  execFileSync(ffmpeg, ['-v', 'error', '-f', 'lavfi', '-i', `${source}:d=${seconds}`, ...inputs, '-map', '0', ...maps,
    '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-aac_coder', 'fast', video]);
  await writeFile(data + name + '.json', JSON.stringify({ version: 1, video, duration: seconds, audio_only: false, bookmarks: [], sample_count: 0, clips }));
};
const clip = (start, end) => ({ start, end, selected: true, bookmarks: [] });
await make('20261213-100000', 'testsrc2=s=1280x720:r=30', 12, ['게임', '마이크'], [clip(1, 4), clip(6, 9)]);
await make('20261213-110000', 'smptebars=s=640x480:r=60', 8, ['게임'], [clip(1, 3)]);
await make('20261213-120000', 'testsrc=s=1920x1080:r=24', 6, ['채팅'], [clip(2, 5)]);
const originals = await Promise.all(['20261213-110000.mp4', '20261213-110000.json', '20261213-120000.json'].map(name => readFile(data + name)));

const port = 9333;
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
  let id = 0, intercepted = null;
  const pending = new Map(), errors = [];
  socket.addEventListener('message', event => {
    const message = JSON.parse(event.data);
    if (message.method === 'Input.dragIntercepted') intercepted = message.params.data;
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
  const until = async (expression, seconds = 30) => {
    for (let i = 0; i < seconds * 10; i++) { if (await evaluate(expression)) return; await sleep(100); }
    throw new Error('Condition timed out: ' + expression + '\n' + await evaluate('document.body.innerText'));
  };
  const rect = selector => evaluate(`(() => { const e = document.querySelector(${JSON.stringify(selector)}); e.scrollIntoView({block:'nearest'}); const r = e.getBoundingClientRect(); return {x:r.x,y:r.y,width:r.width,height:r.height}; })()`);
  const mouse = (type, x, y, extra = {}) => call('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1, ...extra });
  const clickAt = async (x, y) => { await mouse('mouseMoved', x, y, { button: 'none' }); await mouse('mousePressed', x, y); await mouse('mouseReleased', x, y); };
  const click = async selector => { const r = await rect(selector); await clickAt(r.x + r.width / 2, r.y + r.height / 2); };
  const shot = async name => writeFile(output + name, Buffer.from((await call('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
  const key = async (key, code, keyCode) => { for (const type of ['rawKeyDown', 'keyUp']) await call('Input.dispatchKeyEvent', { type, key, code, windowsVirtualKeyCode: keyCode }); };

  await call('Runtime.enable'); await call('Page.enable');
  await call('Emulation.setDeviceMetricsOverride', { width: 1360, height: 960, deviceScaleFactor: 1, mobile: false });
  const row = name => `.sidebar-recording[title="${name}"]`;
  await until(`!!document.querySelector('${row('20261213-100000')}')`);
  await click(row('20261213-100000'));
  await until('document.querySelectorAll(".timeline-clip").length === 2 && !!document.querySelector("video")?.duration');
  await click('#timeline-tab-clips');
  await evaluate('document.querySelector(".timeline-viewport").scrollIntoView({block:"center"})');
  // Zoom out so that there is room around the clips.
  await click('.zoom-control button[aria-label="타임라인 축소"]'); await click('.zoom-control button[aria-label="타임라인 축소"]');

  // A real mouse drag from the sidebar to between the two clips.
  await call('Input.setInterceptDrags', { enabled: true });
  const from = await rect(row('20261213-110000'));
  await mouse('mouseMoved', from.x + 30, from.y + from.height / 2, { button: 'none' });
  await mouse('mousePressed', from.x + 30, from.y + from.height / 2);
  for (let step = 1; step <= 5 && !intercepted; step++) { await mouse('mouseMoved', from.x + 30 + step * 8, from.y + from.height / 2, { buttons: 1 }); await sleep(50); }
  assert.ok(intercepted, 'the recording did not start a drag');
  const second = await rect('.timeline-clip[aria-label="클립 2"]');
  const at = { x: second.x + 6, y: second.y + second.height / 2 };
  for (const type of ['dragEnter', 'dragOver']) await call('Input.dispatchDragEvent', { type, ...at, data: intercepted });
  await until('!!document.querySelector(".drop-indicator")', 5);
  const indicator = await rect('.drop-indicator');
  assert.ok(Math.abs(indicator.x - second.x) < 6, `indicator ${indicator.x} is not between the clips ${second.x}`);
  await shot('join-drop-indicator.png');
  await call('Input.dispatchDragEvent', { type: 'drop', ...at, data: intercepted });
  await mouse('mouseReleased', at.x, at.y);
  await call('Input.setInterceptDrags', { enabled: false });
  await until('document.querySelectorAll(".timeline-clip").length === 3');
  const project = async () => JSON.parse(await readFile(data + '20261213-100000.json', 'utf8'));
  let saved = await project();
  assert.deepEqual(saved.clips.map(c => [c.start, c.end]), [[1, 4], [5, 7], [14, 17]]);
  assert.deepEqual(saved.parts.map(p => p.video.slice(-19, -4)), ['20261213-100000', '20261213-110000', '20261213-100000']);
  assert.equal(await evaluate('!!document.querySelector(".drop-indicator")'), false);

  // The + button appends at the end.
  const third = await rect(row('20261213-120000'));
  await mouse('mouseMoved', third.x + 20, third.y + third.height / 2, { button: 'none' });
  await sleep(200);
  await shot('join-add-button.png');
  await click(`.sidebar-add[aria-label="20261213-120000 타임라인에 추가"]`);
  await until('document.querySelectorAll(".timeline-clip").length === 4');
  saved = await project();
  assert.equal(saved.duration, 26);
  assert.deepEqual(saved.audio_tracks.map(t => t.name), ['게임', '마이크', '채팅']);
  await until('document.querySelectorAll(".audio-timeline-row").length === 3 && !document.querySelector(".audio-timeline-row .waveform-loading")', 60);
  await until('document.querySelectorAll(".timeline-clip .clip-thumbnails img").length >= 4', 60);

  // Continuous playback of the clips view crosses all three recordings.
  await evaluate('document.querySelector(".react-editor").scrollIntoView()');
  await evaluate(`window.__seen = []; const v = document.querySelector("video"); v.muted = false;
    v.addEventListener("loadedmetadata", () => window.__seen.push(v.videoWidth)); true`);
  await evaluate('document.querySelector("video").currentTime = 1.0');
  await evaluate('document.activeElement.blur()');
  await click('#timeline-tab-clips');
  await key(' ', 'Space', 32);
  await until('window.__seen.join().includes("640,1280,1920")', 40);
  await until('document.querySelector("video").paused', 20);
  assert.equal(await evaluate('window.__seen.join()'), '640,1280,1920');
  await shot('join-playback.png');

  // Q trims and Delete removes on the joined timeline; autosave writes it.
  const playhead = seconds => evaluate(`(() => { const t = document.querySelector('.timeline-track'); const clips = [...document.querySelectorAll('.timeline-clip')];
    const r = clips[${seconds}].getBoundingClientRect(); return {x:r.x + r.width/2, y: t.getBoundingClientRect().y + 15}; })()`);
  await evaluate('document.querySelector(".timeline-viewport").scrollIntoView({block:"center"})');
  let point = await playhead(1); await clickAt(point.x, point.y); await sleep(400);
  await key('q', 'KeyQ', 81); await sleep(200);
  point = await playhead(3); await clickAt(point.x, point.y); await sleep(400);
  await key('Delete', 'Delete', 46);
  await until('document.querySelectorAll(".timeline-clip").length === 3');
  await sleep(3500);
  saved = await project();
  const kept = saved.clips.filter(c => c.selected);
  assert.equal(kept.length, 3, 'autosave kept the deletion');
  assert.ok(kept[1].start > 5.5 && kept[1].start < 6.5, 'autosave kept the trim: ' + kept[1].start);

  // Shift+click selects a range across recordings.
  const center = async name => { const r = await rect(`.timeline-clip[aria-label="${name}"]`); return [r.x + r.width / 2, r.y + r.height / 2]; };
  const names = await evaluate('[...document.querySelectorAll(".timeline-clip")].map(e => e.getAttribute("aria-label"))');
  await clickAt(...await center(names[0]));
  const last = await center(names[2]);
  await mouse('mousePressed', ...last, { modifiers: 8 }); await mouse('mouseReleased', ...last, { modifiers: 8 });
  await until('document.querySelectorAll(".timeline-clip.active").length === 3', 5);
  await shot('join-selection.png');

  // Reopening restores the joined timeline.
  await click('.quiet-button');
  await until('!document.querySelector(".react-editor")');
  await call('Page.reload');
  await until(`!!document.querySelector('${row('20261213-100000')}')`);
  await click(row('20261213-100000'));
  await until('document.querySelectorAll(".timeline-clip").length === 3 && document.querySelectorAll(".audio-timeline-row").length === 3', 60);
  assert.equal(await evaluate('document.querySelector(".timeline-heading .duration").textContent'), '/ 00:00:26');

  await click('.editor-file-actions .primary');
  await until('!!document.querySelector(".export-result")', 120);
  const exported = await evaluate('document.querySelector(".export-result code").textContent');
  const probe = JSON.parse(execFileSync(root + 'desktop/src-tauri/resources/media/ffprobe.exe', ['-v', 'error', '-show_format', '-show_streams', '-of', 'json', exported]).toString());
  const video = probe.streams.find(s => s.codec_type === 'video');
  assert.deepEqual([video.width, video.height, probe.streams.length], [1920, 1080, 2]);
  const expected = kept.reduce((sum, c) => sum + c.end - c.start, 0);
  assert.ok(Math.abs(Number(probe.format.duration) - expected) < .3, `${probe.format.duration} != ${expected}`);
  await evaluate('window.scrollTo(0, 0)');
  await shot('join-exported.png');

  const after = await Promise.all(['20261213-110000.mp4', '20261213-110000.json', '20261213-120000.json'].map(name => readFile(data + name)));
  after.forEach((bytes, i) => assert.ok(bytes.equals(originals[i]), 'a joined recording was modified'));
  assert.deepEqual(errors, []);
  console.log(`Passed: real drag + indicator, + button, playback ${'640→1280→1920'}, Q, Delete, autosave, Shift+click, reopen, export ${video.width}x${video.height} ${probe.format.duration}s, originals unchanged.`);
} finally {
  socket?.close();
  child.kill();
}
