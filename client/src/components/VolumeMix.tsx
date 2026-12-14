import { useEffect, useRef, useState } from "react";
import { Icon, Toggle } from "./common";
import { mixLevel, setMixLevel, setScreensMuted, useVoice, type Mix } from "../voice";

// The overall volumes, just for you (remembered on this device): all voices, and all stream
// sound (shared screens, Watch Parties). They sit on top of each person's own volume and mute.
// They live in the room, the call screen and the lobby, not in the voice bar (Bran, Dec 14).

const LABEL: Record<Mix, string> = { voices: "Voices", streams: "Stream sound" };

/** screens: also the room's "Mute all screens" switch (it used to be its own round button). */
export function MixSliders({ kinds, screens }: { kinds: Mix[]; screens?: boolean }) {
  const [, redraw] = useState(0);
  const screensOff = useVoice((s) => s.screensMuted);
  return (
    <div className="voice-mix">
      {kinds.map((k) => {
        const lvl = mixLevel(k);
        return (
          <div key={k} className="voice-mix-row">
            <span className="voice-mix-name">{LABEL[k]}</span>
            <input
              type="range"
              min={0}
              max={1}
              step={0.05}
              value={lvl}
              aria-label={LABEL[k] + " volume"}
              onChange={(e) => {
                setMixLevel(k, Number(e.target.value));
                redraw((n) => n + 1);
              }}
            />
            <span className="voice-mix-pct muted">{Math.round(lvl * 100)}%</span>
          </div>
        );
      })}
      {screens && (
        <div className="voice-mix-row">
          <span className="grow">Mute all screens</span>
          <Toggle on={screensOff} onChange={setScreensMuted} />
        </div>
      )}
      <div className="voice-mix-note muted small">Each person's own volume and mute still count: right-click (or hold) them.</div>
    </div>
  );
}

/** A Volume button that opens the sliders in a small card next to it.
 *  look: "call" = the round buttons under a voice room, "small" = a header icon (lobby). */
export function VolumeMixButton({ kinds, look, screens }: { kinds: Mix[]; look: "call" | "small"; screens?: boolean }) {
  const [open, setOpen] = useState(false);
  const screensOff = useVoice((s) => !!screens && s.screensMuted);
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const close = (e: PointerEvent) => !box.current?.contains(e.target as Node) && setOpen(false);
    document.addEventListener("pointerdown", close);
    return () => document.removeEventListener("pointerdown", close);
  }, [open]);
  return (
    <div className={"mix-pop-wrap " + look} ref={box}>
      <button
        className={look === "call" ? "call-btn" + (open ? " on" : screensOff ? " off" : "") : "icon-btn small" + (open ? " on" : "")}
        title={screensOff ? "All screens are muted: open Volume to hear them again" : "Volume: voices and stream sound, just for you"}
        aria-label="Volume"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <Icon name="speaker" size={look === "call" ? 22 : 15} />
      </button>
      {open && (
        <div className="mix-pop" role="dialog" aria-label="Volume">
          <div className="mix-pop-title">Volume for you</div>
          <MixSliders kinds={kinds} screens={screens} />
        </div>
      )}
    </div>
  );
}
