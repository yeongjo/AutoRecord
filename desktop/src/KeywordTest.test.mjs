import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { transformSync } from 'esbuild';

const code = transformSync(readFileSync(new URL('./KeywordTest.tsx', import.meta.url), 'utf8').replace(/^import .*;$/gm, '').replace('export function', 'function'), { loader: 'tsx', jsx: 'transform' }).code;
const flush = () => new Promise(resolve => setImmediate(resolve));
function nodes(tree) { return !tree || typeof tree !== 'object' ? [] : Array.isArray(tree) ? tree.flatMap(nodes) : [tree, ...tree.children.flatMap(nodes)]; }
function mount(backend, microphone) {
  const states = [], refs = [], effects = [], calls = [], hits = [], added = [], timers = new Map();
  let cursor = 0, refCursor = 0, nextTimer = 0, closed = 0, now = 0;
  const mic = { read: () => ({ sample_rate: 16000, samples: [0.1, 0.2] }), level: () => -18, close: () => closed++ };
  const props = { keywords: ['개버러지'], locked: false, detected: words => hits.push(Array.from(words)), addKeyword: word => added.push(word) };
  const context = vm.createContext({
    performance: { now: () => now },
    React: { createElement: (type, props, ...children) => ({ type, props: props ?? {}, children }) },
    useState: initial => { const i = cursor++; if (!(i in states)) states[i] = initial; return [states[i], value => { states[i] = typeof value === 'function' ? value(states[i]) : value; }]; },
    useRef: initial => refs[refCursor++] ??= { current: initial }, useEffect: effect => effects.push(effect),
    setTimeout: (callback, delay) => { const id = ++nextTimer; timers.set(id, { callback, delay }); return id; }, clearTimeout: id => timers.delete(id),
    request: async (route, data) => { calls.push([route, data]); return backend(route, data); },
    openMicrophone: microphone ?? (async () => mic), timecode: seconds => `00:00:${String(Math.floor(seconds)).padStart(2, '0')}.000`, props,
  });
  vm.runInContext(code, context);
  const render = () => { cursor = 0; refCursor = 0; return nodes(vm.runInContext('KeywordTest(props)', context)); };
  render(); const cleanup = effects[0]();
  return { render, calls, hits, added, props, cleanup, mic, elapse: ms => now += ms, delay: () => [...timers.values()].find(timer => timer.delay !== 100)?.delay, closed: () => closed, tick: async (meter = false) => { const [id, { callback }] = [...timers.entries()].find(([, timer]) => meter ? timer.delay === 100 : timer.delay !== 100); timers.delete(id); callback(); await flush(); },
    click: label => render().find(n => n.type === 'button' && n.children.includes(label)).props.onClick() };
}

test('microphone test highlights every result and stops capture immediately', async () => {
  const app = mount(() => ({ text: '개버러지가 말한다', matched: ['개버러지'], seconds: 3, duration: null, done: false }));
  app.click('마이크로 테스트'); await flush(); await app.tick();
  assert.equal(app.render().find(n => n.type === 'meter').props.value, -18);
  assert.equal(app.calls[0][0], 'keyword_preview');
  assert.deepEqual(Array.from(app.calls[0][1].keywords), ['개버러지']);
  assert.deepEqual(app.hits.at(-1), ['개버러지']);
  assert.ok(app.render().some(n => n.props['aria-label'] === '인식된 문장' && n.children.includes('개버러지가 말한다')));
  await app.tick(); assert.equal(app.hits.filter(words => words.length).length, 2);
  app.click('테스트 중지'); assert.equal(app.closed(), 1);
  assert.equal(app.render().some(n => n.type === 'meter'), false);
  app.cleanup(); assert.equal(app.closed(), 1);
  assert.ok(app.calls.every(([route]) => route !== 'record_bookmark'));
});

test('microphone polling includes inference time instead of adding another delay', async () => {
  let finish;
  const app = mount(() => new Promise(resolve => { finish = resolve; }));
  const result = { text: '컷', matched: [], seconds: 12, duration: null, done: false };
  app.click('마이크로 테스트'); await flush();
  assert.equal(app.delay(), 2000);
  await app.tick(); app.elapse(4000); finish(result); await flush();
  assert.equal(app.delay(), 0);
  await app.tick(); app.elapse(500); finish(result); await flush();
  assert.equal(app.delay(), 1500);
  app.click('테스트 중지');
});

test('recent microphone words are unique, newest first, and can be added without initial keywords', async () => {
  let text = '웃겨, 대박! 컷 컷';
  const app = mount(() => ({ text, matched: [], seconds: 12, duration: null, done: false }));
  app.props.keywords = [];
  assert.equal(app.render().find(n => n.type === 'button' && n.children.includes('마이크로 테스트')).props.disabled, false);
  app.click('마이크로 테스트'); await flush(); await app.tick();
  const recent = () => app.render().find(n => n.props['aria-label'] === '최근 마이크 인식 단어');
  assert.deepEqual(nodes(recent()).filter(n => n.type === 'span').map(n => n.children[0]), ['컷', '대박', '웃겨']);
  const add = () => app.render().find(n => n.props['aria-label'] === '대박 키워드 추가');
  add().props.onClick(); assert.deepEqual(app.added, ['대박']);
  app.props.keywords = ['대박']; assert.equal(add(), undefined);
  text = '새단어, 웃겨'; await app.tick();
  assert.deepEqual(nodes(recent()).filter(n => n.type === 'span').map(n => n.children[0]), ['웃겨', '새단어', '컷']);
  app.props.keywords = []; assert.ok(add());
  app.props.keywords = ['웃겨', '새단어', '컷', '대박'];
  assert.equal(recent(), undefined);
  assert.ok(!app.render().some(n => n.type === 'p' && n.children.includes('추가할 새 단어가 없습니다.')));
  app.props.keywords = [];
  app.click('테스트 중지'); assert.ok(recent());
});

test('recent microphone suggestions are bounded and respect keyword limits and locking', async () => {
  const app = mount(() => ({ text: Array.from({ length: 35 }, (_, i) => `단어${i}`).join(' ') + ' ' + '가'.repeat(41), matched: [], seconds: 12, done: false }));
  app.click('마이크로 테스트'); await flush(); await app.tick();
  const suggestions = () => app.render().filter(n => n.type === 'button' && n.props['aria-label']?.endsWith('키워드 추가'));
  assert.equal(suggestions().length, 30);
  assert.equal(suggestions()[0].props['aria-label'], '단어34 키워드 추가');
  app.props.locked = true; assert.ok(suggestions().every(n => n.props.disabled));
  app.props.locked = false; app.props.keywords = Array(100).fill('등록됨');
  assert.ok(suggestions().every(n => n.props.disabled));
});

test('file test advances overlapping windows and reports completion', async () => {
  const app = mount((route, data) => route === 'pick' ? { path: 'C:\\clip.mp4' } : { text: '개버러지가', matched: ['개버러지'], seconds: data.seconds + 12, duration: 15, done: data.seconds === 3 });
  app.click('영상·음성 파일 선택'); await flush(); await app.tick(); await app.tick();
  assert.deepEqual(app.calls.filter(([route]) => route === 'keyword_preview').map(([, data]) => data.seconds), [0, 3]);
  assert.ok(app.render().some(n => n.props.role === 'status' && n.children[0].includes('분석 완료')));
  assert.equal(app.render().some(n => n.type === 'button' && n.children.includes('테스트 중지')), false);
  assert.equal(app.render().some(n => n.props['aria-label'] === '개버러지가 키워드 추가'), false);
});

test('closing while permission or recognition is pending releases the microphone and ignores results', async () => {
  let grant;
  const pending = mount(() => ({}), () => new Promise(resolve => { grant = resolve; }));
  pending.click('마이크로 테스트'); pending.cleanup(); grant(pending.mic); await flush();
  assert.equal(pending.closed(), 1);
  assert.equal(pending.calls.length, 0);
  let finish;
  const app = mount(() => new Promise(resolve => { finish = resolve; }));
  app.click('마이크로 테스트'); await flush(); await app.tick();
  app.cleanup(); finish({ text: '개버러지', matched: ['개버러지'], done: false }); await flush();
  assert.equal(app.closed(), 1);
  assert.equal(app.hits.filter(words => words.length).length, 0);
});

test('recognition failure stops microphone and shows an error', async () => {
  const app = mount(() => { throw new Error('인식 실패'); });
  app.click('마이크로 테스트'); await flush(); await app.tick();
  assert.equal(app.closed(), 1);
  assert.ok(app.render().some(n => n.props.role === 'alert' && n.children[0].includes('인식 실패')));
});

test('volume meter updates while recognition is pending and disappears on stop', async () => {
  let finish, level = -24;
  const app = mount(() => new Promise(resolve => { finish = resolve; }));
  app.mic.level = () => level;
  app.click('마이크로 테스트'); await flush(); await app.tick();
  assert.equal(app.render().find(n => n.type === 'meter').props.value, -24);
  level = -8;
  await app.tick(true);
  assert.equal(app.render().find(n => n.type === 'meter').props.value, -8);
  assert.equal(app.calls.length, 1);
  app.click('테스트 중지');
  finish({ text: '개버러지', matched: ['개버러지'], done: false }); await flush();
  assert.equal(app.render().some(n => n.type === 'meter'), false);
  assert.equal(app.hits.filter(words => words.length).length, 0);
});
