import { useEffect, useRef, useState } from 'react';
import { request, timecode } from './api';
import { openMicrophone, type Microphone } from './microphone';

type Result = { text: string; matched: string[]; seconds: number; duration: number | null; done: boolean };

export function KeywordTest({ keywords, locked, detected, addKeyword }: { keywords: string[]; locked: boolean; detected: (words: string[]) => void; addKeyword: (word: string) => void }) {
  const [active, setActive] = useState(false);
  const [message, setMessage] = useState('');
  const [text, setText] = useState('');
  const [error, setError] = useState('');
  const [level, setLevel] = useState(-60);
  const [testingMicrophone, setTestingMicrophone] = useState(false);
  const [recent, setRecent] = useState<string[]>([]);
  const suggestions = recent.filter(word => !keywords.includes(word));
  const run = useRef(0);
  const mic = useRef<Microphone | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const meterTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const words = useRef(keywords);
  const report = useRef(detected);
  words.current = keywords; report.current = detected;
  const stop = () => {
    run.current++; clearTimeout(timer.current); clearTimeout(meterTimer.current); mic.current?.close(); mic.current = null;
    setLevel(-60); setTestingMicrophone(false);
  };
  useEffect(() => () => stop(), []);
  useEffect(() => { if (locked) { stop(); setActive(false); } }, [locked]);
  const start = async (video: boolean) => {
    stop(); const session = run.current;
    setActive(true); setError(''); setText(''); report.current([]);
    setMessage(video ? '영상 선택 중…' : '마이크 연결 중…');
    let path: string | undefined;
    let seconds = 0;
    const failed = (error: unknown) => {
      if (session !== run.current) return;
      stop(); setActive(false); setMessage(''); setError(String(error));
    };
    try {
      if (video) {
        const file = await request<{ path: string }>('pick');
        if (session !== run.current) return;
        if (!file.path) { stop(); setActive(false); setMessage(''); return; }
        path = file.path; setMessage(`분석 중 · ${path.split(/[\\/]/).at(-1)}`);
      } else {
        const microphone = await openMicrophone();
        if (session !== run.current) { microphone.close(); return; }
        mic.current = microphone; setTestingMicrophone(true); setMessage('마이크에 키워드를 말해 보세요. 입력을 모으는 중…');
      }
      const check = async () => {
        if (session !== run.current) return;
        const started = performance.now();
        try {
          const audio = mic.current?.read();
          if (!path && !audio?.samples.length) { timer.current = setTimeout(() => void check(), 500); return; }
          if (!path) setMessage('말을 인식하는 중…');
          const result = await request<Result>('keyword_preview', { keywords: words.current, ...(path ? { path, seconds } : audio) });
          if (session !== run.current) return;
          setText(result.text || '인식된 말이 없습니다.'); report.current(result.matched);
          if (!path && result.text) {
            const tokens = (result.text.match(/[\p{L}\p{N}]+/gu) ?? []).filter(word => word.length <= 40);
            setRecent(previous => [...new Set([...tokens.reverse(), ...previous])].slice(0, 30));
          }
          if (!path) setMessage(result.matched.length ? `키워드 감지 · ${result.matched.join(', ')}` : result.text ? '말은 인식됐지만 등록된 키워드와 일치하지 않습니다.' : '인식된 말이 없습니다. 입력 볼륨과 Windows 기본 마이크를 확인하세요.');
          if (path) {
            setMessage(`${result.done ? '분석 완료' : '분석 중'} · ${timecode(result.seconds).slice(0, 8)} / ${timecode(result.duration ?? 0).slice(0, 8)}`);
            if (result.done) { stop(); setActive(false); return; }
            seconds += 3;
          }
          timer.current = setTimeout(() => void check(), path ? 1000 : Math.max(0, 2000 - (performance.now() - started)));
        } catch (error) { failed(error); }
      };
      timer.current = setTimeout(() => void check(), video ? 0 : 2000);
      if (!video) {
        const meter = () => {
          if (session !== run.current) return;
          setLevel(mic.current?.level() ?? -60);
          meterTimer.current = setTimeout(meter, 100);
        };
        meter();
      }
    } catch (error) { failed(error); }
  };
  return <section className="keyword-test" aria-label="키워드 인식 테스트">
    <h3>인식 테스트</h3>
    <div className="keyword-test-actions"><button disabled={locked || active} onClick={() => void start(false)}>마이크로 테스트</button><button disabled={locked || active} onClick={() => void start(true)}>영상·음성 파일 선택</button>{active && <button onClick={() => { stop(); setActive(false); setMessage('테스트를 중지했습니다.'); }}>테스트 중지</button>}</div>
    {message && <p role="status">{message}</p>}
    {testingMicrophone && <div className="microphone-test-meter"><label htmlFor="microphone-test-level">마이크 입력</label><meter id="microphone-test-level" aria-label="마이크 입력 볼륨" min={-60} max={0} low={-45} high={-6} optimum={-18} value={level}/><output>{level <= -60 ? '입력 없음' : `${Math.round(level)} dBFS`}</output></div>}
    {text && <div className="keyword-transcript" aria-label="인식된 문장" aria-live="polite">{text}</div>}
    {suggestions.length > 0 && <ul className="keyword-list recent-keywords" aria-label="최근 마이크 인식 단어">{suggestions.map(word => <li key={word}><span>{word}</span><button type="button" aria-label={`${word} 키워드 추가`} title="키워드에 추가" disabled={locked || keywords.length >= 100} onClick={() => addKeyword(word)}>+</button></li>)}</ul>}
    {error && <p role="alert">{error}</p>}
  </section>;
}
