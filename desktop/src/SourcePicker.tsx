import { useEffect, useRef, useState } from 'react';
import { request } from './api';

export type CaptureSource = { kind: 'monitor' | 'window'; id: string; name: string; process_name?: string | null; thumbnail?: string | null };

export function SourcePicker({ selected, choose, close }: { selected: CaptureSource | null; choose: (source: CaptureSource) => void; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [kind, setKind] = useState<CaptureSource['kind']>(selected?.kind ?? 'monitor');
  const [sources, setSources] = useState<CaptureSource[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState('');
  const [refresh, setRefresh] = useState(0);
  useEffect(() => { dialog.current?.showModal(); }, []);
  useEffect(() => {
    let active = true;
    setSources([]); setLoading(true); setError('');
    void request<CaptureSource[]>('capture_sources', { kind }).then(data => { if (active) setSources(data); })
      .catch(error => { if (active) setError(String(error)); })
      .finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [kind, refresh]);
  return <dialog ref={dialog} className="confirm-dialog source-picker" aria-labelledby="source-title" onCancel={e => { e.preventDefault(); close(); }}>
    <div className="source-heading"><h2 id="source-title">녹화 화면 선택</h2><button aria-label="닫기" onClick={close}>×</button></div>
    <div className="source-toolbar"><div className="timeline-tabs" role="tablist" aria-label="녹화 대상 종류">{(['monitor', 'window'] as const).map((tab, index) => <button key={tab} id={'source-tab-' + tab} role="tab" aria-selected={kind === tab} aria-controls="source-panel" tabIndex={kind === tab ? 0 : -1} onClick={() => setKind(tab)} onKeyDown={e => { if (['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) { e.preventDefault(); const next = e.key === 'Home' ? 'monitor' : e.key === 'End' ? 'window' : index === 0 ? 'window' : 'monitor'; setKind(next); document.getElementById('source-tab-' + next)?.focus(); } }}>{tab === 'monitor' ? '전체화면' : '특정 창'}</button>)}</div><button disabled={loading} onClick={() => setRefresh(value => value + 1)}>↻ 새로고침</button></div>
    <div id="source-panel" role="tabpanel" aria-labelledby={'source-tab-' + kind} aria-busy={loading}>
      {loading ? <p role="status">화면을 불러오고 있습니다…</p> : error ? <p role="alert">{error}</p> : !sources.length ? <p>선택할 수 있는 {kind === 'monitor' ? '화면' : '창'}이 없습니다. 창을 열고 새로고침해 주세요.</p> : <div className="source-grid">{sources.map(source => <button key={source.id} className="source-card" aria-pressed={selected?.kind === source.kind && selected.id === source.id} onClick={() => { choose(source); close(); }} title={source.name}><span className="source-preview">{source.thumbnail ? <img src={source.thumbnail} alt=""/> : <span>미리보기 없음</span>}</span><span className="source-name">{source.name}</span></button>)}</div>}
    </div><div className="dialog-actions"><button onClick={close}>취소</button></div>
  </dialog>;
}
