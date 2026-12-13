import { useEffect, useRef, useState } from 'react';
import { request, requestWaveform, type ProjectState, type WaveformData } from './api';
import { Waveform } from './Waveform';
import { createThumbnails, type Thumbnails } from './thumbnails';

export function RecordingThumbnail({ id, large = false }: { id: string; large?: boolean }) {
  const element = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  const [image, setImage] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [waveform, setWaveform] = useState<WaveformData | null>(null);
  useEffect(() => {
    const observer = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) { setVisible(true); observer.disconnect(); }
    });
    if (element.current) observer.observe(element.current);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    if (!visible) return;
    let active = true;
    let source: Thumbnails | undefined;
    let timer: ReturnType<typeof setTimeout>;
    const load = async () => {
      try {
        const state = await request<ProjectState>('project', { id });
        if (!active) return;
        if (state.project?.audio_only) {
          const data = await requestWaveform(id, () => active);
          if (active) setWaveform(data);
          return;
        }
        if (!state.preview_ready) {
          if (!state.busy) throw new Error(state.message);
          timer = setTimeout(load, 1500);
          return;
        }
        source = createThumbnails(state.video_url, large ? 640 : 160, large ? .9 : .65);
        try {
          const frame = await source.frame(Math.min(1, state.project.duration / 2), () => active);
          if (active) setImage(frame);
        } finally { source.close(); source = undefined; }
      } catch { if (active) setFailed(true); }
    };
    void load();
    return () => { active = false; clearTimeout(timer); source?.close(); };
  }, [id, visible, large]);
  return <span ref={element} className="recording-thumbnail" aria-hidden="true" title={failed ? '썸네일을 불러오지 못했습니다' : undefined}>
    {waveform ? <Waveform data={waveform}/> : image ? <img src={image} alt=""/> : failed ? '!' : '…'}
  </span>;
}
