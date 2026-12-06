// Entry for the Windows app's transparent overlay window (index.html#overlay).
import { useEffect, useState } from "react";
import { ScreenOverlay } from "./components/Overlay";
import { AlarmCard, type AlarmView } from "./components/Alarms";
import { useOverlayPrefs, type OverlaySnapshot } from "./overlay";

type AlarmPayload = AlarmView & { kind: "alarm"; only?: boolean };

export function OverlayApp() {
  const [snap, setSnap] = useState<OverlaySnapshot | null>(null);
  const [edit, setEdit] = useState(false);
  const [alarm, setAlarm] = useState<AlarmPayload | null>(null);
  const [ask, setAsk] = useState<{ id: string; text: string; yes: string; no: string; only?: boolean } | null>(null);
  // hidden with the hide key; a short note when that happens
  const [hidden, setHidden] = useState(false);
  const [note, setNote] = useState("");
  const hideAlarmsToo = useOverlayPrefs((p) => p.hideAlarmsToo);
  useEffect(() => {
    document.body.classList.add("overlay-window");
    const n = window.llambleNative!.overlay!;
    const a = n.onSnapshot(setSnap);
    const b = n.onEdit(setEdit);
    const c = n.onAlarm?.((p: AlarmPayload | null) => {
      setAlarm(p);
      if (!p) n.interactive?.(false);
    });
    const d = n.onAsk?.((p) => {
      setAsk(p);
      if (!p) n.interactive?.(false);
    });
    const e = n.onState?.((st) => setHidden(!!st.hidden));
    let noteTimer: ReturnType<typeof setTimeout> | undefined;
    const f = n.onNote?.((t) => {
      setNote(t);
      clearTimeout(noteTimer);
      if (t) noteTimer = setTimeout(() => setNote(""), 2500);
    });
    const key = (e: KeyboardEvent) => e.key === "Escape" && n.edit(false);
    window.addEventListener("keydown", key);
    return () => {
      a();
      b();
      c?.();
      d?.();
      e?.();
      f?.();
      clearTimeout(noteTimer);
      window.removeEventListener("keydown", key);
    };
  }, []);
  const n = window.llambleNative!.overlay!;
  const act = (action: "snooze" | "dismiss", minutes?: number) => {
    if (!alarm) return;
    n.alarmAction?.({ id: alarm.alarm.id, action, minutes });
    n.interactive?.(false);
  };
  const quiet = hidden && hideAlarmsToo && !edit;
  return (
    <>
      {!((alarm?.only || ask?.only || hidden) && !edit) && <ScreenOverlay snap={snap} edit={edit} onDone={() => n.edit(false)} />}
      {note && (
        <div className="ov-note" role="status">
          {note}
        </div>
      )}
      {ask && !quiet && (
        <div className="ask-ov-wrap" onMouseEnter={() => n.interactive?.(true)} onMouseLeave={() => n.interactive?.(false)}>
          <div className="ask-ov" role="alertdialog" aria-label={ask.text}>
            <div className="ask-ov-text">{ask.text}</div>
            <div className="ask-ov-btns">
              <button className="btn secondary" onClick={() => (n.askAnswer?.({ id: ask.id, yes: false }), n.interactive?.(false))}>
                {ask.no}
              </button>
              <button className="btn" onClick={() => (n.askAnswer?.({ id: ask.id, yes: true }), n.interactive?.(false))}>
                {ask.yes}
              </button>
            </div>
          </div>
        </div>
      )}
      {alarm && !quiet && (
        <div className="al-ov-wrap" onMouseEnter={() => n.interactive?.(true)} onMouseLeave={() => n.interactive?.(false)}>
          <AlarmCard r={alarm} onSnooze={(m) => act("snooze", m)} onDismiss={() => act("dismiss")} />
        </div>
      )}
    </>
  );
}
