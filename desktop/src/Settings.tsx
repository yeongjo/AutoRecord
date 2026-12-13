import { useEffect, useRef, useState } from 'react';
import { KeywordTest } from './KeywordTest';
import { request, type ShareConfig } from './api';

export type BookmarkSettings = { hotkey: string; enabled: boolean; keywords: string[]; audio_capture_mode?: 'system' | 'device' | 'device_compensated'; audio_outputs?: string[]; microphone?: boolean; microphone_mono?: boolean; auto_laughter?: boolean; auto_export?: boolean };
type AudioDevice = { id: string; name: string; default: boolean; communications: boolean };

export function Settings({ value, save, close, locked, initialSection = null }: { value: BookmarkSettings; save: (value: BookmarkSettings) => void; close: () => void; locked: boolean; initialSection?: 'discord' | 'youtube' | null }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [draft, setDraft] = useState(value);
  const [word, setWord] = useState('');
  const [confirmClose, setConfirmClose] = useState(false);
  const [error, setError] = useState('');
  const [devices, setDevices] = useState<AudioDevice[]>([]);
  const [deviceError, setDeviceError] = useState('');
  useEffect(() => { let active = true; void request<AudioDevice[]>('audio_devices').then(value => { if (active) setDevices(value); }).catch(error => { if (active) setDeviceError(String(error)); }); return () => { active = false; }; }, []);
  const outputs = draft.audio_outputs ?? devices.filter(d => d.default || d.communications).map(d => d.id);
  const captureMode = draft.audio_capture_mode ?? 'system';
  const deviceCapture = captureMode !== 'system';
  const [hits, setHits] = useState({ words: [] as string[], sequence: 0 });
  const [share, setShare] = useState<ShareConfig | null>(null);
  const [webhookInput, setWebhookInput] = useState('');
  const [discordAlias, setDiscordAlias] = useState('');
  const [discordMaxMb, setDiscordMaxMb] = useState<10 | 25 | 50>(10);
  const [clientId, setClientId] = useState('');
  const [clientSecret, setClientSecret] = useState('');
  const [shareStatus, setShareStatus] = useState('');
  const [shareError, setShareError] = useState('');
  const [authBusy, setAuthBusy] = useState(false);
  const discordRef = useRef<HTMLFieldSetElement>(null);
  const youtubeRef = useRef<HTMLFieldSetElement>(null);
  useEffect(() => {
    let active = true;
    void request<ShareConfig>('share_config').then(data => {
      if (!active || !data?.discord) return;
      setShare(data);
      setDiscordAlias(data.discord.alias);
      setDiscordMaxMb(data.discord.max_mb);
    }).catch(() => {});
    return () => { active = false; };
  }, []);
  useEffect(() => {
    if (initialSection === 'discord') discordRef.current?.scrollIntoView?.();
    if (initialSection === 'youtube') youtubeRef.current?.scrollIntoView?.();
  }, [initialSection]);
  useEffect(() => {
    if (!authBusy) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try {
        const res = await request<{ busy: boolean; connected: boolean; message: string; error: string; config?: ShareConfig }>('youtube_auth_status');
        if (!active) return;
        if (res.config) setShare(res.config);
        if (res.error) { setAuthBusy(false); setShareError(res.error); setShareStatus(''); return; }
        if (!res.busy) { setAuthBusy(false); setShareStatus(res.connected ? 'Google 계정이 연결됐습니다.' : res.message); return; }
        if (res.message) setShareStatus(res.message);
      } catch (e) {
        if (active) { setAuthBusy(false); setShareError(String(e)); }
        return;
      }
      if (active) timer = setTimeout(poll, 500);
    };
    timer = setTimeout(poll, 500);
    return () => { active = false; clearTimeout(timer); };
  }, [authBusy]);
  useEffect(() => () => { if (authBusy) void request('youtube_auth_cancel').catch(() => {}); }, [authBusy]);
  useEffect(() => { dialog.current?.showModal(); }, []);
  const parts = draft.hotkey.split('+');
  const key = parts.at(-1)!;
  const modifier = (name: string, checked: boolean) => setDraft({ ...draft, hotkey: [...['Ctrl', 'Alt', 'Shift'].filter(part => part === name ? checked : parts.includes(part)), key].join('+') });
  const add = (candidate = word) => {
    const keyword = candidate.trim();
    if (!keyword || keyword.length > 40 || !/[\p{L}\p{N}]/u.test(keyword)) { setError('키워드를 1~40자의 글자나 숫자로 입력하세요.'); return; }
    if (draft.keywords.includes(keyword)) { setError('이미 등록된 키워드입니다.'); return; }
    if (draft.keywords.length >= 100) { setError('키워드는 최대 100개까지 등록할 수 있습니다.'); return; }
    setDraft({ ...draft, keywords: [...draft.keywords, keyword] }); setWord(''); setError('');
  };
  const cannotSave = locked || (deviceCapture && draft.audio_outputs !== undefined && (outputs.length === 0 || outputs.length > 16));
  const requestClose = () => {
    if (JSON.stringify(draft) !== JSON.stringify(value)) setConfirmClose(true);
    else close();
  };
  return <dialog ref={dialog} className="confirm-dialog bookmark-settings" aria-labelledby="settings-title" onCancel={e => { e.preventDefault(); if (confirmClose) setConfirmClose(false); else requestClose(); }}>
    <header className="settings-header"><h2 id="settings-title">설정</h2><button type="button" aria-label="설정 닫기" onClick={requestClose}>×</button></header>
    {confirmClose ? <div className="settings-body">
      <h3>변경한 설정을 저장할까요?</h3>
      <p>저장하지 않고 닫으면 추가한 키워드와 설정 변경이 사라집니다.</p>
      {cannotSave && <p role="alert">{locked ? '녹화·저장 중에는 설정을 저장할 수 없습니다.' : '오디오 출력을 1~16개 선택한 뒤 저장하세요.'}</p>}
      <div className="dialog-actions"><button onClick={() => setConfirmClose(false)}>계속 편집</button><button onClick={close}>저장하지 않고 닫기</button><button autoFocus className="primary" disabled={cannotSave} onClick={() => save(draft)}>저장</button></div>
    </div> : <div className="settings-body">
    {locked && <p role="status">녹화·저장 중에는 설정을 변경할 수 없습니다.</p>}
    <fieldset disabled={locked}><legend>녹음 및 자동 저장</legend>
      <label className="audio-device-option"><input type="checkbox" checked={draft.microphone ?? true} onChange={e => setDraft({ ...draft, microphone: e.target.checked })}/> 마이크 녹음</label>
      <label className="audio-device-option"><input type="checkbox" checked={draft.microphone_mono ?? true} disabled={draft.microphone === false} onChange={e => setDraft({ ...draft, microphone_mono: e.target.checked })}/> 마이크 모노</label>
      <label className="audio-device-option"><input type="checkbox" checked={draft.auto_laughter ?? true} onChange={e => setDraft({ ...draft, auto_laughter: e.target.checked })}/> 웃음 감지 시 자동 저장</label>
      <label className="audio-device-option"><input type="checkbox" aria-label="중지 시 자동 내보내기" checked={draft.auto_export ?? true} onChange={e => setDraft({ ...draft, auto_export: e.target.checked })}/> 중지 시 자동 내보내기</label>
      <p>자동 저장·내보내기는 간편 녹화에 적용됩니다.</p>
    </fieldset>
    <fieldset disabled={locked}><legend>북마크 단축키</legend>
      <div className="hotkey-options">{['Ctrl', 'Alt', 'Shift'].map(name => <label key={name}><input type="checkbox" checked={parts.includes(name)} onChange={e => modifier(name, e.target.checked)}/>{name}</label>)}
      <select aria-label="북마크 단축키" value={key} onChange={e => setDraft({ ...draft, hotkey: [...parts.slice(0, -1), e.target.value].join('+') })}>{Array.from({ length: 11 }, (_, i) => `F${i + 1}`).map(key => <option key={key}>{key}</option>)}</select></div>
    </fieldset>
    <fieldset disabled={locked}><legend>음성 키워드</legend>
      <label><input type="checkbox" checked={draft.enabled} onChange={e => setDraft({ ...draft, enabled: e.target.checked })}/> 키워드 감지 시 자동 북마크</label>
      <form className="keyword-add" onSubmit={e => { e.preventDefault(); add(); }}><input aria-label="추가할 키워드" placeholder="키워드 입력" maxLength={40} value={word} onChange={e => setWord(e.target.value)}/><button type="submit">추가</button></form>
      <ul className="keyword-list">{draft.keywords.map(keyword => <li key={keyword}><span key={hits.sequence} className={hits.words.includes(keyword) ? 'keyword-hit' : undefined}>{keyword}</span><button aria-label={`${keyword} 삭제`} onClick={() => setDraft({ ...draft, keywords: draft.keywords.filter(word => word !== keyword) })}>×</button></li>)}</ul>
      <KeywordTest keywords={draft.keywords} locked={locked} addKeyword={add} detected={words => setHits(previous => ({ words, sequence: previous.sequence + 1 }))}/>
    </fieldset>
    <fieldset disabled={locked}><legend>시스템 소리 녹음 방식</legend>
      <label htmlFor="audio-capture-mode">녹음 방식</label>
      <select id="audio-capture-mode" aria-describedby="audio-capture-help" value={captureMode} onChange={e => setDraft({ ...draft, audio_capture_mode: e.target.value as BookmarkSettings['audio_capture_mode'] })}>
        <option value="system">전체 시스템 소리 (권장)</option>
        <option value="device">출력 장치별 녹음</option>
        <option value="device_compensated">출력 장치별 + 볼륨 보정 (실험적)</option>
      </select>
      <p id="audio-capture-help">{deviceCapture ? `선택한 출력 장치의 소리를 각각 저장합니다.${captureMode === 'device' ? ' Windows 볼륨에 따라 녹음 음량이 달라질 수 있습니다.' : ' Windows 볼륨의 감쇠값을 역보정합니다.'}` : '모든 출력 장치의 소리를 한 트랙으로 저장합니다. Windows 볼륨을 낮추거나 음소거해도 녹음 음량은 유지됩니다. 앱 자체 볼륨은 반영됩니다. Windows 11 이상에서 사용할 수 있습니다.'} 마이크는 별도 트랙으로 저장합니다.</p>
      {captureMode === 'device_compensated' && <p>0%·음소거로 사라진 소리는 복구할 수 없고 잡음도 커질 수 있습니다. 이미 원음이 잡히는 장치나 볼륨을 바꾸는 순간에는 음량이 과하게 커질 수 있으므로 녹음 음량을 확인하세요. 하드웨어 볼륨 장치에는 보정을 적용하지 않습니다.</p>}
      {deviceCapture && <>
      <label><input type="checkbox" checked={draft.audio_outputs === undefined} onChange={e => setDraft({ ...draft, audio_outputs: e.target.checked ? undefined : outputs })}/> 기본 출력·통신 장치 자동 선택</label>
      {devices.map(device => <label className="audio-device-option" key={device.id}><input type="checkbox" checked={outputs.includes(device.id)} onChange={e => setDraft({ ...draft, audio_outputs: e.target.checked ? [...outputs, device.id] : outputs.filter(id => id !== device.id) })}/>{device.name}{device.default ? ' · 기본 출력' : ''}{device.communications ? ' · 기본 통신' : ''}</label>)}
      {draft.audio_outputs?.filter(id => !devices.some(d => d.id === id)).map(id => <label className="audio-device-option" key={id}><input type="checkbox" checked onChange={() => setDraft({ ...draft, audio_outputs: outputs.filter(value => value !== id) })}/>연결되지 않은 장치 · 다시 선택하세요</label>)}
      {deviceError && <p role="alert">{deviceError}</p>}
      </>}
    </fieldset>
    <fieldset ref={discordRef} disabled={locked}><legend>디스코드 바로 올리기</legend>
      {initialSection === 'discord' && !share?.discord.configured && <p role="status">먼저 디스코드 웹훅 URL을 등록하세요.</p>}
      <label>웹훅 URL <input type="password" aria-label="디스코드 웹훅 URL" placeholder={share?.discord.configured ? '새 웹훅 URL로 바꿀 때만 입력' : 'https://discord.com/api/webhooks/...'} value={webhookInput} onChange={e => setWebhookInput(e.target.value)}/></label>
      {share?.discord.configured && <p className="subtitle">연결됨 · {share.discord.webhook_preview}</p>}
      <label>채널 별칭 (선택) <input type="text" aria-label="디스코드 채널 별칭" placeholder="예: 하이라이트 채널" maxLength={40} value={discordAlias} onChange={e => setDiscordAlias(e.target.value)}/></label>
      <label>최대 용량 제한 <select aria-label="디스코드 최대 용량" value={discordMaxMb} onChange={e => setDiscordMaxMb(Number(e.target.value) as 10 | 25 | 50)}>
        <option value={10}>10 MB (기본)</option>
        <option value={25}>25 MB</option>
        <option value={50}>50 MB</option>
      </select></label>
      <div className="dialog-actions">
        {share?.discord.configured && <button type="button" onClick={() => void request<ShareConfig>('share_save', { discord: { clear_webhook: true } }).then(next => { setShare(next); setWebhookInput(''); setShareError(''); setShareStatus('디스코드 웹훅을 해제했습니다.'); }).catch(e => setShareError(String(e)))}>웹훅 해제</button>}
        <button type="button" onClick={() => void request<ShareConfig>('share_save', { discord: { ...(webhookInput.trim() ? { webhook_url: webhookInput.trim() } : {}), alias: discordAlias, max_mb: discordMaxMb } }).then(next => { setShare(next); setWebhookInput(''); setShareError(''); setShareStatus('디스코드 설정을 저장했습니다.'); }).catch(e => setShareError(String(e)))}>디스코드 설정 저장</button>
      </div>
    </fieldset>
    <fieldset ref={youtubeRef} disabled={locked}><legend>유튜브 바로 올리기 (OAuth)</legend>
      {initialSection === 'youtube' && !share?.youtube.connected && <p role="status">먼저 Google OAuth 클라이언트를 등록하고 로그인하세요.</p>}
      <p className="subtitle">{share?.youtube.connected ? `연결됨 · ${share.youtube.client_id_preview}` : share?.youtube.has_client ? `클라이언트 등록됨 (${share.youtube.client_id_preview}) · 로그인 필요` : 'Google OAuth 클라이언트가 필요합니다.'}</p>
      <div className="dialog-actions">
        <button type="button" onClick={() => void request<ShareConfig & { cancelled?: boolean }>('pick_client_secret').then(next => { if (!next.cancelled) { setShare(next); setShareError(''); setShareStatus('OAuth 클라이언트를 등록했습니다.'); } }).catch(e => setShareError(String(e)))}>client_secret.json 선택</button>
        {share?.youtube.connected
          ? <button type="button" onClick={() => void request<ShareConfig>('share_save', { youtube: { disconnect: true } }).then(next => { setShare(next); setShareError(''); setShareStatus('Google 계정 연결을 해제했습니다.'); }).catch(e => setShareError(String(e)))}>연결 해제</button>
          : <button type="button" disabled={!share?.youtube.has_client || authBusy} onClick={() => { setShareError(''); setShareStatus('브라우저에서 Google 로그인을 진행 중입니다…'); setAuthBusy(true); void request('youtube_auth').catch(e => { setAuthBusy(false); setShareError(String(e)); }); }}>{authBusy ? '로그인 대기 중…' : 'Google 계정 로그인'}</button>}
      </div>
      <details><summary>Client ID · Secret 직접 입력</summary>
        <label>Client ID <input type="text" aria-label="Google Client ID" value={clientId} onChange={e => setClientId(e.target.value)}/></label>
        <label>Client Secret <input type="password" aria-label="Google Client Secret" value={clientSecret} onChange={e => setClientSecret(e.target.value)}/></label>
        <button type="button" disabled={!clientId.trim() || !clientSecret.trim()} onClick={() => void request<ShareConfig>('share_save', { youtube: { client_id: clientId.trim(), client_secret: clientSecret.trim() } }).then(next => { setShare(next); setClientId(''); setClientSecret(''); setShareError(''); setShareStatus('OAuth 클라이언트를 저장했습니다.'); }).catch(e => setShareError(String(e)))}>클라이언트 저장</button>
      </details>
      {shareStatus && <p role="status">{shareStatus}</p>}
      {shareError && <p role="alert">{shareError}</p>}
    </fieldset>
    {error && <p role="alert">{error}</p>}
    {deviceCapture && draft.audio_outputs && (outputs.length === 0 || outputs.length > 16) && <p role="alert">오디오 출력은 1~16개 선택하세요.</p>}
    <div className="dialog-actions"><button onClick={requestClose}>취소</button><button className="primary" disabled={cannotSave} onClick={() => save(draft)}>저장</button></div>
    </div>}
  </dialog>;
}
