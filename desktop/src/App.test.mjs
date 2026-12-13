import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import { transformSync } from 'esbuild';

const code = transformSync(readFileSync(new URL('./App.tsx', import.meta.url), 'utf8')
  .replace(/^import .*;$/gm, '').replace('export default function', 'function'), { loader: 'tsx', jsx: 'transform' }).code;
const flush = () => new Promise(resolve => setImmediate(resolve));
function mount(capture, storage = new Map(), backend) {
  const states = [], calls = [], effects = [], refs = [];
  let cursor = 0, refCursor = 0;
  const context = vm.createContext({
    document: { hidden: false, hasFocus: () => true },
    React: { createElement: (type, props, ...children) => ({ type, props: props ?? {}, children }) },
    useEffect: effect => effects.push(effect),
    setTimeout: () => 1, clearTimeout() {},
    LiveMonitor: () => null,
    IdlePreview: () => null,
    UpdateNotice: () => null,
    SourcePicker: () => null,
    Settings: 'Settings',
    localStorage: { getItem: key => storage.get(key) ?? null, setItem: (key, value) => storage.set(key, value), removeItem: key => storage.delete(key) },
    useRef: initial => refs[refCursor++] ??= { current: initial },
    useState: initial => {
      const index = cursor++;
      if (!(index in states)) states[index] = index === 3 ? { kind: 'monitor', id: '1', name: 'Monitor' } : index === 2 && capture ? capture : typeof initial === 'function' ? initial() : initial;
      return [states[index], value => { states[index] = typeof value === 'function' ? value(states[index]) : value; }];
    },
    timecode: () => '00:00:02.000',
    request: async (route, data) => { calls.push([route, data]); return backend ? backend(route, data) : { recording: true, busy: false, replay: data?.replay, seconds: 2, bookmarks: 0, message: '', video: null }; },
  });
  vm.runInContext(code, context);
  function render() { cursor = 0; refCursor = 0; return vm.runInContext('App()', context); }
  return { render, calls, states, effects };
}
function nodes(tree) {
  if (!tree || typeof tree !== 'object') return [];
  if (Array.isArray(tree)) return tree.flatMap(nodes);
  return [tree, ...tree.children.flatMap(nodes)];
}
function text(tree) {
  if (Array.isArray(tree)) return tree.map(text).join('');
  return tree && typeof tree === 'object' ? text(tree.children) : tree ?? '';
}

test('bookmark settings persist custom hotkeys, disabled detection, and an empty keyword list', async () => {
  const storage = new Map();
  const app = mount(undefined, storage);
  nodes(app.render()).find(node => node.type === 'button' && text(node) === '⚙ 설정').props.onClick();
  const settings = nodes(app.render()).find(node => node.type === 'Settings');
  assert.deepEqual(Array.from(settings.props.value.keywords), ['웃겨', '개웃겨', '미친놈', '시발', '병신', '시바', '개버러지', '컷']);
  settings.props.save({ hotkey: 'Ctrl+F8', enabled: false, keywords: [] });
  const reopened = mount(undefined, storage);
  nodes(reopened.render()).find(node => node.type === 'button' && text(node) === '간편 녹화 시작').props.onClick();
  await flush();
  assert.equal(reopened.calls[0][1].bookmark_hotkey, 'Ctrl+F8');
  assert.equal(reopened.calls[0][1].auto_keywords, false);
  assert.equal(reopened.calls[0][1].keywords.length, 0);
  const active = mount({ recording: true, busy: false, seconds: 2, bookmarks: 0, message: '', video: null, bookmark_hotkey: 'Ctrl+F8' }, storage);
  nodes(active.render()).find(node => node.type === 'button' && text(node) === '⚙ 설정').props.onClick();
  assert.equal(nodes(active.render()).find(node => node.type === 'Settings').props.locked, true);
  assert.ok(nodes(active.render()).some(node => node.type === 'button' && text(node) === '클립 추가 (Ctrl+F8)'));
});

test('new default keyword is added to saved lists once and stays deleted afterwards', () => {
  const storage = new Map([['autorecord-bookmark-settings', JSON.stringify({ hotkey: 'F4', enabled: true, keywords: ['웃겨', '대박'] })]]);
  const settings = app => {
    nodes(app.render()).find(node => node.type === 'button' && text(node) === '⚙ 설정').props.onClick();
    return nodes(app.render()).find(node => node.type === 'Settings').props;
  };
  const first = settings(mount(undefined, storage));
  assert.deepEqual(Array.from(first.value.keywords), ['웃겨', '대박', '개버러지', '컷']);
  first.save({ ...first.value, keywords: ['웃겨', '대박'] });
  assert.deepEqual(Array.from(settings(mount(undefined, storage)).value.keywords), ['웃겨', '대박']);
  storage.set('autorecord-bookmark-settings', JSON.stringify({ hotkey: 'F4', enabled: true, keywords: ['웃겨'], keywordDefaultsVersion: 1 }));
  assert.deepEqual(Array.from(settings(mount(undefined, storage)).value.keywords), ['웃겨', '컷']);
});

test('recording options live in settings, persist, and reach start and stop', async () => {
  const storage = new Map();
  const app = mount(undefined, storage);
  const options = instance => { nodes(instance.render()).find(n => n.type === 'button' && text(n) === '⚙ 설정').props.onClick(); return nodes(instance.render()).find(n => n.type === 'Settings').props; };
  const settings = options(app);
  assert.equal(settings.value.auto_export, true);
  settings.save({ ...settings.value, auto_export: false, microphone: false, auto_laughter: false, microphone_mono: false, audio_capture_mode: 'device_compensated', audio_outputs: ['game'] });
  assert.equal(nodes(app.render()).some(n => n.props['aria-label'] === '중지 시 자동 내보내기'), false);
  const starting = mount(undefined, storage);
  nodes(starting.render()).find(n => n.type === 'button' && text(n) === '간편 녹화 시작').props.onClick();
  await flush();
  assert.equal(starting.calls[0][1].microphone, false);
  assert.equal(starting.calls[0][1].microphone_mono, false);
  assert.equal(starting.calls[0][1].audio_capture_mode, 'device_compensated');
  assert.deepEqual(Array.from(starting.calls[0][1].audio_outputs), ['game']);
  const ordinary = mount(undefined, storage);
  nodes(ordinary.render()).find(n => n.props['aria-label'] === '녹화 모드').props.onChange({ target: { value: 'record' } });
  nodes(ordinary.render()).find(n => n.type === 'button' && text(n) === '녹화 시작').props.onClick();
  await flush();
  assert.equal(ordinary.calls[0][1].audio_capture_mode, 'device_compensated');
  assert.deepEqual(Array.from(ordinary.calls[0][1].audio_outputs), ['game']);
  assert.equal(starting.calls[0][1].auto_laughter, false);
  const reopened = mount({ recording: true, replay: true, busy: false, seconds: 2, bookmarks: 0, message: '', video: null }, storage);
  assert.equal(options(reopened).value.auto_export, false);
  assert.equal(options(reopened).locked, true);
  nodes(reopened.render()).find(node => node.props.className === 'stop-record').props.onClick();
  await flush();
  assert.equal(reopened.calls[0][0], 'record_stop');
  assert.equal(reopened.calls[0][1].auto_export, false);
});

test('audio only preference persists and both recording modes send it to the backend', async () => {
  for (const mode of ['record', 'replay']) {
    const storage = new Map();
    const app = mount(undefined, storage);
    nodes(app.render()).find(node => node.props['aria-label'] === '녹화 모드').props.onChange({ target: { value: mode } });
    nodes(app.render()).find(node => node.props['aria-label'] === '녹화 화면').props.onChange({ target: { checked: false } });
    assert.equal(nodes(app.render()).some(node => node.props['aria-label'] === '녹화할 화면 선택'), false);
    const reopened = mount(undefined, storage);
    reopened.states[3] = null;
    nodes(reopened.render()).find(node => node.props['aria-label'] === '녹화 모드').props.onChange({ target: { value: mode } });
    assert.equal(nodes(reopened.render()).find(node => node.props['aria-label'] === '녹화 화면').props.checked, false);
    const start = nodes(reopened.render()).find(node => node.type === 'button' && text(node) === (mode === 'replay' ? '간편 녹화 시작' : '녹화 시작'));
    assert.equal(start.props.disabled, false);
    start.props.onClick();
    await flush();
    assert.equal(reopened.calls[0][0], 'record_start');
    assert.equal(reopened.calls[0][1].audio_only, true);
    assert.equal(reopened.calls[0][1].replay, mode === 'replay');
  }
});

test('bookmark glow restarts on confirmed bookmarks and ignores unchanged counts and session resets', () => {
  const status = { recording: true, busy: false, seconds: 2, bookmarks: 0, message: '', video: null };
  const app = mount(status);
  let flashes = 0, cancellations = 0;
  const glow = nodes(app.render()).find(node => node.props.className === 'bookmark-glow is-recording');
  assert.ok(glow);
  glow.props.ref.current = {
    getAnimations: () => [{ cancel: () => cancellations++ }],
    animate: (_, options) => { assert.equal(options.duration, 700); flashes++; },
  };
  app.effects.at(-1)();
  const update = change => {
    app.states[2] = { ...app.states[2], ...change };
    app.render();
    app.effects.at(-1)();
  };
  update({ bookmarks: 1 });
  update({ seconds: 3 });
  update({ bookmarks: 2 });
  assert.equal(flashes, 2);
  assert.equal(cancellations, 2);
  update({ recording: false });
  assert.ok(nodes(app.render()).find(node => node.props.className === 'bookmark-glow'));
  update({ recording: true, bookmarks: 0 });
  assert.equal(flashes, 2);
  update({ bookmarks: 1 });
  assert.equal(flashes, 3);
});

test('replay mode passes capture settings and laughter preference to the existing start route', async () => {
  const app = mount();
  let tree = app.render();
  nodes(tree).find(node => node.props['aria-label'] === '녹화 모드').props.onChange({ target: { value: 'replay' } });
  tree = app.render();
  nodes(tree).find(node => node.type === 'button' && text(node) === '⚙ 설정').props.onClick();
  const preferences = nodes(app.render()).find(node => node.type === 'Settings').props;
  preferences.save({ ...preferences.value, auto_laughter: false });
  tree = app.render();
  nodes(tree).find(node => node.type === 'button' && text(node) === '간편 녹화 시작').props.onClick();
  await flush();
  const [route, data] = app.calls[0];
  assert.equal(route, 'record_start');
  assert.deepEqual(JSON.parse(JSON.stringify(data)), { monitor: 1, microphone: true, audio_capture_mode: 'system', microphone_mono: true, fps: 60, resolution: 'source', replay: true, auto_laughter: false, replay_seconds: 120, bookmark_hotkey: 'F4', auto_keywords: true, keywords: ['웃겨', '개웃겨', '미친놈', '시발', '병신', '시바', '개버러지', '컷'] });
});
test('replay is the default and ordinary recording remains selectable', async () => {
  const ordinary = mount();
  assert.equal(nodes(ordinary.render()).find(node => node.props['aria-label'] === '\ub179\ud654 \ubaa8\ub4dc').props.value, 'replay');
  nodes(ordinary.render()).find(node => node.props['aria-label'] === '\ub179\ud654 \ubaa8\ub4dc').props.onChange({ target: { value: 'record' } });
  nodes(ordinary.render()).find(node => node.type === 'button' && text(node) === '녹화 시작').props.onClick();
  await flush();
  assert.equal(ordinary.calls[0][1].replay, false);
  assert.equal(ordinary.calls[0][1].audio_capture_mode, 'system');
  assert.equal(ordinary.calls[0][1].audio_outputs, undefined);
  const status = { recording: true, busy: false, replay: true, auto_laughter: true, saving: false, seconds: 2, bookmarks: 0, message: '', video: null };
  const replay = mount(status);
  nodes(replay.render()).find(node => node.type === 'button' && text(node) === '최근 2분 구간 추가 (F4)').props.onClick();
  await flush();
  assert.equal(replay.calls[0][0], 'record_bookmark');
  const saving = mount({ ...status, saving: true });
  const buttons = nodes(saving.render()).filter(node => node.type === 'button');
  assert.equal(buttons.find(node => text(node) === '구간 확보 중 · 북마크 추가 (F4)').props.disabled, false);
  assert.equal(buttons.find(node => text(node) === '간편 녹화 중지').props.disabled, false);
});

test('capture preferences persist separately by mode and selected replay duration reaches the backend', async () => {
  const storage = new Map();
  const app = mount(undefined, storage);
  const select = label => nodes(app.render()).find(node => node.props['aria-label'] === label);
  const change = (label, value) => select(label).props.onChange({ target: { value } });
  change('\ub179\ud654 \ubaa8\ub4dc', 'record');
  change('녹화 해상도', '1920x1080');
  change('초당 프레임', '30');
  change('녹화 모드', 'replay');
  assert.equal(select('녹화 해상도').props.value, 'source');
  assert.equal(select('초당 프레임').props.value, 60);
  assert.deepEqual(select('간편 녹화 저장 구간').children.flat().map(option => option.props.value), [30, 60, 120, 180, 240, 300]);
  change('녹화 해상도', '1280x720');
  change('간편 녹화 저장 구간', '30');
  change('녹화 모드', 'record');
  assert.equal(select('녹화 해상도').props.value, '1920x1080');
  assert.equal(select('초당 프레임').props.value, 30);
  const reopened = mount(undefined, storage);
  let tree = reopened.render();
  nodes(tree).find(node => node.props['aria-label'] === '\ub179\ud654 \ubaa8\ub4dc').props.onChange({ target: { value: 'record' } });
  tree = reopened.render();
  assert.equal(nodes(tree).find(node => node.props['aria-label'] === '녹화 해상도').props.value, '1920x1080');
  nodes(tree).find(node => node.props['aria-label'] === '녹화 모드').props.onChange({ target: { value: 'replay' } });
  tree = reopened.render();
  assert.equal(nodes(tree).find(node => node.props['aria-label'] === '간편 녹화 저장 구간').props.value, 30);
  nodes(tree).find(node => node.type === 'button' && text(node) === '간편 녹화 시작').props.onClick();
  await flush();
  assert.equal(reopened.calls[0][1].replay_seconds, 30);
  assert.equal(reopened.calls[0][1].resolution, '1280x720');
  assert.equal(reopened.calls[0][1].fps, 60);
});

test('invalid stored capture preferences fall back to supported defaults', () => {
  const storage = new Map([['autorecord-capture-settings', JSON.stringify({ record: { fps: 999, resolution: 'bad', replay_seconds: 999 } })]]);
  const tree = mount(undefined, storage).render();
  assert.equal(nodes(tree).find(node => node.props['aria-label'] === '녹화 해상도').props.value, 'source');
  assert.equal(nodes(tree).find(node => node.props['aria-label'] === '초당 프레임').props.value, 60);
});


test('opening the app never starts recording even with saved replay state', async () => {
  for (const status of [
    { recording: true, busy: false, saving: false, replay: true },
    { recording: true, busy: false, saving: true, replay: true },
    { recording: false, busy: true, saving: false },
    { recording: false, busy: false, saving: true },
    { recording: true, busy: false, replay: false },
    { recording: false, busy: false, saving: false },
  ]) {
    const saved = { source: { kind: 'monitor', id: '1', name: 'Monitor' }, microphone: true, fps: 60, resolution: 'source', replay_seconds: 300, auto_laughter: true };
    const storage = new Map([['autorecord-resume-replay', JSON.stringify(saved)]]);
    const app = mount(undefined, storage, route => {
      if (route === 'capture_sources') return [saved.source];
      if (route === 'recording' || route === 'record_start') return status;
      if (route === 'recordings') return [];
      if (route === 'analysis') return { busy: false, id: null };
      throw new Error(route);
    });
    app.render();
    const cleanup = app.effects[0]();
    await flush();
    assert.equal(app.calls.filter(([route]) => route === 'record_start').length, 0);
    assert.equal(app.states[7], '');
    assert.equal(app.states[2], status);
    cleanup();
  }
});

test('recording poll reports whether the app is visible and focused', async () => {
  const app = mount(undefined, new Map(), async route => route === 'recordings' || route === 'capture_sources' ? [] : {});
  app.render();
  const cleanup = app.effects[0]();
  await flush();
  assert.equal(app.calls.find(([route]) => route === 'recording')[1].preview_active, true);
  cleanup();
});

test('source selection persists without thumbnails and survives app restart', async () => {
  const storage = new Map();
  const selected = { kind: 'window', id: '42', name: 'Portrait editor', process_name: 'editor.exe', thumbnail: 'large image' };
  const app = mount(undefined, storage);
  let tree = app.render();
  nodes(tree).find(node => node.props['aria-haspopup'] === 'dialog').props.onClick();
  tree = app.render();
  nodes(tree).find(node => typeof node.props.choose === 'function').props.choose(selected);
  assert.deepEqual(JSON.parse(storage.get('autorecord-capture-source')), { kind: 'window', id: '42', name: 'Portrait editor', process_name: 'editor.exe' });
  const reopened = mount(undefined, storage, (route, data) => {
    if (route === 'capture_sources') {
      assert.equal(data.kind, 'window');
      return [{ ...selected, id: '99' }];
    }
    if (route === 'recordings') return [];
    return {};
  });
  reopened.render();
  const cleanup = reopened.effects[0]();
  await flush();
  assert.equal(reopened.states[3].id, '99');
  assert.equal(reopened.calls.some(([route]) => route === 'record_start'), false);
  cleanup();
});

test('source restoration matches monitor and window identity and rejects missing or ambiguous windows', () => {
  const context = vm.createContext({});
  vm.runInContext(code, context);
  const restore = (saved, sources) => {
    context.saved = saved; context.sources = sources;
    return vm.runInContext('restoreSource(saved, sources)', context);
  };
  const saved = { kind: 'window', id: '42', name: 'Editor', process_name: 'editor.exe' };
  const renamed = { ...saved, id: '99', name: 'New document' };
  assert.equal(restore(saved, [renamed]), renamed);
  assert.equal(restore(saved, [{ ...saved, process_name: 'other.exe' }]), null);
  assert.equal(restore(saved, [{ ...renamed, id: '99' }, { ...renamed, id: '100' }]), null);
  assert.equal(restore(saved, []), null);
  const monitor = { kind: 'monitor', id: '2', name: 'Display 2' };
  assert.equal(restore(monitor, [monitor]), monitor);
  assert.equal(restore(monitor, [{ ...monitor, id: '1' }]).id, '1');
});


test('missing saved source opens the picker without a startup error or selecting another target', async () => {
  const saved = { kind: 'window', id: '42', name: 'Closed editor', process_name: 'editor.exe' };
  const storage = new Map([['autorecord-capture-source', JSON.stringify(saved)]]);
  const app = mount(undefined, storage, route => {
    if (route === 'capture_sources') return [{ kind: 'window', id: '99', name: 'Other app', process_name: 'other.exe' }];
    if (route === 'recordings') return [];
    return {};
  });
  app.render();
  const cleanup = app.effects[0]();
  await flush();
  assert.equal(app.states[3], null);
  assert.equal(app.states[4], true);
  assert.equal(app.states[7], '');
  assert.deepEqual(JSON.parse(storage.get('autorecord-capture-source')), saved);
  assert.equal(app.calls.some(([route]) => route === 'record_start'), false);
  const picker = nodes(app.render()).find(node => typeof node.props.choose === 'function');
  picker.props.choose({ kind: 'monitor', id: '1', name: 'Display 1' });
  picker.props.close();
  assert.equal(app.states[3].id, '1');
  assert.equal(app.states[4], false);
  cleanup();
});
