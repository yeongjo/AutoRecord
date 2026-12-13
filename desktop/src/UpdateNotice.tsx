import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

export function UpdateNotice() {
  const [version, setVersion] = useState<string | null>(null);
  const [installing, setInstalling] = useState(false);
  const [error, setError] = useState('');
  const [downloading, setDownloading] = useState<string | null>(null);
  useEffect(() => {
    let stopped = false;
    const check = () => void invoke<string | null>('prepare_update')
      .then(value => { if (!stopped) { setVersion(value); setDownloading(null); } })
      .catch(() => { if (!stopped) setDownloading(null); });
    const subscription = listen<string>('update-available', event => {
      if (!stopped) setDownloading(event.payload);
    });
    void subscription.then(() => { if (!stopped) check(); }).catch(() => { if (!stopped) check(); });
    const timer = setInterval(check, 60 * 60 * 1000);
    return () => { stopped = true; clearInterval(timer); void subscription.then(unlisten => unlisten()).catch(() => {}); };
  }, []);
  if (!version) return downloading ? <div role="status" className="update-notice">새 버전 {downloading} 다운로드 중…</div> : null;
  return <div role="status" className="update-notice">
    <span>새 버전 {version} 다운로드 완료</span>{' '}
    <button disabled={installing} onClick={() => {
      setInstalling(true); setError('');
      void invoke('install_update').catch(e => { setError(String(e)); setInstalling(false); });
    }}>{installing ? '설치 중…' : '업데이트 후 재시작'}</button>
    {error && <p role="alert">{error}</p>}
  </div>;
}
