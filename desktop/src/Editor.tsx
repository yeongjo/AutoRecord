import { Waveform } from './Waveform';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { request, requestWaveform, timecode, type Clip, type ProjectState, type Scores, type WaveformData, type AudioPreview, type ShareConfig } from './api';
import { clipAt, dropPoints, entries, fit, nextJump, rangeSelect, sourceTime, split, trim, trimAt, validClips } from './timeline';
import { Confirm } from './Confirm';
import { ClipThumbnails } from './ClipThumbnails';
import { createThumbnails, joinThumbnails, type Thumbnails } from './thumbnails';
import { createPlayer } from './player';
import { ScoreGraph, ScoreLegend } from './ScoreGraph';
import { scrubHandlers } from './scrub';

/** Drag data type of a recording dragged from the sidebar. */
export const recordingDrag = 'application/x-autorecord-recording';

export function Editor({ id, back, report, openSettings, captureActive = false, bookmarkHotkey = 'F4', adding = null, added }: { id: string; back: () => void; report: (message: string) => void; openSettings?: (section?: 'discord' | 'youtube') => void; captureActive?: boolean; bookmarkHotkey?: string; adding?: string | null; added?: () => void }) {
  const [state, setState] = useState<ProjectState | null>(null);
  const [clips, setClips] = useState<Clip[]>([]);
  const [active, setActive] = useState<number | null>(null);
  const [view, setView] = useState<'source' | 'clips'>('clips');
  const [zoom, setZoom] = useState(100);
  const [width, setWidth] = useState(800);
  const [at, setAt] = useState(0);
  const [before, setBefore] = useState(8);
  const [after, setAfter] = useState(3);
  const [threshold, setThreshold] = useState(.12);
  const [pending, setPending] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [confirm, setConfirm] = useState<'reselect' | null>(null);
  const [thumbnails, setThumbnails] = useState<Thumbnails | null>(null);
  const [scores, setScores] = useState<Scores | null>(null);
  const [scoreError, setScoreError] = useState('');
  const [waveform, setWaveform] = useState<WaveformData | null>(null);
  const video = useRef<HTMLVideoElement & HTMLAudioElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const initial = useRef(false);
  const drag = useRef<{ index: number; edge: 'start' | 'end'; x: number; initial: number; clips: Clip[] } | null>(null);
  const [audio, setAudio] = useState<AudioPreview[] | null>(null);
  const [audioError, setAudioError] = useState('');
  const [audioEnabled, setAudioEnabled] = useState<boolean[]>([]);
  const audioElements = useRef(new Map<number, HTMLAudioElement>());
  const audioSelection = useRef<boolean[]>([]);
  audioSelection.current = audioEnabled;
  // Appended after the older hooks so their order stays put.
  const [marked, setMarked] = useState<number[]>([]);
  const [revision, setRevision] = useState(0);
  const [saveState, setSaveState] = useState<'' | 'saving' | 'saved' | 'error'>('');
  const [help, setHelp] = useState(false);
  const [flash, setFlash] = useState<{ text: string; key: number } | null>(null);
  const clipsRef = useRef(clips);
  clipsRef.current = clips;
  const dirtyRef = useRef(dirty);
  dirtyRef.current = dirty;
  const revisionRef = useRef(0);
  const saving = useRef<Promise<void>>(Promise.resolve());
  const masterAudio = useRef<AudioContext | null>(null);
  const routed = useRef(new WeakSet<HTMLMediaElement>());
  const markedRef = useRef(marked);
  markedRef.current = marked;
  const atRef = useRef(0);
  // Bumped after another recording is joined, so scores, waveforms and audio load again.
  const [version, setVersion] = useState(0);
  const [drop, setDrop] = useState<{ at: number; x: number } | null>(null);
  const [joining, setJoining] = useState(false);
  const player = useRef<ReturnType<typeof createPlayer> | null>(null);
  // A joined timeline preloads the next range in a second video.
  const spare = useRef<HTMLVideoElement>(null);
  const viewRef = useRef(view);
  viewRef.current = view;
  const [canUndo, setCanUndo] = useState<boolean | null>(null);
  const [canRedo, setCanRedo] = useState<boolean | null>(null);
  const [shareModal, setShareModal] = useState<'discord' | 'youtube' | null>(null);
  const [discordMessage, setDiscordMessage] = useState('');
  const [ytTitle, setYtTitle] = useState(() => id.replace(/\.json$/i, ''));
  const [ytDescription, setYtDescription] = useState('');
  const [ytPrivacy, setYtPrivacy] = useState<'unlisted' | 'private' | 'public'>('unlisted');
  const [copiedUrl, setCopiedUrl] = useState(false);
  const busyRef = useRef(false);
  // The media element itself, or for a joined timeline a player that speaks timeline seconds.
  const head = () => (player.current ?? video.current)!;
  useEffect(() => () => { void masterAudio.current?.close(); }, []);
  // With separate audio tracks the videos themselves are silenced, each element once.
  useEffect(() => {
    if (!audio?.length) return;
    for (const element of [video.current, spare.current]) {
      if (!element || routed.current.has(element)) continue;
      const context = masterAudio.current ??= new AudioContext();
      const gain = context.createGain(); gain.gain.value = 0;
      context.createMediaElementSource(element).connect(gain).connect(context.destination);
      routed.current.add(element);
    }
  }, [audio, state?.preview_ready, !!state?.parts]);
  const draftKey = 'autorecord-draft:' + id;

  const reload = async (replace = false) => {
    const data = await request<ProjectState>('project', { id });
    busyRef.current = data.busy;
    setState(data);
    setCanUndo(Boolean(data.can_undo));
    setCanRedo(Boolean(data.can_redo));
    if (!initial.current || replace) {
      setClips(data.project.clips);
      if (!initial.current) setAudioEnabled(data.project.audio_tracks?.map(t => t.enabled) ?? []);
      if (!initial.current) {
        let padding = data.project.padding ?? { before: 8, after: 3 };
        try { padding = JSON.parse(localStorage.getItem('autorecord-padding') ?? 'null') ?? padding; } catch { /* Use project settings if preferences cannot be read. */ }
        setBefore(Number.isFinite(padding.before) && padding.before >= 0 && padding.before <= 60 ? padding.before : 8);
        setAfter(Number.isFinite(padding.after) && padding.after >= 0 && padding.after <= 60 ? padding.after : 3);
        try {
          const draft = JSON.parse(localStorage.getItem(draftKey) ?? 'null');
          if (draft?.video === data.project.video && draft?.duration === data.project.duration && validClips(draft.clips, data.project.duration)) {
            setClips(draft.clips); setDirty(true);
            if (Array.isArray(draft.audio_enabled) && draft.audio_enabled.length === data.project.audio_tracks?.length && draft.audio_enabled.every((v: unknown) => typeof v === 'boolean')) setAudioEnabled(draft.audio_enabled);
          }
        } catch { /* Keep the saved project when a draft cannot be read. */ }
      }
      setThreshold(data.project.detection?.threshold ?? .12);
      initial.current = true;
    }
  };
  useEffect(() => {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try { await reload(); } catch (e) { if (!stopped) report(String(e)); }
      if (!stopped) timer = setTimeout(poll, busyRef.current ? 500 : 1500);
    };
    void poll();
    return () => { stopped = true; clearTimeout(timer); };
  }, [id]);
  useEffect(() => {
    let active = true;
    void request<Scores>('project_scores', { id }).then(data => { if (active) setScores(data); })
      .catch(error => { if (active) setScoreError(String(error)); });
    return () => { active = false; };
  }, [id, version]);
  useEffect(() => {
    if (!state?.preview_ready || state.project.audio_only) return;
    const source = state.parts ? joinThumbnails(state.parts) : createThumbnails(state.thumbnail_url ?? state.video_url);
    setThumbnails(source);
    return () => { source.close(); };
  }, [state?.preview_ready, state?.video_url]);
  useEffect(() => {
    if (!state?.project.audio_only) return;
    let active = true;
    void requestWaveform(id, () => active).then(data => { if (active) setWaveform(data); }).catch(error => { if (active) report(String(error)); });
    return () => { active = false; };
  }, [id, state?.project.audio_only, version]);
  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const load = async () => {
      try {
        const result = await request<AudioPreview[] | { busy?: boolean; error?: string }>('project_audio', { id });
        if (!active) return;
        if (Array.isArray(result)) setAudio(result);
        else if (result.error) setAudioError(result.error);
        else timer = setTimeout(load, 500);
      } catch (error) { if (active) setAudioError(String(error)); }
    };
    void load();
    return () => { active = false; clearTimeout(timer); };
  }, [id, version]);
  useEffect(() => {
    if (!audio) return;
    let frame: number;
    const sync = () => {
      const master = head();
      if (master) audio.forEach((track, index) => {
        const player = audioElements.current.get(track.index);
        if (!player) return;
        player.muted = !audioSelection.current[index] || master.muted;
        player.volume = master.volume;
        player.playbackRate = master.playbackRate;
        if (Math.abs(player.currentTime - master.currentTime) > .08) player.currentTime = master.currentTime;
        if (master.paused || master.seeking || master.readyState < 3) player.pause();
        else if (player.paused && player.readyState >= 2) void player.play().catch(error => { if (error.name !== 'AbortError') setAudioError(String(error)); });
      });
      frame = requestAnimationFrame(sync);
    };
    frame = requestAnimationFrame(sync);
    return () => { cancelAnimationFrame(frame); audioElements.current.forEach(player => player.pause()); };
  }, [audio]);
  useEffect(() => {
    if (!state?.preview_ready || !state.parts) return;
    const parts = state.parts;
    const joined = createPlayer([() => video.current, () => spare.current], parts);
    player.current = joined;
    joined.start();
    let frame = requestAnimationFrame(function tick() {
      joined.tick();
      joined.plan(nextJump(clipsRef.current, viewRef.current, joined.currentTime, parts));
      frame = requestAnimationFrame(tick);
    });
    return () => { cancelAnimationFrame(frame); player.current = null; };
  }, [state?.preview_ready, state?.video_url]);
  useEffect(() => {
    if (!viewport.current) return;
    const observer = new ResizeObserver(events => setWidth(events[0].contentRect.width));
    observer.observe(viewport.current);
    return () => observer.disconnect();
  }, [!!state]);
  useLayoutEffect(() => {
    if (viewport.current && state) viewport.current.scrollLeft = fit(clips, state.project.duration, width, view).scrollLeft * zoom / 100;
  }, [view, width, !!state]);

  const edit = (next: Clip[]) => {
    setClips(next); setDirty(true);
    clipsRef.current = next; dirtyRef.current = true; setRevision(++revisionRef.current);
    if (state) {
      try { localStorage.setItem(draftKey, JSON.stringify({ video: state.project.video, duration: state.project.duration, clips: next, audio_enabled: audioSelection.current })); }
      catch { report('임시 편집을 보관하지 못했습니다. 앱을 종료하기 전에 저장하세요.'); }
    }
  };
  const clearDraft = () => { setDirty(false); dirtyRef.current = false; localStorage.removeItem(draftKey); };
  const action = (name: string, payload: object = {}) => request<{ project?: ProjectState['project']; can_undo?: boolean; can_redo?: boolean; reshaped?: boolean }>('project_action', { id, action: name, payload: { audio_enabled: audioSelection.current, ...payload } });
  const perform = async (work: () => Promise<void>) => {
    if (pending) return;
    setPending(true);
    try { await work(); } catch (e) { report(String(e)); } finally { setPending(false); }
  };
  // Saves run one after another; a draft is dropped only if nothing changed while it was saving.
  const save = (exporting = false) => {
    const run = saving.current.catch(() => {}).then(async () => {
      if (!exporting && !dirtyRef.current) return;
      const mine = revisionRef.current;
      setSaveState('saving');
      try {
        const res = await action(exporting ? 'export' : 'save', { clips: clipsRef.current });
        if (typeof res?.can_undo === 'boolean') setCanUndo(res.can_undo);
        if (typeof res?.can_redo === 'boolean') setCanRedo(res.can_redo);
      }
      catch (error) { setSaveState('error'); throw error; }
      if (mine === revisionRef.current) clearDraft();
      setSaveState('saved');
      if (exporting) await reload();
    });
    saving.current = run;
    return run;
  };
  useEffect(() => {
    if (!dirty || !state || state.busy || pending) return;
    const timer = setTimeout(() => { void save().catch(error => report(`자동 저장 실패: ${error}`)); }, 2500);
    return () => clearTimeout(timer);
  }, [dirty, revision, state?.busy, pending]);
  const history = (kind: 'undo' | 'redo') => perform(async () => {
    head()?.pause();
    await save();
    const result = await request<{ reshaped?: boolean; project?: ProjectState['project']; can_undo?: boolean; can_redo?: boolean }>('project_action', { id, action: kind, payload: {} });
    if (result.reshaped) {
      clearDraft(); setActive(null); setMarked([]); setAudio(null); setAudioError(''); setWaveform(null); setScores(null); setScoreError('');
      initial.current = false;
      await reload();
      setVersion(value => value + 1);
    } else if (result.project) {
      setClips(result.project.clips);
      clipsRef.current = result.project.clips;
      setAudioEnabled(result.project.audio_tracks?.map(t => t.enabled) ?? []);
      setActive(clipAt(result.project.clips, head()?.currentTime ?? 0, null));
      setMarked([]);
      clearDraft();
      setCanUndo(Boolean(result.can_undo));
      setCanRedo(Boolean(result.can_redo));
    }
  });
  const openShare = (target: 'discord' | 'youtube') => void perform(async () => {
    const config = await request<ShareConfig>('share_config');
    if (target === 'discord' && !config.discord.configured) {
      report('먼저 설정에서 디스코드 웹훅 URL을 등록하세요.');
      openSettings?.('discord');
      return;
    }
    if (target === 'youtube' && !config.youtube.connected) {
      report('먼저 설정에서 Google 계정을 연결하세요.');
      openSettings?.('youtube');
      return;
    }
    if (target === 'discord') setDiscordMessage(id.replace(/\.json$/i, ''));
    else { setYtTitle(id.replace(/\.json$/i, '')); setYtPrivacy('unlisted'); }
    setShareModal(target);
  });
  const startShare = (target: 'discord' | 'youtube') => {
    setShareModal(null);
    void perform(async () => {
      await save();
      setCopiedUrl(false);
      await action(target === 'discord' ? 'share_discord' : 'share_youtube', {
        clips: clipsRef.current,
        ...(target === 'discord' ? { message: discordMessage } : { title: ytTitle, description: ytDescription, privacy: ytPrivacy }),
      });
      await reload();
    });
  };
  useEffect(() => () => { if (dirtyRef.current) void save().catch(() => {}); }, []);
  const bookmark = () => perform(async () => {
    if (!state?.preview_ready || !video.current) return;
    await saving.current.catch(() => {});
    const result = await action('bookmark', { clips: clipsRef.current, seconds: head().currentTime, before, after });
    if (result.project) { setClips(result.project.clips); setActive(clipAt(result.project.clips, head()?.currentTime ?? 0, null)); setMarked([]); clearDraft(); }
    await reload();
  });
  // Joining or removing a recording: the timeline changes shape, so everything about it loads again.
  const reshape = (name: 'insert' | 'remove', payload: object) => perform(async () => {
    setJoining(true);
    try {
      await saving.current.catch(() => {});
      head()?.pause();
      await action(name, { ...payload, clips: clipsRef.current });
      clearDraft(); setActive(null); setMarked([]); setAudio(null); setAudioError(''); setWaveform(null); setScores(null); setScoreError('');
      initial.current = false;
      await reload();
      setVersion(value => value + 1);
    } finally { setJoining(false); }
  });
  const insert = (recording: string, at?: number) => { if (state && recording) void reshape('insert', { recording, at: at ?? state.project.duration }); };
  const dropAt = (clientX: number, track: Element) => {
    const x = (clientX - track.getBoundingClientRect().left) / scale;
    return dropPoints(clips, state!.project.duration, view).reduce((best, point) => Math.abs(point.x - x) < Math.abs(best.x - x) ? point : best);
  };
  const play = () => { void masterAudio.current?.resume(); void head()?.play().catch(error => {
    // A quick pause or tab switch can cancel an in-flight play request.
    if (error.name !== 'AbortError') report(String(error));
  }); };
  const targets = marked.length > 1 ? marked : active === null ? [] : [active];
  const remove = () => { if (targets.length) { edit(clips.map((clip, index) => targets.includes(index) ? { ...clip, selected: false } : clip)); setActive(null); setMarked([]); } };
  const pick = (index: number, range: boolean) => {
    const next = range && active !== null ? rangeSelect(clips, active, index) : [];
    if (!next.length) setActive(index);
    markedRef.current = next; setMarked(next);
  };
  // The clip under the playhead is the selection, so Delete needs no click. A multi-selection stays put.
  const follow = (seconds: number, force = false) => {
    setAt(seconds);
    if (!force && Math.abs(seconds - atRef.current) < .001) return;
    atRef.current = seconds;
    if (markedRef.current.length > 1) return;
    const list = clipsRef.current;
    // The clips view has no gaps: past the last clip the one just watched stays selected.
    setActive(previous => clipAt(list, seconds, previous) ?? (view === 'clips' ? previous : null));
  };
  const notify = (text: string) => setFlash(previous => ({ text, key: (previous?.key ?? 0) + 1 }));
  const skip = (seconds: number) => {
    if (!state?.preview_ready || !video.current) return;
    let target = Math.max(0, Math.min(state.project.duration, head().currentTime + seconds));
    // The clips view has no gaps, so skipping counts clip seconds only.
    if (view === 'clips' && entries(clips).length) {
      const position = entries(clips).reduce((sum, { clip }) => sum + Math.max(0, Math.min(clip.end, head().currentTime) - clip.start), 0);
      target = sourceTime(clips, view, Math.max(0, position + seconds), state.project.duration);
    }
    head().currentTime = target; follow(target);
    notify(`${seconds > 0 ? '+' : '−'}${Math.abs(seconds)}초`);
  };
  const speed = (step: number) => {
    if (!video.current) return;
    const rate = Math.round(Math.max(.3, Math.min(4, (head().playbackRate || 1) + step)) * 10) / 10;
    head().playbackRate = head().defaultPlaybackRate = rate;
    notify(`${rate.toFixed(1)}×`);
  };
  const cut = (edge: 'start' | 'end') => {
    if (!state?.preview_ready || !video.current || pending) return;
    const result = trimAt(clips, head().currentTime, edge, state.project.duration, active);
    if (!result) return;
    edit(result.clips); setActive(result.index); setMarked([]);
    notify(edge === 'start' ? '앞 잘라냄' : '뒤 잘라냄');
  };
  // The sidebar's + button: join at the end once this editor is free.
  useEffect(() => {
    if (!adding || !state || pending) return;
    added?.();
    insert(adding);
  }, [adding, !!state, pending]);
  const undoable = (canUndo ?? Boolean(state?.can_undo)) || dirty;
  const redoable = canRedo ?? Boolean(state?.can_redo);
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.defaultPrevented || document.querySelector('dialog[open]')) return;
      if ([...(e.ctrlKey ? ['Ctrl'] : []), ...(e.altKey ? ['Alt'] : []), ...(e.shiftKey ? ['Shift'] : []), e.key].join('+') === bookmarkHotkey && !e.metaKey) { e.preventDefault(); if (!captureActive && !e.repeat) void bookmark(); return; }
      const target = e.target as HTMLElement;
      if (e.altKey || e.metaKey || target.closest('input:not([type="checkbox"]):not([type="range"]),textarea,select,[contenteditable]:not([contenteditable="false"])')) return;
      // Physical keys (e.code) even while a Korean input method reports 'Process' or isComposing.
      const code = e.code || ({ ㅂ: 'KeyQ', ㅃ: 'KeyQ', ㅈ: 'KeyW', ㅉ: 'KeyW', ㅁ: 'KeyA', ㄴ: 'KeyS', ㅋ: 'KeyZ', ㅌ: 'KeyX', ㅛ: 'KeyY' } as Record<string, string>)[e.key] || e.key;
      if (e.ctrlKey) {
        if (code === 'KeyZ') { e.preventDefault(); if (!e.repeat && (e.shiftKey ? redoable : undoable)) void history(e.shiftKey ? 'redo' : 'undo'); }
        else if (code === 'KeyY' && !e.shiftKey) { e.preventDefault(); if (!e.repeat && redoable) void history('redo'); }
        return;
      }
      if (code.startsWith('Arrow') && target.closest('input[type="range"]')) return;
      if (e.key === '?') { e.preventDefault(); setHelp(true); return; }
      if (e.shiftKey) return;
      const seconds = ({ ArrowLeft: -5, ArrowRight: 5, KeyZ: -10, KeyX: 10 } as Record<string, number>)[code];
      if (seconds) { e.preventDefault(); skip(seconds); return; }
      if (code === 'KeyA' || code === 'KeyS') { e.preventDefault(); speed(code === 'KeyA' ? -.3 : .3); return; }
      if (code === 'KeyQ' || code === 'KeyW') { e.preventDefault(); if (!e.repeat) cut(code === 'KeyQ' ? 'start' : 'end'); return; }
      // Before the button check: a button that kept focus after a click must not swallow Delete.
      if (code === 'Delete') { e.preventDefault(); if (!e.repeat) remove(); return; }
      if (target.closest('input,button:not([role="tab"]),summary,a')) return;
      if (code === 'Space') { e.preventDefault(); if (!e.repeat && video.current) { if (head().paused) play(); else head().pause(); } }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  });

  if (!state) return <div className="empty" role="status">미디어를 준비하고 있습니다…</div>;
  const chosen = entries(clips);
  const duration = state.project.duration;
  const selectedDuration = chosen.reduce((sum, entry) => sum + entry.clip.end - entry.clip.start, 0);
  const formatDuration = (seconds: number) => seconds >= 3600
    ? `${Math.floor(seconds / 3600)}시간 ${Math.floor(seconds % 3600 / 60)}분`
    : seconds >= 60 ? `${Math.floor(seconds / 60)}분 ${Math.floor(seconds % 60)}초` : `${seconds.toFixed(1)}초`;
  const fullLength = view === 'source' ? duration : Math.max(selectedDuration, 1);
  const scale = fit(clips, duration, width, view).scale * zoom / 100;
  const displayAt = view === 'source' ? at : (() => {
    const entry = chosen.find(entry => at >= entry.clip.start && at <= entry.clip.end);
    return entry ? entry.position + at - entry.clip.start : -1;
  })();
  const seek = (seconds: number) => { if (video.current) { const target = Math.max(0, Math.min(duration, seconds)); head().currentTime = target; follow(target); } };
  const advance = (restart: boolean) => {
    if (!video.current || view !== 'clips' || !chosen.length || head().seeking) return;
    const current = head().currentTime;
    if (chosen.some(({ clip }) => current >= clip.start - .005 && current < clip.end - .005)) return;
    const next = chosen.find(({ clip }) => clip.start > current) ?? (restart ? chosen[0] : undefined);
    if (next) seek(next.clip.start); else head().pause();
  };
  const trimTo = (index: number, edge: 'start' | 'end', value: number, baseline = clips) => {
    if (!Number.isFinite(value)) return;
    const next = trim(baseline, index, edge, value, duration); edit(next); seek(next[index][edge]); setActive(index);
  };
  const changeView = (next: 'source' | 'clips') => { head()?.pause(); setActive(clipAt(clips, at, null)); setMarked([]); setView(next); setZoom(100); };
  const scrub = scrubHandlers((x, left) => { head()?.pause(); seek(sourceTime(clips, view, (x - left) / scale, duration)); });
  const tick = Math.max(1, Math.ceil(80 / scale));
  // One chip per added recording, in timeline order. A recording split by another shows once.
  const joined = state.parts?.filter((part, index, all) => all.findIndex(other => other.part_id === part.part_id) === index) ?? [];

  // A joined timeline has no native controls: they would only cover the current source.
  // Only the video on screen speaks for the timeline; the other one is preloading.
  const front = (element: EventTarget) => !player.current || element === player.current.element();
  const playback = { src: state.parts ? undefined : state.video_url, crossOrigin: 'anonymous' as const, controls: !state.parts, preload: 'auto', onClick: state.parts ? () => { if (head().paused) play(); else head().pause(); } : undefined, onSeeked: () => player.current?.tick(), onCanPlay: () => player.current?.tick(), onEnded: () => player.current?.tick(), onPlay: (e: { currentTarget: EventTarget }) => { if (front(e.currentTarget)) advance(true); }, onTimeUpdate: (e: { currentTarget: EventTarget }) => { if (video.current && front(e.currentTarget)) { player.current?.tick(); if (!head().paused) advance(false); follow(head().currentTime); } }, onLoadedData: (e: { currentTarget: EventTarget }) => { if (front(e.currentTarget)) { advance(true); follow(head()?.currentTime ?? 0, true); } }, onError: () => report('미디어를 재생하지 못했습니다. 원본 파일과 코덱을 확인하세요.') };
  return <section className="react-editor">
    {audio?.map(track => <audio key={track.index} ref={element => { if (element) audioElements.current.set(track.index, element); else audioElements.current.delete(track.index); }} src={track.url} preload="auto" onError={() => setAudioError(`${track.name} 재생 실패`)}/>)}
    {audioError && <p role="alert">오디오 트랙을 준비하지 못했습니다: {audioError}</p>}
    <div className="editor-title"><button className="quiet-button" disabled={pending} onClick={() => void perform(async () => { await save(); back(); })}>← 라이브러리</button><p className="subtitle" role="status">클립 {chosen.length}개 · {formatDuration(selectedDuration)}{saveState === 'saving' ? ' · 저장 중…' : saveState === 'error' ? ' · 저장 실패' : saveState === 'saved' && !dirty ? ' · 저장됨' : ''}</p><div className="editor-file-actions"><button className="quiet-button" aria-label="실행 취소" title="실행 취소 (Ctrl+Z)" disabled={pending || state.busy || !undoable} onClick={() => void history('undo')}><svg aria-hidden="true" viewBox="0 0 16 16" width="14" height="14"><path fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" d="M6 4 2.5 7.5 6 11M3 7.5h7a3.5 3.5 0 1 1 0 7H8"/></svg></button><button className="quiet-button" aria-label="다시 실행" title="다시 실행 (Ctrl+Y)" disabled={pending || state.busy || !redoable} onClick={() => void history('redo')}><svg aria-hidden="true" viewBox="0 0 16 16" width="14" height="14"><path fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" d="M10 4l3.5 3.5L10 11M13 7.5H6a3.5 3.5 0 1 0 0 7h2"/></svg></button><button className="help-button" aria-label="단축키 보기" title="단축키 (?)" onClick={() => setHelp(true)}>?</button><button className="primary" disabled={pending || state.busy || !chosen.length} onClick={() => void perform(() => save(true))}>내보내기</button><button disabled={pending || state.busy || !chosen.length} onClick={() => openShare('discord')}>디스코드</button><button disabled={pending || state.busy || !chosen.length} onClick={() => openShare('youtube')}>유튜브</button></div></div>
    {state.busy && state.progress != null && <div className="progress-area export-progress" role="status"><div><span>{state.message}</span><span>{state.progress}%</span></div><progress aria-label="내보내기 진행률" max="100" value={state.progress}/></div>}
    {state.output && !state.busy && <div className="export-result" role="status"><span>내보낸 파일</span><code title={state.output}>{state.output}</code><button onClick={() => void perform(async () => { await action('folder'); })}>저장 폴더 열기</button></div>}
    {state.share?.done && !state.busy && <div className="export-result" role="status"><span>{state.share.target === 'youtube' ? '유튜브 업로드' : '디스코드 업로드'}</span><code title={state.share.url ?? state.share.message}>{state.share.url ?? state.share.message}</code>{state.share.url && <><button onClick={() => { void navigator.clipboard?.writeText(state.share!.url!); setCopiedUrl(true); }}>{copiedUrl ? '복사됨' : 'URL 복사'}</button><button onClick={() => void perform(async () => { await request('open_url', { url: state.share!.url }); })}>브라우저로 열기</button></>}</div>}
    <div className={state.project.audio_only ? 'audio-stage' : 'video-stage'}>{flash && <span key={flash.key} className="player-flash" aria-live="polite">{flash.text}</span>}{state.preview_ready ? state.project.audio_only ? <><div className="audio-overview" onPointerDown={e => { const box = e.currentTarget.getBoundingClientRect(); seek((e.clientX-box.left)/box.width*duration); }}><Waveform data={waveform}/></div><audio key={state.video_url} ref={video} {...playback}/></> : <><video key={'a' + state.video_url} ref={video} {...playback}/>{state.parts && <video key={'b' + state.video_url} ref={spare} {...playback}/>}</> : <p role="status">미리보기를 준비하고 있습니다…</p>}</div>
    {!!state.project.review_regions?.length && <section className="review-regions" aria-label="웃음 검사 비교 구간">
      <strong>웃음 검사 비교</strong><p>후보를 누르면 구간 1초 전으로 이동합니다. 재생해서 실제 웃음인지 확인해 주세요. 그래프는 비교 실험에서 검사한 전체 점수입니다.</p>
      <div>{state.project.review_regions.map((region, index) => <button key={index} disabled={!state.preview_ready} aria-current={at >= region.start && at <= region.end ? 'true' : undefined} onClick={() => { changeView('source'); seek(region.start - 1); }}>
        <strong>{index + 1}. {region.label}</strong><span>{timecode(region.start)} – {timecode(region.end)} · 최고 {(region.score * 100).toFixed(1)}점</span>
      </button>)}</div>
    </section>}
    <div className="editor-controls"><div className="timeline-tabs" role="tablist" aria-label="타임라인 보기">{(['clips', 'source'] as const).map(tab => <button key={tab} id={'timeline-tab-' + tab} role="tab" aria-selected={view === tab} aria-controls="timeline-panel" tabIndex={view === tab ? 0 : -1} aria-keyshortcuts="Space" onClick={() => { if (view !== tab) changeView(tab); }} onKeyDown={e => {
      if (['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) {
        e.preventDefault();
        const next = e.key === 'Home' ? 'clips' : e.key === 'End' ? 'source' : tab === 'source' ? 'clips' : 'source';
        if (view !== next) changeView(next);
        document.getElementById('timeline-tab-' + next)?.focus();
      }
    }}>{tab === 'source' ? (state.project.audio_only ? '전체 음성' : '전체 영상') : '클립'}</button>)}</div><div className="clip-actions"><button title={`클립 추가 (${bookmarkHotkey})`} aria-keyshortcuts={bookmarkHotkey} disabled={pending || !state.preview_ready} onClick={() => void bookmark()}>클립 추가</button><button disabled={pending} onClick={() => { head()?.pause(); const next = split(clips, at); setMarked([]); edit(next); setActive(clipAt(next, at, null)); }}>분할</button><button title="선택한 클립 삭제 (Delete)" aria-keyshortcuts="Delete" disabled={!targets.length || pending} onClick={remove}>삭제</button></div></div>
    <div className="timeline-heading"><span title="재생 위치 / 원본 길이">{timecode(at).slice(0, 8)} <span className="duration">/ {timecode(duration).slice(0, 8)}</span></span><ScoreLegend scores={scores}/><div className="zoom-control" role="group" aria-label="타임라인 확대"><button aria-label="타임라인 축소" disabled={zoom <= 25} onClick={() => setZoom(value => Math.max(25, value - 25))}>−</button><input aria-label="타임라인 확대 배율" type="range" min="25" max="400" value={zoom} onChange={e => setZoom(Number(e.target.value))}/><button aria-label="타임라인 확대" disabled={zoom >= 400} onClick={() => setZoom(value => Math.min(400, value + 25))}>+</button><button className="zoom-value" aria-label="타임라인 배율 100%로 초기화" title="화면에 맞추기" onClick={() => setZoom(100)}>{Math.round(zoom)}%</button></div></div>
    {joined.length > 1 && <ol className="joined-recordings" aria-label="묶은 녹화">{joined.map(part => <li key={part.part_id}><span title={part.title}>{part.title}</span><button aria-label={part.title + ' 빼기'} title="타임라인에서 빼기" disabled={pending || state.busy} onClick={() => void reshape('remove', { part_id: part.part_id })}><svg aria-hidden="true" viewBox="0 0 16 16"><path d="m4 4 8 8M12 4l-8 8"/></svg></button></li>)}</ol>}
    <div ref={viewport} id="timeline-panel" role="tabpanel" aria-labelledby={'timeline-tab-' + view} className="timeline-viewport" onDragOver={e => { if (!e.dataTransfer.types.includes(recordingDrag)) return; e.preventDefault(); if (pending || state.busy) { e.dataTransfer.dropEffect = 'none'; return; } e.dataTransfer.dropEffect = 'copy'; setDrop(dropAt(e.clientX, e.currentTarget.firstElementChild!)); }} onDragLeave={e => { if (!e.currentTarget.contains(e.relatedTarget as Node)) setDrop(null); }} onDrop={e => { if (!e.dataTransfer.types.includes(recordingDrag)) return; e.preventDefault(); const point = dropAt(e.clientX, e.currentTarget.firstElementChild!); setDrop(null); insert(e.dataTransfer.getData(recordingDrag), point.at); }} onWheel={e => { if (e.ctrlKey) { e.preventDefault(); setZoom(current => Math.max(25, Math.min(400, current * (e.deltaY < 0 ? 1.1 : 1 / 1.1)))); } }}><div className="timeline-track" style={{ width: fullLength * scale, height: 272 + (audio?.length ?? 0) * 70 }} {...scrub} onDoubleClick={e => { const y = e.clientY - e.currentTarget.getBoundingClientRect().top; if (y < 45 || y > 161) return; const seconds = (e.clientX - e.currentTarget.getBoundingClientRect().left) / scale; const entry = chosen.find(({ clip, position }) => { const start = view === 'source' ? clip.start : position; return seconds >= start && seconds <= start + clip.end - clip.start; }); if (entry) { seek(entry.clip.start); play(); } }}>
      <div className="timeline-ruler">{Array.from({ length: Math.ceil(fullLength / tick) }, (_, i) => <span key={i} style={{ left: i * tick * scale }}>{timecode(i * tick).slice(0, 8)}</span>)}</div>
      {view === 'source' && state.project.review_regions?.map((region, index) => <div key={index} className="timeline-review-region" aria-hidden="true" style={{ left: region.start * scale, width: (region.end - region.start) * scale }}/>) }
      {chosen.map(({ clip, index, position }) => <article key={index} className={'timeline-clip' + (targets.includes(index) ? ' active' : '')} style={{ left: (view === 'source' ? clip.start : position) * scale, width: (clip.end - clip.start) * scale }} tabIndex={0} aria-label={'클립 ' + (index + 1)} onPointerDown={e => pick(index, e.shiftKey)} onKeyDown={e => { if (e.key === 'Enter') pick(index, e.shiftKey); }}><>{state.project.audio_only ? <Waveform data={waveform} start={clip.start} end={clip.end}/> : <ClipThumbnails source={thumbnails} start={clip.start} end={clip.end} width={(clip.end - clip.start) * scale}/>}</><strong>클립 {index + 1}</strong><small>{formatDuration(clip.end - clip.start)}</small>{(['start', 'end'] as const).map(edge => <button key={edge} className={'trim-handle ' + edge} aria-label={'클립 ' + (index + 1) + (edge === 'start' ? ' 시작' : ' 끝') + ' 조절'} onClick={e => e.stopPropagation()} onPointerDown={e => { e.preventDefault(); e.stopPropagation(); head()?.pause(); setActive(index); setMarked([]); e.currentTarget.setPointerCapture(e.pointerId); drag.current = { index, edge, x: e.clientX, initial: clip[edge], clips }; }} onPointerMove={e => { const moving = drag.current; if (moving?.index === index && moving.edge === edge) trimTo(index, edge, moving.initial + (e.clientX - moving.x) / scale, moving.clips); }} onPointerUp={() => { drag.current = null; }} onPointerCancel={() => { drag.current = null; }} onKeyDown={e => { if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') { e.preventDefault(); trimTo(index, edge, clip[edge] + (e.key === 'ArrowLeft' ? -.1 : .1)); } }}/>)}</article>)}
      {audio?.map((track, index) => <div className={'audio-timeline-row' + (audioEnabled[index] ? '' : ' is-muted')} key={track.index}>
        <label onPointerDown={e => e.stopPropagation()}><input type="checkbox" checked={audioEnabled[index] ?? true} onChange={e => { const next = audioEnabled.map((value, i) => i === index ? e.target.checked : value); setAudioEnabled(next); audioSelection.current = next; edit(clips); }}/>{track.name}</label>
        <div className="audio-timeline-waveforms">{view === 'source' ? <Waveform data={track.waveform}/> : chosen.map(({ clip, index, position }) => <div key={index} style={{ position: 'absolute', left: position * scale, width: (clip.end - clip.start) * scale, height: '100%' }}><Waveform data={track.waveform} start={clip.start} end={clip.end}/></div>)}</div>
      </div>)}
      {scores?.available && scores.series.length > 0 ? <ScoreGraph scores={scores} clips={clips} view={view} scale={scale} length={fullLength} duration={duration} threshold={threshold} at={displayAt} seek={seek}/> : <p className="score-empty">{scoreError || (scores ? '저장된 웃음 점수가 없습니다. 원본 영상을 다시 분석하면 그래프가 표시됩니다.' : '웃음 점수를 불러오는 중…')}</p>}
      {displayAt >= 0 && <div className="playhead" style={{ left: displayAt * scale }}/>}
      {drop && <div className="drop-indicator" style={{ left: Math.max(0, drop.x * scale - 2) }}/>}</div></div>
    <div className="editor-status" role="status"><span>{joining ? '타임라인을 다시 만드는 중…' : state.busy && state.progress != null ? '' : <>{state.busy ? '영상 처리 중… ' : ''}{state.message}</>}</span></div>
    {active !== null && clips[active]?.selected && <div className="clip-inspector"><strong>클립 {active + 1}</strong><span>{clips[active].suitability_score != null ? `웃음 점수 ${clips[active].suitability_score}` : '수동 북마크'}</span>{(['start', 'end'] as const).map(edge => <label key={edge}>{edge === 'start' ? '시작' : '끝'} (초) <input type="number" min="0" max={duration} step="0.1" onFocus={() => head()?.pause()} value={Number(clips[active][edge].toFixed(3))} onChange={e => trimTo(active, edge, Number(e.target.value))}/></label>)}</div>}
    <details className="auto-settings"><summary>자동 선택 설정<svg aria-hidden="true" viewBox="0 0 16 16"><path d="m5 6 3 3 3-3"/></svg></summary><div className="auto-settings-body"><div className="auto-settings-fields"><label className="threshold-setting"><span>웃음 기준</span><input aria-label="웃음 기준" type="number" min="0.001" max="1" step="0.01" value={threshold} onChange={e => setThreshold(Number(e.target.value))}/></label>{(['before', 'after'] as const).map(key => <label key={key} className="padding-setting"><span>{key === 'before' ? '앞 여유' : '뒤 여유'}</span><output>{key === 'before' ? before : after}<span className="unit">초</span></output><input aria-label={key === 'before' ? '클립 앞 여유' : '클립 뒤 여유'} type="range" min="0" max="60" step="0.5" value={key === 'before' ? before : after} onChange={e => { const value = Number(e.target.value); if (key === 'before') setBefore(value); else setAfter(value); localStorage.setItem('autorecord-padding', JSON.stringify({ before: key === 'before' ? value : before, after: key === 'after' ? value : after })); }}/></label>)}</div><div className="auto-settings-footer"><p>다시 선택하면 현재 클립 편집이 대체됩니다.</p><button disabled={pending || state.busy || state.project.sample_count === undefined} onClick={() => setConfirm('reselect')}>클립 다시 선택</button></div></div></details>
    {help && <dialog className="shortcuts" aria-label="단축키" ref={element => { if (element && !element.open) element.showModal(); }} onClose={() => setHelp(false)} onKeyDown={e => { if (e.key === '?') { e.preventDefault(); setHelp(false); } }} onClick={e => { if (e.target === e.currentTarget) setHelp(false); }}>
      <div><h2>단축키</h2><button aria-label="닫기" autoFocus onClick={() => setHelp(false)}>×</button></div>
      <dl>{[[['Space'], '재생 · 일시정지'], [['←', '→'], '5초 이동'], [['Z', 'X'], '10초 이동'], [['A', 'S'], '0.3배속 느리게 · 빠르게'], [['Q', 'W'], '재생 위치에서 앞 · 뒤 자르기'], [['Shift', '클릭'], '클립 범위 선택'], [['Delete'], '재생 위치(또는 선택한) 클립 삭제'], [['Ctrl', 'Z'], '실행 취소'], [['Ctrl', 'Y'], '다시 실행'], [[bookmarkHotkey], '클립 추가'], [['Ctrl', '휠'], '타임라인 확대 · 축소'], [['?'], '이 창 열기 · 닫기']].map(([keys, label]) => <div key={label as string}><dt>{(keys as string[]).map(key => <kbd key={key}>{key}</kbd>)}</dt><dd>{label}</dd></div>)}</dl>
    </dialog>}
    {shareModal && <dialog className="confirm-dialog" aria-label={shareModal === 'discord' ? '디스코드로 올리기' : '유튜브로 올리기'} ref={element => { if (element && !element.open) element.showModal(); }} onCancel={e => { e.preventDefault(); setShareModal(null); }} onClick={e => { if (e.target === e.currentTarget) setShareModal(null); }}>
      <h2>{shareModal === 'discord' ? '디스코드로 올리기' : '유튜브로 올리기'}</h2>
      {shareModal === 'discord' ? <>
        <label>메시지 (선택)<input type="text" aria-label="디스코드 메시지" placeholder="함께 보낼 메시지" maxLength={200} value={discordMessage} onChange={e => setDiscordMessage(e.target.value)}/></label>
        <div className="dialog-actions"><button onClick={() => setShareModal(null)}>취소</button><button className="primary" autoFocus onClick={() => startShare('discord')}>디스코드로 올리기</button></div>
      </> : <>
        <label>제목<input type="text" aria-label="유튜브 제목" maxLength={100} value={ytTitle} onChange={e => setYtTitle(e.target.value)}/></label>
        <label>설명 (선택)<textarea aria-label="유튜브 설명" rows={3} maxLength={5000} value={ytDescription} onChange={e => setYtDescription(e.target.value)}/></label>
        <label>공개 범위<select aria-label="유튜브 공개 범위" value={ytPrivacy} onChange={e => setYtPrivacy(e.target.value as 'unlisted' | 'private' | 'public')}>
          <option value="unlisted">일부공개 (기본)</option>
          <option value="private">비공개</option>
          <option value="public">공개</option>
        </select></label>
        <div className="dialog-actions"><button onClick={() => setShareModal(null)}>취소</button><button className="primary" disabled={!ytTitle.trim()} autoFocus onClick={() => startShare('youtube')}>유튜브에 올리기</button></div>
      </>}
    </dialog>}
    {confirm && <Confirm title="자동 선택을 다시 만드시겠습니까?" cancel={() => setConfirm(null)} confirm={() => { setConfirm(null); void perform(async () => { head()?.pause(); await action('reselect', { threshold, before, after }); clearDraft(); setActive(null); setMarked([]); await reload(true); }); }}><p>현재 클립 편집을 대체합니다. {bookmarkHotkey}로 추가한 북마크는 유지됩니다.</p></Confirm>}
  </section>;
}

