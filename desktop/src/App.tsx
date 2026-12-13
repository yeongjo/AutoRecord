import { Settings, type BookmarkSettings } from './Settings';
import { UpdateNotice } from './UpdateNotice';
import { useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { request, timecode, type Analysis, type Item, type Recording } from './api';
import { IdlePreview } from './IdlePreview';
import { LiveMonitor } from './LiveMonitor';
import { Editor, recordingDrag } from './Editor';
import { Confirm } from './Confirm';
import { RecordingThumbnail } from './RecordingThumbnail';
import { SourcePicker, type CaptureSource } from './SourcePicker';
import './editor.css';

type CaptureSettings = { fps: number; resolution: string; replay_seconds: number; auto_export: boolean; audio_only: boolean };
type ReplayOptions = { audio_only?: boolean; source: CaptureSource | null; microphone: boolean; fps: number; resolution: string; replay_seconds: number; auto_laughter: boolean };
const defaultSettings: CaptureSettings = { fps: 60, resolution: 'source', replay_seconds: 120, auto_export: true, audio_only: false };
const replayDurations = [30, 60, 120, 180, 240, 300];
const sourceKey = 'autorecord-capture-source';
const durationLabel = (seconds: number) => seconds === 30 ? '30초' : `${seconds / 60}분`;
function loadSettings(): Record<string, CaptureSettings> {
  const settings = { record: { ...defaultSettings }, replay: { ...defaultSettings } };
  try {
    const saved = JSON.parse(localStorage.getItem('autorecord-capture-settings') ?? '{}');
    for (const mode of ['record', 'replay'] as const) {
      const value = saved?.[mode];
      if (!value) continue;
      if ([30, 60].includes(value.fps)) settings[mode].fps = value.fps;
      if (['source', '1920x1080', '1280x720'].includes(value.resolution)) settings[mode].resolution = value.resolution;
      if (typeof value.audio_only === 'boolean') settings[mode].audio_only = value.audio_only;
      if (typeof value.auto_export === 'boolean') settings[mode].auto_export = value.auto_export;
      if (replayDurations.includes(value.replay_seconds)) settings[mode].replay_seconds = value.replay_seconds;
    }
  } catch { /* Invalid saved preferences fall back to defaults. */ }
  return settings;
}

function restoreSource(saved: CaptureSource, sources: CaptureSource[]): CaptureSource | null {
  const candidates = sources.filter(source => source.kind === saved.kind &&
    (saved.kind !== 'window' || !saved.process_name || source.process_name === saved.process_name));
  const same = candidates.find(source => source.id === saved.id &&
    (source.name === saved.name || (saved.kind === 'window' && !!saved.process_name)));
  if (same) return same;
  const names = candidates.filter(source => source.name === saved.name);
  if (names.length === 1) return names[0];
  if (saved.kind === 'window' && saved.process_name && candidates.length === 1) return candidates[0];
  return null;
}

export default function App() {
  const [items, setItems] = useState<Item[]>([]);
  const [analysis, setAnalysis] = useState<Analysis>({ busy: false, progress: 0, message: '', id: null });
  const [capture, setCapture] = useState<Recording>({ recording: false, busy: false, seconds: 0, bookmarks: 0, message: '', video: null });
  const [source, setSource] = useState<CaptureSource | null>(null);
  const [choosingSource, setChoosingSource] = useState(false);
  const [settings, setSettings] = useState(loadSettings);
  const [mode, setMode] = useState("replay");
  const [error, setError] = useState('');
  const [video, setVideo] = useState('');
  const [editor, setEditor] = useState<string | null>(null);
  const [adding, setAdding] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  const [search, setSearch] = useState('');
  const [deleting, setDeleting] = useState<{ item: Item; video: string } | null>(null);
  const [deleteOriginal, setDeleteOriginal] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [settingsSection, setSettingsSection] = useState<'discord' | 'youtube' | null>(null);
  const [bookmarkSettings, setBookmarkSettings] = useState<BookmarkSettings>(() => {
    const defaults = { hotkey: 'F4', enabled: true, keywords: ['웃겨', '개웃겨', '미친놈', '시발', '병신', '시바', '개버러지', '컷'] };
    try {
      const saved = JSON.parse(localStorage.getItem('autorecord-bookmark-settings') ?? 'null');
      if (saved && /^(Ctrl\+)?(Alt\+)?(Shift\+)?F([1-9]|10|11)$/.test(saved.hotkey) && typeof saved.enabled === 'boolean' && Array.isArray(saved.keywords) && saved.keywords.length <= 100 && saved.keywords.every((word: unknown) => typeof word === 'string' && word.trim().length > 0 && word.length <= 40)) {
        if ((saved.keywordDefaultsVersion ?? 0) < 2) {
          if (!saved.keywordDefaultsVersion && saved.keywords.length > 0 && saved.keywords.length < 100 && !saved.keywords.includes('개버러지')) saved.keywords.push('개버러지');
          if (saved.keywords.length > 0 && saved.keywords.length < 100 && !saved.keywords.includes('컷')) saved.keywords.push('컷');
          saved.keywordDefaultsVersion = 2;
          localStorage.setItem('autorecord-bookmark-settings', JSON.stringify(saved));
        }
        return saved;
      }
    } catch { /* Use defaults for invalid saved settings. */ }
    return defaults;
  });
  const sourceChosen = useRef(false);
  const bookmarkGlow = useRef<HTMLDivElement>(null);
  const previousCapture = useRef(capture);
  const { fps, resolution: preferredResolution, replay_seconds, audio_only } = settings[mode];
  const microphone = bookmarkSettings.microphone ?? true;
  const autoLaughter = bookmarkSettings.auto_laughter ?? true;
  const auto_export = bookmarkSettings.auto_export ?? settings[mode].auto_export;
  const resolution = source?.kind === 'window' ? 'source' : preferredResolution;
  const replaySeconds = capture.recording && capture.replay ? (capture.replay_seconds ?? 120) : replay_seconds;
  const replayLabel = durationLabel(replaySeconds);
  const updateSettings = (change: Partial<CaptureSettings>) => {
    const next = { ...settings, [mode]: { ...settings[mode], ...change } };
    setSettings(next);
    try { localStorage.setItem('autorecord-capture-settings', JSON.stringify(next)); }
    catch { setError('녹화 설정을 저장하지 못했습니다. 이번 실행에만 적용됩니다.'); }
  };
  const setRecordingMode = (value: string) => setMode(value);
  const chooseSource = (selected: CaptureSource) => {
    sourceChosen.current = true;
    setSource(selected);
    const { kind, id, name, process_name } = selected;
    try { localStorage.setItem(sourceKey, JSON.stringify({ kind, id, name, process_name })); }
    catch { setError('녹화 화면 선택을 저장하지 못했습니다.'); }
  };
  const startReplay = async (options: ReplayOptions) => setCapture(await request<Recording>('record_start', {
    ...(options.audio_only ? { audio_only: true } : {}),
    ...(options.source?.kind === 'window' ? { window: options.source.id } : { monitor: Number(options.source?.id) }),
    audio_capture_mode: bookmarkSettings.audio_capture_mode ?? 'system', audio_outputs: (bookmarkSettings.audio_capture_mode ?? 'system') !== 'system' ? bookmarkSettings.audio_outputs : undefined, microphone_mono: bookmarkSettings.microphone_mono ?? true,
    microphone: options.microphone, fps: options.fps, resolution: options.resolution,
    replay: true, auto_laughter: options.auto_laughter, replay_seconds: options.replay_seconds,
    bookmark_hotkey: bookmarkSettings.hotkey, auto_keywords: bookmarkSettings.enabled, keywords: bookmarkSettings.keywords,
  }));
  const completedAnalysis = useRef<string | null>(null);
  const editorOpen = useRef(false);
  editorOpen.current = !!editor;
  const refresh = async () => setItems(await request<Item[]>('recordings'));
  const perform = async (work: () => Promise<void>) => {
    if (working) return;
    setWorking(true); setError('');
    try { await work(); } catch (e) { setError(String(e)); } finally { setWorking(false); }
  };
  useEffect(() => {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try {
        const [analysis, recording, items] = await Promise.all([request<Analysis>('analysis'), request<Recording>('recording', { preview_active: !document.hidden && document.hasFocus() }), request<Item[]>('recordings')]);
        if (!stopped) {
          setAnalysis(analysis); setCapture(recording); setItems(items);
          if (recording.recording) setMode(recording.replay ? 'replay' : 'record');
          if (!analysis.busy && analysis.id && analysis.id !== completedAnalysis.current) {
            completedAnalysis.current = analysis.id;
            // A background save must not pull the user away from a new recording or another edit.
            if (!recording.recording && !editorOpen.current) setEditor(analysis.id);
          }
        }
      } catch (e) { if (!stopped) setError(String(e)); }
      if (!stopped) timer = setTimeout(poll, 500);
    };
    void poll();
    let saved: CaptureSource | null = null;
    try {
      const value = JSON.parse(localStorage.getItem(sourceKey) ?? 'null')
        ?? JSON.parse(localStorage.getItem('autorecord-resume-replay') ?? 'null')?.source;
      if (value && ['monitor', 'window'].includes(value.kind) && typeof value.id === 'string' && typeof value.name === 'string') saved = value;
    } catch { /* Ignore invalid saved selections. */ }
    void request<CaptureSource[]>('capture_sources', { kind: saved?.kind ?? 'monitor' }).then(data => {
      if (stopped || sourceChosen.current) return;
      const selected = saved ? restoreSource(saved, data) : data[0] ?? null;
      if (selected) chooseSource(selected);
      else if (saved) {
        setSource(null);
        setChoosingSource(true);
      }
    }).catch(e => { if (!stopped) setError(String(e)); });
    return () => { stopped = true; clearTimeout(timer); };
  }, []);
  useEffect(() => {
    const listener = listen('close-blocked', () => setError('녹화를 종료하고 분석·영상 저장이 끝난 뒤 앱을 닫아 주세요.'));
    return () => { void listener.then(unlisten => unlisten()); };
  }, []);
  useEffect(() => {
    const previous = previousCapture.current;
    previousCapture.current = capture;
    if (capture.recording && previous.recording && capture.bookmarks > previous.bookmarks) {
      const glow = bookmarkGlow.current;
      glow?.getAnimations().forEach(animation => animation.cancel());
      glow?.animate([{ opacity: .18 }, { opacity: 1, offset: .15 }, { opacity: .18 }], { duration: 700 });
    }
  }, [capture]);
  const busy = working || capture.busy || capture.recording;
  const bookmarkHotkey = capture.recording ? (capture.bookmark_hotkey ?? bookmarkSettings.hotkey) : bookmarkSettings.hotkey;
  const open = (id: string) => { setAdding(null); setEditor(id); };
  const filteredItems = items.filter(item => item.name.toLowerCase().includes(search.trim().toLowerCase()));
  // A recording that is still saving (skeleton) or failed to save (reason and dismiss).
  const pendingItem = (item: Item, className: string) => <div key={item.id} className={className + ' pending-recording' + (item.failed ? ' failed' : '')} title={item.failed ? item.message : item.name}>
    <span className="recording-thumbnail" aria-hidden="true">{item.failed ? '!' : ''}</span>
    <span className={className === 'library-recording' ? 'library-recording-name' : 'recording-name'}>{item.name}<small role="status">{item.failed ? `저장 실패 · ${item.message}` : `${item.message} ${item.progress ?? 0}%`}</small>{!item.failed && <progress aria-label={item.name + ' 저장 진행률'} max="100" value={item.progress ?? 0}/>}</span>
    {item.failed && <button aria-label={item.name + ' 실패 알림 닫기'} onClick={() => void perform(async () => { await request('dismiss_job', { id: item.id }); await refresh(); })}>×</button>}
  </div>;
  return <div className="app">
    <div ref={bookmarkGlow} className={'bookmark-glow' + (capture.recording ? ' is-recording' : '')} aria-hidden="true"/>
    <aside>
      <section className={'sidebar-capture' + (capture.recording ? ' is-recording' : '')}><div className="sidebar-clock" aria-label={capture.recording ? '녹화 시간' : '녹화 대기'}>{timecode(capture.replay ? Math.min(replaySeconds, capture.seconds) : capture.seconds).slice(0, 8)}</div><label>녹화 모드<select aria-label="녹화 모드" value={mode} disabled={busy} onChange={e => setRecordingMode(e.target.value)}><option value="record">전체 녹화</option><option value="replay">간편 녹화</option></select></label><div className="capture-screen-setting"><label className="sidebar-microphone"><input type="checkbox" aria-label="녹화 화면" checked={!audio_only} disabled={busy} onChange={e => updateSettings({ audio_only: !e.target.checked })}/> 녹화 화면</label>{!audio_only && <button className="source-select" aria-label="녹화할 화면 선택" aria-haspopup="dialog" disabled={busy} onClick={() => setChoosingSource(true)}>{source?.name ?? '화면 선택'} <span>▦</span></button>}</div>{(!audio_only || mode === 'replay') && <details className="capture-quality"><summary>{audio_only ? '녹음 설정' : <>화질 설정 · {resolution === 'source' ? '원본' : resolution === '1920x1080' ? '1080p' : '720p'} · {fps} fps</>}</summary>{mode === 'replay' && <label>저장 구간<select aria-label="간편 녹화 저장 구간" value={replaySeconds} disabled={busy} onChange={e => updateSettings({ replay_seconds: Number(e.target.value) })}>{replayDurations.map(seconds => <option key={seconds} value={seconds}>{durationLabel(seconds)}</option>)}</select></label>}{!audio_only && <><label>해상도<select aria-label="녹화 해상도" value={resolution} disabled={busy || source?.kind === 'window'} onChange={e => updateSettings({ resolution: e.target.value })}><option value="source">화면과 같게</option><option value="1920x1080">1920 × 1080</option><option value="1280x720">1280 × 720</option></select></label><label>프레임 속도<select aria-label="초당 프레임" value={fps} disabled={busy} onChange={e => updateSettings({ fps: Number(e.target.value) })}><option value={60}>초당 60 프레임</option><option value={30}>초당 30 프레임</option></select></label></>}</details>}{capture.recording ? <><button disabled={working || capture.interrupted || (capture.replay && capture.seconds < 1)} onClick={() => void perform(async () => { await request('record_bookmark'); })}>{capture.replay ? (capture.saving ? `구간 확보 중 · 북마크 추가 (${bookmarkHotkey})` : `최근 ${replayLabel} 구간 추가 (${bookmarkHotkey})`) : `클립 추가 (${bookmarkHotkey})`}</button><button className="stop-record" disabled={working} onClick={() => void perform(async () => { let padding = {}; try { padding = JSON.parse(localStorage.getItem('autorecord-padding') ?? '{}'); } catch { /* Use default padding. */ } await request('record_stop', { padding, auto_export }); setCapture(current => ({ ...current, recording: false, busy: false, seconds: 0, bookmarks: 0, message: '' })); await refresh(); })}>{capture.replay ? '간편 녹화 중지' : capture.interrupted ? '녹화 복구' : '녹화 중지'}</button></> : <button className="primary" disabled={working || capture.busy || (!audio_only && !source)} onClick={() => void perform(async () => { if (mode === 'replay' && (source || audio_only)) { const resume = { source, microphone, fps, resolution, replay_seconds, auto_laughter: autoLaughter, ...(audio_only ? { audio_only: true } : {}) }; await startReplay(resume); } else { await request<Recording>('record_start', { ...(audio_only ? { audio_only: true } : {}), ...(source?.kind === 'window' ? { window: source.id } : { monitor: Number(source?.id) }), microphone, audio_capture_mode: bookmarkSettings.audio_capture_mode ?? 'system', audio_outputs: (bookmarkSettings.audio_capture_mode ?? 'system') !== 'system' ? bookmarkSettings.audio_outputs : undefined, microphone_mono: bookmarkSettings.microphone_mono ?? true, fps, resolution, replay: false, auto_laughter: autoLaughter, replay_seconds, bookmark_hotkey: bookmarkSettings.hotkey, auto_keywords: bookmarkSettings.enabled, keywords: bookmarkSettings.keywords }).then(setCapture); } })}>{capture.busy ? '녹화 준비 중' : mode === 'replay' ? '간편 녹화 시작' : '녹화 시작'}</button>}{capture.recording && capture.keyword_status && <p role="status">{capture.keyword_status}</p>}{capture.message && <p role="status">{capture.message}</p>}</section>
      <section className="sidebar-recordings"><input aria-label="녹화 검색" placeholder="녹화 검색" value={search} onChange={e => setSearch(e.target.value)}/><div className="sidebar-list">{filteredItems.map(item => item.pending ? pendingItem(item, 'sidebar-recording') : <div key={item.id} className={'sidebar-row' + (editor ? ' can-add' : '')}><button className="sidebar-recording" aria-current={editor === item.id ? 'page' : undefined} draggable={!!editor} onDragStart={e => { e.dataTransfer.setData(recordingDrag, item.id); e.dataTransfer.effectAllowed = 'copy'; }} onClick={e => { e?.currentTarget.blur(); open(item.id); }} title={item.name}><RecordingThumbnail id={item.id}/><span className="recording-name">{item.name}</span></button>{editor && <button className="sidebar-add" aria-label={item.name + ' 타임라인에 추가'} title="타임라인 끝에 추가" onClick={e => { e.currentTarget.blur(); setAdding(item.id); }}><svg aria-hidden="true" viewBox="0 0 16 16"><path d="M8 3v10M3 8h10"/></svg></button>}</div>)}{!filteredItems.length && <p>{search ? '검색 결과가 없습니다' : '저장된 녹화가 없습니다'}</p>}</div></section>    <div className="sidebar-actions"><button onClick={() => void perform(async () => { await request('open_folder'); })}>내보낸 영상 폴더 열기</button><button onClick={() => { setSettingsSection(null); setShowSettings(true); }}>⚙ 설정</button></div></aside>
    {showSettings && <Settings initialSection={settingsSection} value={{ ...bookmarkSettings, microphone, auto_laughter: autoLaughter, auto_export }} locked={busy} close={() => { setShowSettings(false); setSettingsSection(null); }} save={value => {
      try { localStorage.setItem('autorecord-bookmark-settings', JSON.stringify({ ...value, keywordDefaultsVersion: 2 })); }
      catch { setError('설정을 저장하지 못했습니다.'); return; }
      setBookmarkSettings(value); setShowSettings(false); setSettingsSection(null);
    }}/>}
    <main><UpdateNotice/>{capture.recording && <header> <button className="recording-pill" disabled={capture.interrupted} onClick={() => void perform(async () => { await request('record_bookmark'); })}>{capture.interrupted ? '녹화 중단' : capture.replay ? '● 간편 녹화' : '● 녹화 중'} {timecode(capture.seconds).slice(0, 8)} · 북마크 {capture.bookmarks} ＋</button></header>}
      {!capture.recording && !editor && !audio_only && source && <IdlePreview key={source.kind + source.id} source={source}/>}
      {capture.recording && <LiveMonitor capture={capture} report={setError}/>}
      {editor ? <Editor key={editor} id={editor} back={() => setEditor(null)} report={setError} openSettings={section => { setSettingsSection(section ?? null); setShowSettings(true); }} captureActive={capture.recording} bookmarkHotkey={bookmarkHotkey} adding={adding} added={() => setAdding(null)}/> : <>
        <section className="import-panel"><button disabled={busy || analysis.busy} onClick={() => void perform(async () => { const result = await request<{ path: string }>('pick'); if (result.path) setVideo(result.path); })}>영상·음성 가져오기</button>
          {video && <div className="import-file"><span title={video}>{video}</span><button className="primary" disabled={busy || analysis.busy} onClick={() => void perform(async () => { await request('analyze', { video }); setAnalysis({ busy: true, progress: 0, message: '분석을 준비하고 있습니다…', id: null }); })}>웃음 분석 시작</button></div>}
          {(analysis.busy || analysis.message) && <div className="progress-area" role="status"><div><span>{analysis.message}</span><span>{analysis.progress}%</span></div><progress aria-label="웃음 분석 진행률" max="100" value={analysis.progress}/>{analysis.id && <button onClick={() => open(analysis.id!)}>결과 열기</button>}</div>}
        </section>
        <section className="collection" aria-label="저장된 녹화">
          {search && <div className="collection-heading"><button onClick={() => setSearch('')}>검색 지우기</button></div>}
          {filteredItems.length ? <div className="recording-grid">{filteredItems.map(item => item.pending ? pendingItem(item, 'library-recording') : <button key={item.id} className="library-recording" onClick={e => { e?.currentTarget.blur(); open(item.id); }} title={item.name}><RecordingThumbnail id={item.id} large/><span className="library-recording-name">{item.name}</span></button>)}</div> : <div className="empty"><p>{search ? '검색 결과가 없습니다' : '저장된 영상이 없습니다'}</p></div>}
        </section>
      </>}
      {error && <div className="error" role="alert">{error}<button aria-label="오류 닫기" onClick={() => setError('')}>×</button></div>}
      {choosingSource && <SourcePicker selected={source} choose={chooseSource} close={() => setChoosingSource(false)}/>}
      {deleting && <Confirm title="녹화 프로젝트를 삭제할까요?" cancel={() => setDeleting(null)} confirm={() => { const item = deleting; setDeleting(null); void perform(async () => { await request('delete', { id: item.item.id, confirm: true, original: deleteOriginal, video_confirmation: deleteOriginal ? item.video : undefined }); localStorage.removeItem('autorecord-draft:' + item.item.id); await refresh(); }); }}><p className="delete-name">{deleting.item.name}</p><p>프로젝트·북마크·미리보기를 삭제합니다. 저장한 편집 파일은 유지합니다.</p><label><input type="checkbox" checked={deleteOriginal} onChange={e => setDeleteOriginal(e.target.checked)}/> 원본 파일도 영구 삭제</label>{deleteOriginal && <p className="delete-path">{deleting.video}<br/>원본 파일은 복구할 수 없습니다.</p>}</Confirm>}
    </main>
  </div>;
}

