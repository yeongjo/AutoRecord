import { useMemo, useState } from 'react';
import type { Clip, Scores } from './api';
import { timecode } from './api';
import { graphSegments, sourceTime } from './timeline';
import { scoreHeight, scoreTicks } from './scoreScale';

const colors = ['#d4d4d4', '#70a9c4', '#c6ad78', '#999999'];
const sourceLabel = (source: string) => source.replace(/^audio_(\d+)$/, '오디오 $1').replace(/^mic$/, '마이크');
export function ScoreGraph({ scores, clips, view, scale, length, duration, threshold, at, seek }: {
  scores: Scores; clips: Clip[]; view: 'source' | 'clips'; scale: number; length: number;
  duration: number; threshold: number; at: number; seek: (seconds: number) => void;
}) {
  const [hover, setHover] = useState<number | null>(null);
  const segments = useMemo(() => scores.series.map(series => graphSegments(series.points, clips, view)), [scores, clips, view]);
  const maximum = segments.reduce((max, series) => series.reduce((max, segment) => segment.reduce((max, point) => Math.max(max, point[1]), max), max), 0) || 1;
  const ticks = scoreTicks(maximum);
  const paths = useMemo(() => segments.map(series => series.map(segment =>
    segment.map(([seconds, score], index) => `${index ? 'L' : 'M'}${(seconds * scale).toFixed(2)},${(78 - scoreHeight(score, maximum) * 68).toFixed(2)}`).join(' ') + (segment.length === 1 ? 'l.01,0' : '')
  )), [segments, scale, maximum]);
  const source = hover === null ? null : sourceTime(clips, view, hover / scale, duration);
  const values = source === null ? [] : scores.series.map(series => {
    const point = series.points.reduce<[number, number] | null>((best, point) => !best || Math.abs(point[0] - source) < Math.abs(best[0] - source) ? point : best, null);
    return point && Math.abs(point[0] - source) <= Math.max(1, scores.step * 2) ? (point[1] * 100).toFixed(1) : '—';
  });
  const guide = 78 - scoreHeight(Number.isFinite(threshold) ? threshold : .12, maximum) * 68;
  return <div className="score-graph" role="slider" tabIndex={0} aria-label="웃음 점수 그래프에서 재생 위치 선택"
    aria-valuemin={0} aria-valuemax={length} aria-valuenow={Math.max(0, at)} aria-valuetext={timecode(sourceTime(clips, view, Math.max(0, at), duration))}
    onKeyDown={e => { if (['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) { e.preventDefault(); const seconds = e.key === 'Home' ? 0 : e.key === 'End' ? length : Math.max(0, Math.min(length, Math.max(0, at) + (e.key === 'ArrowLeft' ? -.5 : .5))); seek(sourceTime(clips, view, seconds, duration)); } }}
    onMouseMove={e => setHover(e.clientX - e.currentTarget.getBoundingClientRect().left)} onMouseLeave={() => setHover(null)}>
    <svg width={length * scale} height="90" aria-hidden="true">
      {ticks.map(score => <line key={score} x1="0" x2="100%" y1={78 - scoreHeight(score / 100, maximum) * 68} y2={78 - scoreHeight(score / 100, maximum) * 68} className="score-grid"/>)}
      {threshold <= maximum && <line x1="0" x2="100%" y1={guide} y2={guide} className="score-threshold"/>}
      {paths.flatMap((segments, index) => segments.map((path, part) => <path key={`${index}-${part}`} d={path} stroke={colors[index % colors.length]} fill="none" strokeWidth="2" strokeLinecap="round"/>))}
    </svg>
    <span className="score-axis">{ticks.map(value => <span key={value} style={{ top: 78 - scoreHeight(value / 100, maximum) * 68 }}>{Number(value.toPrecision(4))}</span>)}</span>
    {hover !== null && source !== null && <div className="score-tooltip" style={{ left: hover }}><strong>{timecode(source)}</strong>{scores.series.map((series, index) => <span key={series.source} style={{ color: colors[index % colors.length] }}>{sourceLabel(series.source)}: {values[index]}</span>)}</div>}
  </div>;
}

export function ScoreLegend({ scores }: { scores: Scores | null }) {
  return <div className="score-legend"><strong title="최고점에 맞춰 세로축이 자동 조정됩니다">웃음 점수</strong>{scores?.series.map((series, index) => <span key={series.source}><i style={{ background: colors[index % colors.length] }}/>{sourceLabel(series.source)}</span>)}<span className="threshold-key">┄ 웃음 기준선</span></div>;
}
