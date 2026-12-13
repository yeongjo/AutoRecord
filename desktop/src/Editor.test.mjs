import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { transformSync } from 'esbuild';
import { createPlayer } from './player.ts';
import { clipAt, dropPoints, entries, fit, nextJump, rangeSelect, sourceTime, split, trim, trimAt, validClips } from './timeline.ts';

const code = transformSync(readFileSync(new URL('./Editor.tsx', import.meta.url), 'utf8')
  .replace(/^import .*;$/gm, '').replace(/^export const .*;$/m, '').replace('export function', 'function'), { loader: 'tsx', jsx: 'transform' }).code;
function mount(captureActive, projectData = {}, bookmarkHotkey = 'F4', stateOverrides = {}, extra = {}) {
  const effects = [], calls = [], changes = [];
  let stateIndex = 0, refIndex = 0, key;
  const timers = new Map(); let timer = 0;
  const project = { preview_ready: true, project: { duration: 12, clips: [], video: 'video.mp4', ...projectData }, message: '', ...extra };
  const video = { currentTime: 5, pause() { this.paused = true; } };
  const context = vm.createContext({
    document: { querySelector: () => null },
    Waveform() {}, ClipThumbnails() {},
    React: { createElement: (type, props, ...children) => ({ type, props: props ?? {}, children }) },
    useState: value => { const index = stateIndex++; return [index === 0 ? project : (index in stateOverrides ? stateOverrides[index] : value), value => changes.push([index, value])]; },
    useRef: value => ({ current: refIndex++ === 0 ? video : value }),
    useEffect: effect => effects.push(effect),
    useLayoutEffect() {},
    window: { addEventListener: (_, callback) => { key = callback; }, removeEventListener() {} },
    createPlayer, dropPoints, recordingDrag: 'application/x-autorecord-recording',
    clipAt, entries, fit, nextJump, rangeSelect, sourceTime, split, trim, trimAt, validClips,
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    setTimeout: (run, delay) => { timers.set(++timer, { run, delay }); return timer; }, clearTimeout: id => timers.delete(id),
    scrubHandlers: () => ({}),
    timecode: () => '',
    ScoreLegend() {},
    request: async (route, data) => { calls.push([route, data]); return route === 'project' ? project : {}; },
    captureActive,
    bookmarkHotkey,
  });
  const tree = vm.runInContext(code + '\nEditor({ id: "project.json", back() {}, report() {}, captureActive, bookmarkHotkey });', context);
  effects.at(-1)();
  return { press: (event = {}) => key({ key: 'F4', target: { closest: () => null }, preventDefault() {}, repeat: false, ...event }), calls, tree, video, changes, effects, timers };
}

test('custom bookmark shortcut replaces F4 and respects modifier keys', async () => {
  const editor = mount(false, {}, 'Ctrl+F8');
  editor.press();
  editor.press({ key: 'F8' });
  assert.equal(editor.calls.length, 0);
  editor.press({ key: 'F8', ctrlKey: true });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(editor.calls[0][1].action, 'bookmark');
  const recording = mount(true, {}, 'Ctrl+F8');
  recording.press({ key: 'F8', ctrlKey: true });
  assert.equal(recording.calls.length, 0);
});

function nodes(tree) {
  if (!tree || typeof tree !== 'object') return [];
  if (Array.isArray(tree)) return tree.flatMap(nodes);
  return [tree, ...tree.children.flatMap(nodes)];
}

test('audio projects use audio playback and a waveform instead of video', () => {
  const tree = mount(false, { audio_only: true }).tree;
  assert.equal(nodes(tree).some(node => node.type === 'video'), false);
  assert.equal(nodes(tree).some(node => node.type === 'audio'), true);
  assert.equal(nodes(tree).some(node => node.props.className === 'audio-overview'), true);
});

test('each output gets its own named timeline and can be switched off independently', () => {
  const previews = [{ index: 1, name: 'SteelSeries Game', url: '/game', waveform: null }, { index: 2, name: 'SteelSeries Chat', url: '/chat', waveform: null }];
  const editor = mount(false, {}, 'F4', { 17: previews, 19: [true, true] });
  const rows = nodes(editor.tree).filter(n => n.props.className === 'audio-timeline-row');
  assert.equal(rows.length, 2);
  assert.equal(rows[1].children[0].children[1], 'SteelSeries Chat');
  nodes(rows[1]).find(n => n.type === 'input').props.onChange({ target: { checked: false } });
  assert.deepEqual(Array.from(editor.changes.find(([index]) => index === 19)[1]), [true, false]);
});

test('review candidates highlight the source timeline and seek to one second before the input window', () => {
  assert.equal(nodes(mount(false).tree).some(node => node.props.className === 'review-regions'), false);
  const editor = mount(false, { review_regions: [{ start: 7.5, end: 8.5, label: '3 checks/sec', score: .2 }] }, 'F4', { 3: 'source' });
  const panel = nodes(editor.tree).find(node => node.props.className === 'review-regions');
  nodes(panel).find(node => node.type === 'button').props.onClick();
  assert.equal(editor.video.currentTime, 6.5);
  assert.equal(editor.video.paused, true);
  assert.ok(editor.changes.some(([index, value]) => index === 3 && value === 'source'));
  assert.equal(nodes(editor.tree).filter(node => node.props.className === 'timeline-review-region').length, 1);
});
test('global recording F4 does not also edit an open project', async () => {
  const capture = mount(true);
  capture.press();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(capture.calls.length, 0);
  const editor = mount(false);
  editor.press();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(editor.calls[0][0], 'project_action');
  assert.equal(editor.calls[0][1].action, 'bookmark');
  assert.equal(editor.calls[0][1].payload.seconds, 5);
});

const twoClips = [{ start: 0, end: 4, selected: true }, { start: 6, end: 10, selected: true }];
const settle = () => new Promise(resolve => setImmediate(resolve));
// useState order in Editor.tsx: 1 clips, 2 active, 11 dirty
const dirtyState = { 1: twoClips, 11: true };

test('edits are saved once after a quiet period, however many happen', async () => {
  const editor = mount(false, {}, 'F4', dirtyState);
  const autosave = editor.effects.find(effect => effect.toString().includes('2500'));
  autosave()(); autosave()(); autosave();
  assert.equal(editor.calls.length, 0);
  assert.equal(editor.timers.size, 1);
  const [pending] = editor.timers.values();
  assert.equal(pending.delay, 2500);
  pending.run(); await settle();
  assert.deepEqual(editor.calls.map(([, data]) => data.action), ['save']);
});

test('leaving the editor saves a waiting edit', async () => {
  const editor = mount(false, {}, 'F4', dirtyState);
  editor.effects.find(effect => effect.toString().includes('dirtyRef.current) void save'))()();
  await settle();
  assert.equal(editor.calls[0][1].action, 'save');
});

test('player shortcuts use physical keys and stay out of text fields', () => {
  const editor = mount(false);
  const press = (code, extra = {}) => editor.press({ key: 'ㅋ', code, ...extra });
  press('ArrowRight'); assert.equal(editor.video.currentTime, 10);
  press('ArrowLeft'); assert.equal(editor.video.currentTime, 5);
  press('KeyX'); assert.equal(editor.video.currentTime, 12);
  press('KeyZ'); assert.equal(editor.video.currentTime, 2);
  press('KeyS'); assert.equal(editor.video.playbackRate, 1.3);
  for (let i = 0; i < 6; i++) press('KeyA');
  assert.equal(editor.video.playbackRate, .3);
  for (let i = 0; i < 20; i++) press('KeyS');
  assert.equal(editor.video.playbackRate, 4);
  press('ArrowRight', { target: { closest: selector => selector.startsWith('input:not') ? {} : null } });
  assert.equal(editor.video.currentTime, 2);
});

test('Q and W trim the current clip at the playhead', () => {
  for (const [code, expected] of [['KeyQ', { start: 2, end: 4 }], ['KeyW', { start: 0, end: 2 }]]) {
    const editor = mount(false, {}, 'F4', { 1: twoClips });
    editor.video.currentTime = 2;
    editor.press({ key: 'ㅂ', code });
    const clips = editor.changes.find(([index]) => index === 1)[1];
    assert.deepEqual({ start: clips[0].start, end: clips[0].end }, expected);
    assert.equal(clips[1].start, 6);
  }
  assert.equal(trimAt(twoClips, 5, 'start', 12, null), null);
});

test('shift selection covers every clip between the anchor and the target, both ways', () => {
  const clips = [0, 1, 2, 3, 4].map(i => ({ start: i, end: i + 1, selected: i !== 2 }));
  assert.deepEqual(rangeSelect(clips, 1, 4), [1, 3, 4]);
  assert.deepEqual(rangeSelect(clips, 4, 0), [0, 1, 3, 4]);
  assert.deepEqual(rangeSelect(clips, 3, 3), [3]);
});

test('letter shortcuts work while a Korean input method is composing', () => {
  const ime = { key: 'Process', isComposing: true, keyCode: 229 };
  for (const [code, check] of [
    ['KeyQ', e => assert.equal(e.changes.find(([i]) => i === 1)[1][0].start, 2)],
    ['KeyW', e => assert.equal(e.changes.find(([i]) => i === 1)[1][0].end, 2)],
    ['KeyA', e => assert.equal(e.video.playbackRate, .7)],
    ['KeyS', e => assert.equal(e.video.playbackRate, 1.3)],
    ['KeyZ', e => assert.equal(e.video.currentTime, 0)],
    ['KeyX', e => assert.equal(e.video.currentTime, 10)],
  ]) {
    const editor = mount(false, {}, 'F4', { 1: twoClips });
    editor.video.currentTime = 2;
    let prevented = false;
    editor.press({ ...ime, code, preventDefault() { prevented = true; } });
    assert.equal(prevented, true, code);
    check(editor);
  }
  const noCode = mount(false);
  noCode.press({ key: 'ㅋ', code: '' });
  assert.equal(noCode.video.currentTime, 0);
});

const removed = editor => editor.changes.find(([i]) => i === 1)?.[1].map(clip => clip.selected);
const focused = tag => ({ closest: selector => selector.split(',').some(part => part.startsWith(tag)) ? {} : null });

test('the clip under the playhead is selected as playback or seeking moves', () => {
  assert.equal(clipAt(twoClips, 2, null), 0);
  assert.equal(clipAt(twoClips, 5, 0), null);
  assert.equal(clipAt(twoClips, 10, 1), 1);
  assert.equal(clipAt([{ start: 0, end: 4, selected: true }, { start: 4, end: 8, selected: true }], 4, 0), 1);
  const editor = mount(false, {}, 'F4', { 1: twoClips });
  editor.video.currentTime = 2;
  editor.press({ key: 'ArrowRight', code: 'ArrowRight' });
  assert.equal(editor.changes.findLast(([i]) => i === 2)[1](0), 1);
  const multi = mount(false, {}, 'F4', { 1: twoClips, 20: [0, 1] });
  multi.press({ key: 'ArrowRight', code: 'ArrowRight' });
  assert.equal(multi.changes.some(([i]) => i === 2), false);
});

test('Delete removes the current clip or the whole multi-selection, even with a button focused', () => {
  const press = (state, extra = {}) => { const editor = mount(false, {}, 'F4', { 1: twoClips, ...state }); editor.press({ key: 'Delete', code: 'Delete', ...extra }); return editor; };
  assert.deepEqual(Array.from(removed(press({ 2: 1 }))), [true, false]);
  assert.deepEqual(Array.from(removed(press({ 2: 1 }, { target: focused('button') }))), [true, false]);
  assert.deepEqual(Array.from(removed(press({ 2: 1, 20: [0, 1] }))), [false, false]);
  assert.equal(removed(press({ 2: 1 }, { target: focused('input:not') })), undefined);
  assert.equal(removed(press({})), undefined);
});

test('joined recordings show one removable chip each, and a single recording shows none', async () => {
  const part = (part_id, title, start) => ({ part_id, title, start, in: 0, out: 4, url: '/' + start });
  const chips = editor => nodes(editor.tree).filter(n => n.props.className === 'joined-recordings');
  assert.equal(chips(mount(false)).length, 0);
  assert.equal(chips(mount(false, {}, 'F4', {}, { parts: [part('a', 'A', 0), part('a', 'A', 4)] })).length, 0);
  // A recording with another dropped into it is still one chip.
  const editor = mount(false, {}, 'F4', { 1: twoClips }, { parts: [part('a', 'A', 0), part('b', 'B', 4), part('a', 'A', 8)] });
  const buttons = nodes(chips(editor)).filter(n => n.type === 'button');
  assert.deepEqual(buttons.map(n => n.props['aria-label']), ['A 빼기', 'B 빼기']);
  buttons[1].props.onClick();
  await new Promise(resolve => setImmediate(resolve));
  const [route, data] = editor.calls.find(([route]) => route === 'project_action');
  assert.equal(route, 'project_action');
  assert.equal(data.action, 'remove');
  assert.equal(data.payload.part_id, 'b');
  assert.deepEqual(data.payload.clips, twoClips);
});

const tabs = editor => nodes(editor.tree).filter(n => n.props.role === 'tab');

test('the clips tab comes first and is selected when a recording opens', () => {
  const editor = mount(false);
  assert.deepEqual(tabs(editor).map(n => [n.props.id, n.props['aria-selected']]), [['timeline-tab-clips', true], ['timeline-tab-source', false]]);
  for (const [tab, key, next] of [[1, 'Home', 'clips'], [0, 'End', 'source'], [0, 'ArrowRight', 'source']]) {
    const moved = mount(false, {}, 'F4', tab ? { 3: 'source' } : {});
    const context = tabs(moved)[tab];
    try { context.props.onKeyDown({ key, preventDefault() {} }); } catch { /* The stub document has no getElementById. */ }
    assert.deepEqual(moved.changes.filter(([i]) => i === 3), [[3, next]], key);
  }
});

test('in the clips view arrows skip clip seconds, across gaps and back again', () => {
  const editor = mount(false, {}, 'F4', { 1: twoClips });
  const press = code => editor.press({ key: code, code });
  editor.video.currentTime = 2;
  press('ArrowRight'); assert.equal(editor.video.currentTime, 9);
  press('ArrowLeft'); assert.equal(editor.video.currentTime, 2);
  const source = mount(false, {}, 'F4', { 1: twoClips, 3: 'source' });
  source.video.currentTime = 2;
  source.press({ key: 'ArrowRight', code: 'ArrowRight' });
  assert.equal(source.video.currentTime, 7);
});

test('opening in the clips view starts on the first clip, and no clips still plays', () => {
  const loaded = editor => nodes(editor.tree).find(n => n.type === 'video').props;
  const editor = mount(false, {}, 'F4', { 1: [{ start: 6, end: 10, selected: true }] });
  editor.video.currentTime = 0;
  loaded(editor).onLoadedData({ currentTarget: editor.video });
  assert.equal(editor.video.currentTime, 6);
  const empty = mount(false);
  empty.video.paused = false;
  loaded(empty).onPlay({ currentTarget: empty.video });
  assert.equal(empty.video.paused, false);
  assert.equal(fit([], 12, 800, 'clips').scale, 800);
});

test('an export in progress shows its percentage and stage', () => {
  const bar = editor => nodes(editor.tree).find(n => n.type === 'progress');
  assert.equal(bar(mount(false)), undefined);
  assert.equal(bar(mount(false, {}, 'F4', {}, { busy: false, progress: 100 })), undefined);
  const exporting = mount(false, {}, 'F4', {}, { busy: true, progress: 42, message: '클립 2/5 만드는 중' });
  assert.equal(bar(exporting).props.value, 42);
  assert.ok(nodes(exporting.tree).some(n => n.children.includes('클립 2/5 만드는 중')));
});

test('Ctrl+Z and Ctrl+Y / Ctrl+Shift+Z trigger undo and redo outside text inputs', async () => {
  const editor = mount(false, { clips: twoClips }, 'F4', {}, { can_undo: true, can_redo: true });
  const actions = () => editor.calls.filter(([route]) => route === 'project_action').map(([, d]) => d.action);

  // Ignored inside text inputs so native browser undo works.
  editor.press({ key: 'z', code: 'KeyZ', ctrlKey: true, target: { closest: selector => selector.includes('input') ? {} : null } });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(actions(), []);

  // Works with Korean IME composing on KeyZ / KeyY.
  editor.press({ key: 'Process', code: 'KeyZ', ctrlKey: true, isComposing: true });
  editor.press({ key: 'Process', code: 'KeyY', ctrlKey: true, isComposing: true });
  editor.press({ key: 'Z', code: 'KeyZ', ctrlKey: true, shiftKey: true });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(actions(), ['undo', 'redo', 'redo']);

  // Toolbar undo/redo buttons reflect can_undo / can_redo.
  const disabled = mount(false, { clips: twoClips }, 'F4', {}, { can_undo: false, can_redo: false });
  const undoBtn = nodes(disabled.tree).find(n => n.type === 'button' && n.props['aria-label'] === '실행 취소');
  const redoBtn = nodes(disabled.tree).find(n => n.type === 'button' && n.props['aria-label'] === '다시 실행');
  assert.equal(undoBtn.props.disabled, true);
  assert.equal(redoBtn.props.disabled, true);
});

test('share buttons check configuration and display YouTube completion actions', async () => {
  const opened = [];
  const editor = mount(false, { clips: twoClips }, 'F4', {}, {
    share: { target: 'youtube', done: true, url: 'https://youtu.be/abc123', message: '유튜브에 올렸습니다.' },
  });
  const btns = nodes(editor.tree).filter(n => n.type === 'button');
  assert.ok(btns.some(b => b.children.includes('디스코드')));
  assert.ok(btns.some(b => b.children.includes('유튜브')));
  assert.ok(btns.some(b => b.children.includes('URL 복사')));
  const openBtn = btns.find(b => b.children.includes('브라우저로 열기'));
  assert.ok(openBtn);
  openBtn.props.onClick();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(JSON.parse(JSON.stringify(editor.calls.find(([r]) => r === 'open_url'))), ['open_url', { url: 'https://youtu.be/abc123' }]);
  assert.equal(opened.length, 0);
});
