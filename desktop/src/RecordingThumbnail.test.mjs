import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { transformSync } from 'esbuild';

const code = transformSync(readFileSync(new URL('./RecordingThumbnail.tsx', import.meta.url), 'utf8')
  .replace(/^import .*;$/gm, '').replace('export function', 'function'), { loader: 'tsx', jsx: 'transform' }).code;

function mount(responses, visible = true) {
  const effects = [], states = [], timers = [], calls = [], frames = [];
  let closed = 0;
  const context = vm.createContext({
    useRef: () => ({ current: {} }),
    useState: value => { const index = states.length; states.push(value); return [index === 0 ? visible : value, value => { states[index] = value; }]; },
    useEffect: effect => effects.push(effect),
    IntersectionObserver: class { observe() {} disconnect() {} },
    React: { createElement: () => null },
    setTimeout: callback => { timers.push(callback); return timers.length; },
    clearTimeout: () => {},
    request: async (route, data) => {
      calls.push([route, data.id]);
      const response = responses.shift();
      if (response instanceof Error) throw response;
      return response;
    },
    requestWaveform: async id => { calls.push(['project_waveform', id]); return responses.shift(); },
    createThumbnails: url => ({
      frame: async (at, active) => { frames.push([url, at, active()]); return 'data:image/jpeg;test'; },
      close: () => { closed++; },
    }),
  });
  vm.runInContext(code + '\nRecordingThumbnail({ id: "session.json" });', context);
  const cleanup = effects[1]();
  return { states, timers, calls, frames, cleanup, closed: () => closed };
}
const flush = () => new Promise(resolve => setImmediate(resolve));
const ready = { preview_ready: true, project: { duration: 12 }, video_url: 'protected-video' };

test('offscreen recordings do not load video data', async () => {
  const view = mount([ready], false);
  await flush();
  assert.equal(view.calls.length, 0);
  assert.equal(view.frames.length, 0);
});

test('audio recordings load a waveform without opening a video decoder', async () => {
  const waveform = { duration: 2, step: 1, peaks: [0, .5] };
  const view = mount([{ ...ready, project: { audio_only: true, duration: 2 } }, waveform]);
  await flush();
  assert.deepEqual(view.calls, [['project', 'session.json'], ['project_waveform', 'session.json']]);
  assert.equal(view.frames.length, 0);
  assert.equal(view.states[3], waveform);
});

test('recording thumbnail reads a frame and releases its decoder', async () => {
  const view = mount([ready]);
  await flush();
  assert.deepEqual(view.calls, [['project', 'session.json']]);
  assert.deepEqual(view.frames, [['protected-video', 1, true]]);
  assert.equal(view.states[1], 'data:image/jpeg;test');
  assert.equal(view.closed(), 1);
  view.cleanup();
});

test('waits for preview conversion and handles short recordings', async () => {
  const view = mount([{ preview_ready: false, busy: true }, { ...ready, project: { duration: .4 } }]);
  await flush();
  assert.equal(view.frames.length, 0);
  view.timers.shift()();
  await flush();
  assert.equal(view.frames[0][1], .2);
  view.cleanup();
});

test('missing videos and failed previews show a fallback without polling forever', async () => {
  for (const response of [new Error('missing'), { preview_ready: false, busy: false }]) {
    const view = mount([response]);
    await flush();
    assert.equal(view.states[2], true);
    assert.equal(view.timers.length, 0);
    view.cleanup();
  }
});

test('unmounting ignores a pending project response', async () => {
  const view = mount([ready]);
  view.cleanup();
  await flush();
  assert.equal(view.frames.length, 0);
  assert.equal(view.states[1], null);
});
