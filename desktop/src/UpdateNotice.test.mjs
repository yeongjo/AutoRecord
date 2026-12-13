import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { transformSync } from 'esbuild';
const code = transformSync(readFileSync(new URL('./UpdateNotice.tsx', import.meta.url), 'utf8').replace(/^import .*;$/gm, '').replace('export function', 'function'), { loader: 'tsx' }).code;
const flush = () => new Promise(resolve => setImmediate(resolve));
function mount(invoke) {
  const states = [], effects = [];
  let cursor = 0;
  let onAvailable;
  const context = vm.createContext({ invoke,
    listen: async (_event, callback) => { onAvailable = callback; return () => {}; },
    React: { createElement: (type, props, ...children) => ({ type, props, children }) },
    useState: initial => { const i = cursor++; if (!(i in states)) states[i] = initial; return [states[i], v => { states[i] = v; }]; },
    useEffect: effect => effects.push(effect), setInterval: () => 1, clearInterval() {},
  });
  vm.runInContext(code, context);
  const render = () => { cursor = 0; return vm.runInContext('UpdateNotice()', context); };
  render(); const cleanup = effects[0]();
  return { states, render, cleanup, available: version => onAvailable({ payload: version }) };
}
test('downloads automatically but installs only after clicking; busy rejection allows retry', async () => {
  const calls = [];
  const view = mount(async command => { calls.push(command); if (command === 'prepare_update') return '0.2.0'; throw new Error('busy'); });
  await flush();
  assert.deepEqual(calls, ['prepare_update']);
  view.render().children.find(child => child?.type === 'button').props.onClick();
  await flush();
  assert.deepEqual(calls, ['prepare_update', 'install_update']);
  assert.equal(view.states[1], false);
  assert.match(view.states[2], /busy/);
  view.cleanup();
});
test('offline checks stay silent and unmounted views ignore downloads', async () => {
  const offline = mount(async () => { throw new Error('offline'); }); await flush();
  assert.equal(offline.render(), null); assert.equal(offline.states[2], ''); offline.cleanup();
  let finish;
  const pending = mount(() => new Promise(resolve => { finish = resolve; }));
  await flush();
  pending.cleanup(); finish('0.2.0'); await flush(); assert.equal(pending.states[0], null);
});

test('startup check shows a new version before download finishes and hides a failed download', async () => {
  let finish, fail;
  const calls = [];
  const view = mount(command => { calls.push(command); return new Promise((resolve, reject) => { finish = resolve; fail = reject; }); });
  await flush();
  assert.deepEqual(calls, ['prepare_update']);
  view.available('0.2.0');
  assert.match(view.render().children.join(''), /0\.2\.0.*다운로드 중/);
  assert.equal(view.render().children.some(child => child?.type === 'button'), false);
  finish('0.2.0'); await flush();
  assert.ok(view.render().children.some(child => child?.type === 'button'));
  view.cleanup();

  const failed = mount(() => new Promise((_resolve, reject) => { fail = reject; }));
  await flush(); failed.available('0.2.0'); fail(new Error('offline')); await flush();
  assert.equal(failed.render(), null);
  failed.cleanup();
});
