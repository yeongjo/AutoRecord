import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { transformSync } from 'esbuild';
import { scoreHeight, scoreTicks } from './scoreScale.ts';

const code = transformSync(readFileSync(new URL('./LiveMonitor.tsx', import.meta.url), 'utf8')
  .replace(/^import .*;$/gm, '').replace('export function', 'function'), { loader: 'tsx', jsx: 'transform' }).code;
function nodes(tree) {
  if (!tree || typeof tree !== 'object') return [];
  if (Array.isArray(tree)) return tree.flatMap(nodes);
  return [tree, ...tree.children.flatMap(nodes)];
}
test('live graph shows scores and volume, and slider sends the latest value while a request is pending', async () => {
  const calls = [], errors = [];
  let finish;
  const context = vm.createContext({
    scoreHeight, scoreTicks,
    React: { createElement: (type, props, ...children) => ({ type, props: props ?? {}, children }) },
    useState: initial => [initial, () => {}],
    useRef: initial => ({ current: initial }),
    request: (route, data) => { calls.push([route, data.threshold, data.hits, data.checks_per_second]); return calls.length === 1 ? new Promise(resolve => { finish = resolve; }) : Promise.resolve(); },
    timecode: seconds => String(seconds),
    capture: { seconds: 70, threshold: .12, live_samples: [
      { seconds: 1, source: 'audio_1', laughter_score: .9, rms_dbfs: -10 },
      { seconds: 69, source: 'audio_1', laughter_score: .4, rms_dbfs: -20 },
      { seconds: 69, source: 'audio_2', laughter_score: .2, rms_dbfs: -30 },
    ] },
    report: error => errors.push(error),
  });
  vm.runInContext(code, context);
  const tree = vm.runInContext('LiveMonitor({ capture, report })', context);
  const elements = nodes(tree);
  assert.equal(elements.some(node => node.props.className === 'capture-preview-heading'), false);
  assert.equal(elements.filter(node => node.type === 'polyline')[0].props.points.split(' ').length, 1);
  assert.equal(Number(elements.filter(node => node.type === 'polyline')[0].props.points.split(',')[1]), 10);
  assert.equal(Number(elements.filter(node => node.type === 'polyline')[1].props.points.split(',')[1]), 55);
  const guide = elements.find(node => node.props.className === 'score-threshold');
  assert.equal(guide.props.y1, 100 - scoreHeight(.12, .4) * 90);
  assert.deepEqual(elements.filter(node => node.type === 'meter').map(node => node.props.value), [-20, -30]);
  context.capture.preview = 'data:image/bmp;base64,test';
  assert.equal(nodes(vm.runInContext('LiveMonitor({ capture, report })', context)).find(node => node.type === 'img').props.src, context.capture.preview);
  const slider = elements.find(node => node.type === 'input');
  slider.props.onChange({ target: { value: '.3' } });
  slider.props.onChange({ target: { value: '.4' } });
  slider.props.onChange({ target: { value: '.5' } });
  const hits = elements.find(node => node.type === 'select');
  assert.equal(hits.props.value, 1);
  hits.props.onChange({ target: { value: '3' } });
  const rate = elements.find(node => node.type === 'select' && node !== hits);
  assert.equal(rate.props.value, 24);
  assert.deepEqual(nodes(rate).filter(node => node.type === 'option').map(node => node.props.value), [1, 2, 3, 4, 6, 8, 12, 24]);
  rate.props.onChange({ target: { value: '24' } });
  finish();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, [['record_threshold', .3, 1, 24], ['record_threshold', .5, 3, 24]]);
  assert.deepEqual(errors, []);
  context.capture.live_samples.unshift(
    { seconds: 59.9, source: 'audio_1', laughter_score: .99 },
    { seconds: 60, source: 'audio_1', laughter_score: .8 },
  );
  const render = () => nodes(vm.runInContext('LiveMonitor({ capture, report })', context));
  const level = () => render().find(node => node.type === 'label' && node.props.style).children;
  assert.ok(level().includes('80.0'));
  context.capture.seconds = 71;
  assert.ok(level().includes('40.0'));
  context.capture.threshold = 1;
  assert.equal(render().some(node => node.props.className === 'score-threshold'), false);
  context.capture.threshold = .12;
  context.capture.seconds = 130;
  assert.equal(render().filter(node => node.type === 'polyline')[0].props.points, '');
  context.capture.seconds = 80;
  assert.ok(level().includes('—'));
  context.capture.seconds = 70;
  let hover = null;
  context.useState = initial => initial === null ? [hover, value => { hover = value; }] : [initial, () => {}];
  const svg = render().find(node => node.type === 'svg');
  svg.props.onMouseMove({ clientX: 590.5, clientY: 30, currentTarget: {
    createSVGPoint: () => ({ matrixTransform() { return { x: this.x }; } }),
    getScreenCTM: () => ({ inverse: () => ({}) }),
  } });
  assert.ok(render().some(node => node.type === 'text' && node.children.includes('40.0')));
  svg.props.onMouseLeave();
  assert.equal(render().filter(node => node.props.pointerEvents === 'none').length, 0);
});

