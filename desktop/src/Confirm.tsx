import { useEffect, useRef } from 'react';

export function Confirm({ title, children, confirm, cancel }: { title: string; children: React.ReactNode; confirm: () => void; cancel: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => { dialog.current?.showModal(); }, []);
  return <dialog ref={dialog} className="confirm-dialog" aria-labelledby="confirm-title" onCancel={e => { e.preventDefault(); cancel(); }}><h2 id="confirm-title">{title}</h2>{children}<div className="dialog-actions"><button onClick={cancel}>취소</button><button className="primary" onClick={confirm}>확인</button></div></dialog>;
}
