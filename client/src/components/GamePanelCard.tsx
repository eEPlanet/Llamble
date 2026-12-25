// The Llamble panel over a game: the same card in the Llamble window (over a web game, which is
// part of the page) and in the see-through overlay window (over a game's own Windows window,
// like Steam's overlay: the Llamble key opens it right over the running game).
import { useEffect, useRef } from "react";
import { Icon } from "./common";

export type GamePanelAction = "back" | "llamble" | "lobby" | "leavefull" | "mute" | "deafen" | "close";

export function GamePanelCard(p: {
  name: string;
  muted: boolean;
  deafened: boolean;
  keyLabel: string;
  leaveFull: boolean;
  act: (a: GamePanelAction) => void;
}) {
  const first = useRef<HTMLButtonElement>(null);
  useEffect(() => first.current?.focus(), []);
  return (
    <div className="game-panel-back" onMouseDown={(e) => e.target === e.currentTarget && p.act("back")}>
      <div className="game-panel" role="dialog" aria-label="Llamble">
        <div className="game-panel-head">
          <Icon name="gamepad" size={20} />
          <div className="grow">
            <div className="bold">{p.name}</div>
            <div className="muted small">The game keeps running while this is open.</div>
          </div>
        </div>
        <button ref={first} className="btn primary game-panel-btn" onClick={() => p.act("back")}>
          Back to the game
        </button>
        <button className="btn secondary game-panel-btn" onClick={() => p.act("llamble")}>
          <Icon name="home" size={18} /> Go to Llamble
        </button>
        <button className="btn secondary game-panel-btn" onClick={() => p.act("lobby")}>
          <Icon name="users" size={18} /> Lobby
        </button>
        {p.leaveFull && (
          <button className="btn secondary game-panel-btn" onClick={() => p.act("leavefull")}>
            <Icon name="screen" size={18} /> Leave full screen
          </button>
        )}
        <div className="game-panel-row">
          <button className={"btn game-panel-btn " + (p.muted ? "red" : "secondary")} onClick={() => p.act("mute")} aria-pressed={!!p.muted}>
            <Icon name={p.muted ? "micOff" : "mic"} size={18} /> {p.muted ? "Unmute" : "Mute"}
          </button>
          <button className={"btn game-panel-btn " + (p.deafened ? "red" : "secondary")} onClick={() => p.act("deafen")} aria-pressed={!!p.deafened}>
            <Icon name={p.deafened ? "headsetOff" : "headset"} size={18} /> {p.deafened ? "Undeafen" : "Deafen"}
          </button>
        </div>
        <button className="btn link game-panel-close" onClick={() => p.act("close")}>
          Close the game
        </button>
        <div className="muted small game-panel-foot">{p.keyLabel ? `${p.keyLabel} opens and closes this, in the window or full screen. Esc closes it.` : "Esc closes this."}</div>
      </div>
    </div>
  );
}
