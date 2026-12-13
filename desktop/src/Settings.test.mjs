import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { transformSync } from 'esbuild';

const code = transformSync(readFileSync(new URL('./Settings.tsx', import.meta.url), 'utf8').replace(/^import .*;$/gm, '').replace('export function', 'function'), { loader: 'tsx', jsx: 'transform' }).code;
function nodes(tree) { return !tree || typeof tree !== 'object' ? [] : Array.isArray(tree) ? tree.flatMap(nodes) : [tree, ...tree.children.flatMap(nodes)]; }
test('settings add and remove keywords, reject duplicates, and save the selected shortcut', () => {
  const states = []; let cursor = 0, saved, closed = false;
  const context = vm.createContext({
    React: { createElement: (type, props, ...children) => ({ type, props: props ?? {}, children }) },
    useEffect() {}, useRef: () => ({ current: null }),
    KeywordTest: 'KeywordTest',
    useState: initial => { const i = cursor++; if (!(i in states)) states[i] = initial; return [states[i], value => { states[i] = typeof value === 'function' ? value(states[i]) : value; }]; },
    props: { value: { hotkey: 'F4', enabled: true, keywords: ['웃겨'] }, save: value => { saved = value; }, close() { closed = true; }, locked: false },
  });
  vm.runInContext(code, context);
  const render = () => { cursor = 0; return nodes(vm.runInContext('Settings(props)', context)); };
  const add = word => { render().find(n => n.props['aria-label'] === '추가할 키워드').props.onChange({ target: { value: word } }); render().find(n => n.type === 'form').props.onSubmit({ preventDefault() {} }); };
  add('대박'); add('대박');
  assert.equal(render().filter(n => n.type === 'li').length, 2);
  assert.ok(render().some(n => n.props.role === 'alert'));
  render().find(n => n.type === 'KeywordTest').props.detected(['대박']);
  const firstHit = render().find(n => n.type === 'span' && n.children.includes('대박'));
  assert.equal(firstHit.props.className, 'keyword-hit');
  render().find(n => n.type === 'KeywordTest').props.detected(['대박']);
  assert.notEqual(render().find(n => n.type === 'span' && n.children.includes('대박')).props.key, firstHit.props.key);
  render().find(n => n.props['aria-label'] === '웃겨 삭제').props.onClick();
  assert.equal(render().filter(n => n.type === 'li').length, 1);
  render().find(n => n.type === 'select').props.onChange({ target: { value: 'F8' } });
  render().find(n => n.type === 'label' && n.children.includes('Ctrl')).children[0].props.onChange({ target: { checked: true } });
  render().find(n => n.type === 'button' && n.children.includes('저장')).props.onClick();
  assert.equal(saved.hotkey, 'Ctrl+F8');
  assert.deepEqual(Array.from(saved.keywords), ['대박']);
  render().find(n => n.type === 'KeywordTest').props.addKeyword('컷');
  render().find(n => n.type === 'button' && n.children.includes('저장')).props.onClick();
  assert.deepEqual(Array.from(saved.keywords), ['대박', '컷']);
  context.props.locked = true;
  const close = render().find(n => n.props['aria-label'] === '설정 닫기');
  assert.ok(!close.props.disabled);
  close.props.onClick();
  assert.equal(closed, false);
  assert.ok(render().some(n => n.type === 'h3' && n.children.includes('변경한 설정을 저장할까요?')));
  assert.equal(render().find(n => n.type === 'button' && n.children.includes('저장')).props.disabled, true);
  render().find(n => n.type === 'button' && n.children.includes('저장하지 않고 닫기')).props.onClick();
  assert.equal(closed, true);
});

test('audio settings default to volume-independent capture and retain device selections when switching modes', async () => {
  const states = [], effects = []; let cursor = 0;
  const devices = [{ id: 'game', name: 'SteelSeries Game', default: true }, { id: 'chat', name: 'SteelSeries Chat', communications: true }];
  const context = vm.createContext({
    React: { createElement: (type, props, ...children) => ({ type, props: props ?? {}, children }) },
    useEffect: effect => effects.push(effect), useRef: () => ({ current: null }), KeywordTest: 'KeywordTest',
    request: async () => devices,
    useState: initial => { const i = cursor++; if (!(i in states)) states[i] = initial; return [states[i], value => { states[i] = typeof value === 'function' ? value(states[i]) : value; }]; },
    props: { value: { hotkey: 'F4', enabled: true, keywords: [] }, save() {}, close() {}, locked: false },
  });
  vm.runInContext(code, context);
  const render = () => { cursor = 0; return nodes(vm.runInContext('Settings(props)', context)); };
  render(); effects.forEach(effect => effect()); await new Promise(resolve => setImmediate(resolve));
  const input = text => render().find(n => n.type === 'label' && n.children.some(child => typeof child === 'string' && child.includes(text))).children[0];
  const mode = () => render().find(n => n.props.id === 'audio-capture-mode');
  assert.equal(mode().props.value, 'system');
  assert.ok(render().some(n => n.props.id === 'audio-capture-help' && n.children.some(c => typeof c === 'string' && c.includes('음소거해도'))));
  assert.equal(render().some(n => n.type === 'label' && n.children.includes('SteelSeries Game')), false);
  mode().props.onChange({ target: { value: 'device' } });
  assert.equal(input('SteelSeries Game').props.checked, true);
  assert.equal(input('SteelSeries Chat').props.checked, true);
  assert.equal(input('마이크 모노').props.checked, true);
  input('SteelSeries Chat').props.onChange({ target: { checked: false } });
  assert.equal(input('SteelSeries Game').props.checked, true);
  assert.equal(input('SteelSeries Chat').props.checked, false);
  assert.deepEqual(Array.from(states[0].audio_outputs), ['game']);
  input('SteelSeries Game').props.onChange({ target: { checked: false } });
  assert.equal(render().find(n => n.type === 'button' && n.children.includes('저장')).props.disabled, true);
  mode().props.onChange({ target: { value: 'system' } });
  assert.equal(render().find(n => n.type === 'button' && n.children.includes('저장')).props.disabled, false);
  mode().props.onChange({ target: { value: 'device' } });
  assert.equal(input('SteelSeries Game').props.checked, false);
  mode().props.onChange({ target: { value: 'device_compensated' } });
  assert.equal(mode().props.value, 'device_compensated');
  assert.ok(render().some(n => n.type === 'p' && n.children.some(c => typeof c === 'string' && c.includes('복구할 수 없고'))));
  input('SteelSeries Game').props.onChange({ target: { checked: true } });
  assert.deepEqual(Array.from(states[0].audio_outputs), ['game']);
  assert.equal(render().find(n => n.type === 'button' && n.children.includes('저장')).props.disabled, false);
  input('마이크 모노').props.onChange({ target: { checked: false } });
  assert.equal(states[0].microphone_mono, false);
});

for (const exit of ['닫기', '취소', 'Esc']) {
  test(`unsaved settings ask before ${exit}, allow editing, and save the draft`, () => {
    const states = []; let cursor = 0, closed = 0, saved, prevented = 0;
    const context = vm.createContext({
      React: { createElement: (type, props, ...children) => ({ type, props: props ?? {}, children }) },
      useEffect() {}, useRef: () => ({ current: null }), KeywordTest: 'KeywordTest',
      useState: initial => { const i = cursor++; if (!(i in states)) states[i] = initial; return [states[i], value => { states[i] = typeof value === 'function' ? value(states[i]) : value; }]; },
      props: { value: { hotkey: 'F4', enabled: true, keywords: [] }, save: value => { saved = value; }, close: () => closed++, locked: false },
    });
    vm.runInContext(code, context);
    const render = () => { cursor = 0; return nodes(vm.runInContext('Settings(props)', context)); };
    const click = label => render().find(n => n.type === 'button' && n.children.includes(label)).props.onClick();
    const leave = () => exit === 'Esc' ? render()[0].props.onCancel({ preventDefault() { prevented++; } }) : exit === '닫기' ? render().find(n => n.props['aria-label'] === '설정 닫기').props.onClick() : click('취소');
    leave(); assert.equal(closed, 1);
    render().find(n => n.type === 'KeywordTest').props.addKeyword('대박');
    leave(); assert.equal(closed, 1); assert.equal(saved, undefined);
    click('계속 편집');
    assert.ok(render().some(n => n.type === 'li'));
    leave();
    render()[0].props.onCancel({ preventDefault() { prevented++; } });
    assert.ok(render().some(n => n.type === 'li'));
    leave(); click('저장');
    assert.deepEqual(Array.from(saved.keywords), ['대박']);
    if (exit === 'Esc') assert.equal(prevented, 5);
  });
}
