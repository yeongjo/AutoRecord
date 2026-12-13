import { useRef, useState } from 'react';
import { request, timecode, type Recording } from './api';
import { scoreHeight, scoreTicks } from './scoreScale';

export function LiveMonitor({ capture, report }: { capture: Recording; report: (error: string) => void }) {
  const [threshold, setThreshold] = useState(capture.threshold ?? .12);
  const [hover, setHover] = useState<number | null>(null);
  const [hits, setHits] = useState(capture.hits ?? 1);
  const [rate, setRate] = useState(capture.checks_per_second ?? 24);
  const settings = useRef({ threshold: capture.threshold ?? .12, hits: capture.hits ?? 1, checks_per_second: capture.checks_per_second ?? 24 });
  const pending = useRef<typeof settings.current | null>(null);
  const sending = useRef(false);
  const change = async (value: Partial<typeof settings.current>) => {
    settings.current = { ...settings.current, ...value };
    setThreshold(settings.current.threshold);
    setHits(settings.current.hits);
    setRate(settings.current.checks_per_second);
    pending.current = settings.current;
    if (sending.current) return;
    sending.current = true;
    try {
      while (pending.current !== null) {
        const next = pending.current;
        pending.current = null;
        await request('record_threshold', next);
      }
    } catch (error) { pending.current = null; report(String(error)); }
    finally { sending.current = false; }
  };
  const start = Math.max(0, capture.seconds - 60);
  const visibleSamples = (capture.live_samples ?? []).filter(sample => ['audio_1', 'audio_2'].includes(sample.source) && sample.seconds >= start && sample.seconds <= start + 60);
  const maximum = visibleSamples.reduce((max, sample) => Math.max(max, sample.laughter_score), 0) || 1;
  const ticks = scoreTicks(maximum);
  return <section className="live-monitor" aria-label="실시간 소리 분석">
    {capture.audio_only ? <p role="status">소리만 녹음 중 · 시스템 소리와 선택한 마이크를 저장합니다.</p> : <div className="capture-preview">
      <div className="capture-preview-image">{capture.preview ? <img src={capture.preview} alt="현재 녹화기에 전달된 화면"/> : <p role="status">녹화 화면을 불러오고 있습니다…</p>}</div>
    </div>}
    <label>웃음 감지 기준 <output>{(threshold * 100).toFixed(0)}점</output>
      <input aria-label="실시간 웃음 감지 기준" type="range" min=".01" max="1" step=".01" value={threshold} onChange={e => void change({ threshold: Number(e.target.value) })}/>
    </label>
    <label>연속 감지 횟수 <select aria-label="연속 웃음 감지 횟수" value={hits} onChange={e => void change({ hits: Number(e.target.value) })}>{Array.from({ length: 10 }, (_, i) => <option key={i + 1} value={i + 1}>{i + 1}회</option>)}</select></label>
    <label>초당 검사 횟수 <select aria-label="초당 웃음 검사 횟수" value={rate} onChange={e => void change({ checks_per_second: Number(e.target.value) })}>{[1, 2, 3, 4, 6, 8, 12, 24].map(value => <option key={value} value={value}>초당 {value}회</option>)}</select></label>
    
    <svg onMouseMove={e => {
      const point = e.currentTarget.createSVGPoint();
      point.x = e.clientX;
      point.y = e.clientY;
      const matrix = e.currentTarget.getScreenCTM();
      if (matrix) setHover(Math.max(30, Math.min(600, point.matrixTransform(matrix.inverse()).x)));
    }} onMouseLeave={() => setHover(null)} viewBox="0 0 600 110" role="img" aria-label={`웃음 점수 시간 그래프, 감지 기준 ${Math.round(threshold * 100)}점`}>
      {ticks.map(score => <g key={score}><line x1="30" x2="600" y1={100 - scoreHeight(score / 100, maximum) * 90} y2={100 - scoreHeight(score / 100, maximum) * 90} className="score-grid"/><text x="0" y={104 - scoreHeight(score / 100, maximum) * 90}>{Number(score.toPrecision(4))}</text></g>)}
      {threshold <= maximum && <line x1="30" x2="600" y1={100 - scoreHeight(threshold, maximum) * 90} y2={100 - scoreHeight(threshold, maximum) * 90} className="score-threshold"/>}
      {['audio_1', 'audio_2'].map((source, index) => <polyline key={source} fill="none" stroke={index ? '#70a9c4' : '#d4d4d4'} strokeWidth="2" points={visibleSamples.filter(sample => sample.source === source).map(sample => `${30 + (sample.seconds - start) / 60 * 570},${100 - scoreHeight(sample.laughter_score, maximum) * 90}`).join(' ')}/>)}
      {hover !== null && <g pointerEvents="none">
        <line x1={hover} x2={hover} y1="0" y2="100" stroke="#dddddd" strokeDasharray="3 3"/>
        <rect x={Math.min(hover, 380)} y="0" width="220" height="54" rx="4" fill="#202020"/>
        <text x={Math.min(hover, 380) + 8} y="14" fill="#dddddd">{timecode(start + (hover - 30) / 570 * 60)}</text>
        {['audio_1', 'audio_2'].map((source, index) => {
          const seconds = start + (hover - 30) / 570 * 60;
          const sample = visibleSamples.filter(sample => sample.source === source).reduce<(NonNullable<Recording['live_samples']>)[number] | null>((best, sample) => !best || Math.abs(sample.seconds - seconds) < Math.abs(best.seconds - seconds) ? sample : best, null);
          return <text key={source} x={Math.min(hover, 380) + 8} y={30 + index * 16} fill={index ? '#70a9c4' : '#d4d4d4'}>{index ? '마이크' : '시스템 소리'}: {sample && Math.abs(sample.seconds - seconds) <= 1 ? (sample.laughter_score * 100).toFixed(1) : '—'}점</text>;
        })}
      </g>}
    </svg>
    <div className="live-times"><span>{timecode(start).slice(0, 8)}</span><span>{timecode(start + 60).slice(0, 8)}</span></div>
    <div className="live-levels">{['audio_1', 'audio_2'].map((source, index) => {
      const samples = (capture.live_samples ?? []).filter(sample => sample.source === source);
      const sample = samples.at(-1);
      if (!sample) return null;
      const fresh = capture.seconds - sample.seconds < 4;
      const recent = samples.filter(sample => sample.seconds >= capture.seconds - 10 && sample.seconds <= capture.seconds);
      const peak = recent.length ? Math.max(...recent.map(sample => sample.laughter_score)) : null;
      const db = fresh ? sample.rms_dbfs : -120;
      return <label key={source} title="최근 10초 최고 웃음 점수" style={{ color: index ? '#70a9c4' : '#d4d4d4' }}>{index ? '마이크' : '시스템 소리'} · 웃음 {peak !== null ? (peak * 100).toFixed(1) : '—'}점
        <div className="volume-track"><meter aria-label={index ? '마이크 볼륨' : '시스템 소리 볼륨'} min="-60" max="0" value={Math.max(-60, db)} low={-18} high={-6} optimum={-24}/><div className="volume-scale" aria-hidden="true"><span>-60</span><span>-36</span><span>-18</span><span>-6</span><span>0 dB</span></div></div><output>{fresh ? `${db.toFixed(1)} dBFS` : '신호 대기'}</output>
      </label>;
    })}</div>
    {!capture.live_samples?.length && <p role="status">소리 분석을 준비하고 있습니다…</p>}
    {capture.live_error && <p role="alert">{capture.live_error}</p>}
  </section>;
}
