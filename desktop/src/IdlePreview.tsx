import { useEffect, useState } from 'react';
import { request } from './api';
import type { CaptureSource } from './SourcePicker';

export function IdlePreview({ source }: { source: CaptureSource }) {
  const [preview, setPreview] = useState(source.thumbnail ?? '');
  const [error, setError] = useState('');
  useEffect(() => {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      if (!document.hidden) {
        try {
          const result = await request<{ preview: string }>('capture_preview', { kind: source.kind, id: source.id });
          if (!stopped) { setPreview(result.preview); setError(''); }
        } catch {
          if (!stopped) { setPreview(''); setError('선택한 화면을 불러오지 못했습니다. 창이 열려 있는지 확인해 주세요.'); }
        }
      }
      if (!stopped) timer = setTimeout(poll, document.hidden || !document.hasFocus() ? 10000 : 2000);
    };
    void poll();
    return () => { stopped = true; clearTimeout(timer); };
  }, [source.kind, source.id]);
  return <div className="capture-preview"><div className="capture-preview-image">{preview ? <img src={preview} alt="선택한 녹화 화면"/> : <p role="status">{error || '화면을 불러오고 있습니다…'}</p>}</div></div>;
}
