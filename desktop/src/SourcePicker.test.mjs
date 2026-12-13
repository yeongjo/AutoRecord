import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { transformSync } from 'esbuild';

const code = transformSync(readFileSync(new URL('./SourcePicker.tsx', import.meta.url), 'utf8')
  .replace(/^import .*;$/gm, '').replace('export function', 'function'), { loader: 'tsx', jsx: 'transform' }).code;
function mount(selected, response) {
  const states = [], effects = [], calls = [];
  const context = vm.createContext({
    useState: value => { const index = states.length; states.push(value); return [value, value => { states[index] = value; }]; },
    useRef: () => ({ current: { showModal() {} } }),
    useEffect: effect => effects.push(effect),
    React: { createElement: () => null },
    request: (route, data) => { calls.push([route, data.kind]); return response; },
    selected,
  });
  vm.runInContext(code + '\nSourcePicker({ selected, choose() {}, close() {} });', context);
  effects[0]();
  return { states, calls, cleanup: effects[1]() };
}
const flush = () => new Promise(resolve => setImmediate(resolve));

test('loads the selected source tab and shows returned thumbnails', async () => {
  const sources = [{ kind: 'window', id: '42', name: 'Editor', thumbnail: 'data:image/bmp;base64,test' }];
  const view = mount(sources[0], Promise.resolve(sources));
  await flush();
  assert.deepEqual(view.calls, [['capture_sources', 'window']]);
  assert.equal(view.states[1], sources);
  assert.equal(view.states[2], false);
});
test('reports source errors and ignores responses after closing', async () => {
  const failed = mount(null, Promise.reject(new Error('capture unavailable')));
  await flush();
  assert.equal(failed.states[3], 'Error: capture unavailable');
  assert.equal(failed.states[2], false);
  let finish;
  const closed = mount(null, new Promise(resolve => { finish = resolve; }));
  closed.cleanup();
  finish([{ id: '1' }]);
  await flush();
  assert.equal(closed.states[1].length, 0);
});
