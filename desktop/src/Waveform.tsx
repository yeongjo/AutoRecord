import type { WaveformData } from './api';

export function Waveform({ data, start = 0, end = data?.duration ?? 0 }: { data: WaveformData | null; start?: number; end?: number }) {
  if (!data) return <span className="waveform-loading" role="status">파형 준비 중…</span>;
  const first = Math.max(0, Math.floor(start / data.step));
  const last = Math.min(data.peaks.length, Math.ceil(end / data.step));
  const stride = Math.max(1, Math.ceil((last - first) / 1000));
  const lines = [];
  for (let index = first; index < last; index += stride) {
    const peak = Math.max(...data.peaks.slice(index, Math.min(last, index + stride)));
    const x = (index * data.step - start) / Math.max(end - start, data.step) * 1000;
    lines.push(`M${x.toFixed(2)},${50 - peak * 48}V${50 + peak * 48}`);
  }
  return <svg className="audio-waveform" viewBox="0 0 1000 100" preserveAspectRatio="none" role="img" aria-label="오디오 파형"><path d={lines.join(' ')} fill="none" stroke="currentColor" strokeWidth="1.5"/><path d="M0 50H1000" stroke="currentColor" opacity=".3"/></svg>;
}
