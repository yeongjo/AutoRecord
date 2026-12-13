import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { transformSync } from 'esbuild';

const compile = file => transformSync(readFileSync(new URL(file, import.meta.url), 'utf8').replace(/^import .*;$/gm, '').replaceAll('export ', ''), { loader: 'tsx', jsx: 'transform' }).code;

test('waveform requests wait for background work, stop on cancellation and report failures', async () => {
  const responses = [{ busy: true }, { duration: 2, step: 1, peaks: [0, .5] }];
  let calls = 0;
  const context = vm.createContext({
    invoke: async () => { calls++; return responses.shift(); },
    setTimeout: callback => { callback(); },
  });
  vm.runInContext(compile('./api.ts'), context);
  const load = vm.runInContext('requestWaveform', context);
  assert.equal((await load('audio.json', () => true)).peaks[1], .5);
  assert.equal(calls, 2);
  assert.equal(await load('audio.json', () => false), null);
  assert.equal(calls, 2);
  responses.push({ error: 'decode failed' });
  await assert.rejects(load('audio.json', () => true), /decode failed/);
});

test('waveforms show actual peaks within the edited interval and bound SVG complexity', () => {
  const context = vm.createContext({ React: { createElement: (type, props, ...children) => ({ type, props, children }) } });
  vm.runInContext(compile('./Waveform.tsx'), context);
  const render = vm.runInContext('Waveform', context);
  const data = { duration: 4, step: 1, peaks: [0, .2, .8, .1] };
  const waveform = render({ data, start: 2, end: 3 });
  assert.equal(waveform.props['aria-label'], '오디오 파형');
  assert.equal(waveform.children[0].props.d.split('M').length - 1, 1);
  assert.ok(waveform.children[0].props.d.includes('V88.4'));
  const long = render({ data: { duration: 20000, step: 1, peaks: Array(20000).fill(.5) } });
  assert.equal(long.children[0].props.d.split('M').length - 1, 1000);
});
