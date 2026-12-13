import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { transformSync } from 'esbuild';
const code = transformSync(readFileSync(new URL('./IdlePreview.tsx', import.meta.url), 'utf8').replace(/^import .*;$/gm, '').replace('export function', 'function'), { loader: 'tsx', jsx: 'transform' }).code;
const flush = () => new Promise(resolve => setImmediate(resolve));
test('desktop bridge allows the idle preview request', () => {
  const bridge = readFileSync(new URL('../src-tauri/src/main.rs', import.meta.url), 'utf8');
  const allowed = bridge.slice(bridge.indexOf('if !['), bridge.indexOf('.contains(&route)'));
  assert.ok(allowed.includes('"capture_preview"'));
});
function mount({ hidden = false, focused = true, request = async () => ({ preview: 'new frame' }) } = {}) {
  const states = [], effects = [], calls = [], timers = [];
  let cursor = 0;
  const context = vm.createContext({
    React: { createElement: (type, props, ...children) => ({ type, props, children }) },
    useState: initial => { const i = cursor++; if (!(i in states)) states[i] = initial; return [states[i], value => { states[i] = value; }]; },
    useEffect: effect => effects.push(effect),
    document: { hidden, hasFocus: () => focused },
    setTimeout: (callback, delay) => { timers.push({ callback, delay }); return 1; }, clearTimeout() {},
    request: (route, data) => { calls.push([route, data]); return request(route, data); },
    source: { kind: 'window', id: '42', thumbnail: 'initial frame' },
  });
  vm.runInContext(code, context);
  vm.runInContext('IdlePreview({ source })', context);
  return { states, calls, timers, cleanup: effects[0]() };
}
test('idle preview fetches only the selected source and slows down without focus', async () => {
  for (const focused of [true, false]) {
    const view = mount({ focused }); await flush();
    assert.equal(view.calls[0][0], 'capture_preview');
    assert.deepEqual(JSON.parse(JSON.stringify(view.calls[0][1])), { kind: 'window', id: '42' });
    assert.equal(view.states[0], 'new frame');
    assert.equal(view.timers[0].delay, focused ? 2000 : 10000);
    view.cleanup();
  }
  const hidden = mount({ hidden: true }); await flush();
  assert.equal(hidden.calls.length, 0);
  hidden.cleanup();
});
test('idle preview clears unavailable frames and ignores responses after unmount', async () => {
  const failed = mount({ request: async () => { throw new Error('closed'); } }); await flush();
  assert.equal(failed.states[0], ''); assert.ok(failed.states[1]); failed.cleanup();
  let finish;
  const pending = mount({ request: () => new Promise(resolve => { finish = resolve; }) });
  pending.cleanup(); finish({ preview: 'stale frame' }); await flush();
  assert.equal(pending.states[0], 'initial frame'); assert.equal(pending.timers.length, 0);
});
