import { useEffect, useRef, useState } from 'react';
import type { Thumbnails } from './thumbnails';

export function ClipThumbnails({ source, start, end, width }: { source: Thumbnails | null; start: number; end: number; width: number }) {
  const element = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(false);
  const [frames, setFrames] = useState<string[]>([]);
  const [failed, setFailed] = useState(false);
  const count = Math.max(1, Math.min(12, Math.ceil(width / 130)));
  useEffect(() => {
    const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting));
    if (element.current) observer.observe(element.current);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    let active = true;
    setFrames([]); setFailed(false);
    if (source && visible) void (async () => {
      try {
        const images: string[] = [];
        for (let i = 0; i < count && active; i++) {
          const image = await source.frame(start + (end - start) * (i + .5) / count, () => active);
          if (image && active) { images.push(image); setFrames([...images]); }
        }
      } catch { if (active) setFailed(true); }
    })();
    return () => { active = false; };
  }, [source, visible, start, end, count]);
  return <div ref={element} className="clip-thumbnails" aria-hidden="true">
    {frames.map((image, index) => <img key={index} src={image} alt="" style={{ width: `${100 / count}%` }}/>) }
    {!frames.length && <span>{failed ? '썸네일을 불러오지 못했습니다' : '썸네일 준비 중…'}</span>}
  </div>;
}
