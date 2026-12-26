import { useEffect, useState } from "react";
import { setShowPlaying, showPlaying, useGames } from "../games";
import { refreshDevice, setStartFullscreen, sizeText, startFullscreen, uninstallGame, useGames as useHub } from "../gamehub";
import { hotkeyLabel } from "../overlay";
import { Toggle } from "./common";
import { DeviceSaves } from "./DeviceApps";
import { api } from "../api";

/** Installed games (desktop app): what's kept on this computer, its size, and Uninstall. The
 *  license, achievements and saves stay (saves live where each game keeps them, not here). */
function InstalledGames() {
  const device = useHub((s) => s.device);
  const [sure, setSure] = useState<string | null>(null);
  useEffect(() => {
    refreshDevice();
  }, []);
  if (!window.llambleNative?.nativeGame?.installed) return null;
  const list = Object.values(device ?? {}).sort((a, b) => b.size - a.size);
  const total = list.reduce((t, g) => t + (g.size || 0), 0);
  return (
    <>
      <div className="profile-section">Installed games</div>
      <p className="muted small">
        {list.length ? `${list.length === 1 ? "1 game" : `${list.length} games`} on this computer, ${sizeText(total)} in all. ` : "No games on this computer yet. "}
        Games download from the Llamble Store when you press Download on a game's page. Uninstalling frees the space; your license, achievements and saves stay, and Download gets it back.
      </p>
      {list.map((g) => (
        <div key={g.package} className="perm-row">
          <div>
            <div className="bold">{g.name}</div>
            <div className="muted small">
              Version {g.version} · {sizeText(g.size)}
            </div>
          </div>
          {sure === g.package ? (
            <span className="row gap">
              <button className="btn small danger" onClick={() => uninstallGame(g.package).then(() => setSure(null))}>
                Uninstall
              </button>
              <button className="btn small secondary" onClick={() => setSure(null)}>
                Cancel
              </button>
            </span>
          ) : (
            <button className="btn small" onClick={() => setSure(g.package)} title={`Remove ${sizeText(g.size)} from this computer`}>
              Uninstall
            </button>
          )}
        </div>
      ))}
    </>
  );
}

type Custom = { enabled?: boolean; games: Record<string, string>; ignored: Record<string, boolean> };

/** Settings → Games (Windows app): "Playing X", and fixing what counts as a game. */
export function GamesSettings() {
  const n = window.llambleNative?.games;
  const list = useGames((g) => g.list);
  const [on, setOn] = useState(showPlaying());
  const [custom, setCustom] = useState<Custom>({ games: {}, ignored: {} });
  const [running, setRunning] = useState<{ exe: string; title: string; game: string | null }[] | null>(null);
  const [pick, setPick] = useState("");
  const [name, setName] = useState("");
  const [full, setFull] = useState(startFullscreen());
  const [relay, setRelay] = useState<{ always_relay: boolean; parent_relay: boolean } | null>(null);
  useEffect(() => {
    api("/api/games/hosting").then((r: any) => setRelay(r.me)).catch(() => {});
  }, []);
  // games hosted on a player's PC: straight to the host, or always through the Llamble
  const relayRow = relay && (
    <div className="perm-row">
      <div>
        <div className="bold">Always use the relay</div>
        <div className="muted small">
          Games hosted on someone's PC go through this Llamble instead of connecting straight to the host, so neither of you sees the other's internet address. A little slower.
          {relay.parent_relay && " A parent turned this on for you."}
        </div>
      </div>
      <Toggle
        on={relay.always_relay || relay.parent_relay}
        onChange={(v) => {
          if (relay.parent_relay) return;
          api("/api/games/hosting/me", { method: "PUT", body: JSON.stringify({ always_relay: v }) }).then(() => setRelay({ ...relay, always_relay: v }));
        }}
      />
    </div>
  );
  useEffect(() => {
    n?.custom().then(setCustom);
  }, []);
  // Llamble games with a build for this computer run as programs, in the Llamble window
  const startFull = window.llambleNative?.fullscreen && (
    <div className="perm-row">
      <div>
        <div className="bold">Start games full screen</div>
        <div className="muted small">Off: Llamble's games open in the Llamble window. On: they open full screen. {hotkeyLabel("llamble") ? `${hotkeyLabel("llamble")} brings up Llamble over the game.` : ""}</div>
      </div>
      <Toggle
        on={full}
        onChange={(v) => {
          setStartFullscreen(v);
          setFull(v);
        }}
      />
    </div>
  );
  if (!n)
    return (
      <div>
        <h2>Games</h2>
        {startFull}
        {relayRow}
        <InstalledGames />
        <DeviceSaves />
        <p className="muted">Game detection needs the Windows app.</p>
      </div>
    );

  const openList = async () => setRunning(await n.running());
  const add = async () => {
    if (!pick) return;
    setCustom(await n.mark(pick, name.trim() || running?.find((r) => r.exe === pick)?.title || pick));
    setPick("");
    setName("");
    setRunning(null);
  };

  return (
    <div>
      <h2>Games</h2>
      {startFull}
      {relayRow}
      <InstalledGames />
      <DeviceSaves />
      <p className="muted small">
        Llamble notices games you have open (Steam, Epic, GOG, Xbox, EA, Ubisoft, Riot, Roblox, Minecraft and more). That lets you stream a game in one
        click from a call, and it's picked first when you share your screen or record a show. It checks every 15 seconds and nothing leaves this PC
        unless the setting below is on.
      </p>
      <div className="perm-row">
        <div>
          <div className="bold">Detect games</div>
          <div className="muted small">
            Off: Llamble never looks at what's running. Stream buttons and "Playing" go away; screen sharing works the same.
          </div>
        </div>
        <Toggle
          on={custom.enabled !== false}
          onChange={async (v) => {
            const r = await n.enable?.(v);
            setCustom((c) => ({ ...c, enabled: r ? r.enabled : v }));
          }}
        />
      </div>
      <div className="perm-row" style={custom.enabled === false ? { opacity: 0.5, pointerEvents: "none" } : undefined}>
        <div>
          <div className="bold">Show what I'm playing</div>
          <div className="muted small">People in your servers see "Playing Roblox" under your name. Hidden while you're set to Invisible.</div>
        </div>
        <Toggle
          on={on}
          onChange={(v) => {
            setOn(v);
            setShowPlaying(v);
          }}
        />
      </div>

      <div className="profile-section">Open right now</div>
      {list.length ? (
        list.map((g) => (
          <div key={g.exe} className="perm-row">
            <div>
              <div className="bold">🎮 {g.name}</div>
              <div className="muted small">{g.exe}.exe</div>
            </div>
            <button className="btn small" onClick={async () => setCustom(await n.mark(g.exe, null))} title="Stop treating this as a game">
              Not a game
            </button>
          </div>
        ))
      ) : (
        <p className="muted small">No games open.</p>
      )}

      <div className="profile-section">Add a game Llamble missed</div>
      {running === null ? (
        <button className="btn" onClick={openList}>
          Pick from open windows…
        </button>
      ) : (
        <div className="row gap center-v" style={{ flexWrap: "wrap" }}>
          <select value={pick} onChange={(e) => setPick(e.target.value)} style={{ flex: 2, minWidth: 220 }}>
            <option value="">Choose a window…</option>
            {running
              .filter((r) => !r.game)
              .map((r) => (
                <option key={r.exe} value={r.exe}>
                  {r.title} ({r.exe}.exe)
                </option>
              ))}
          </select>
          <input placeholder="Game name (optional)" value={name} onChange={(e) => setName(e.target.value)} style={{ flex: 1, minWidth: 160 }} />
          <button className="btn primary" disabled={!pick} onClick={add}>
            Add
          </button>
          <button className="btn" onClick={() => setRunning(null)}>
            Cancel
          </button>
        </div>
      )}

      {(Object.keys(custom.games).length > 0 || Object.keys(custom.ignored).length > 0) && (
        <>
          <div className="profile-section">Your changes</div>
          {Object.entries(custom.games).map(([exe, nm]) => (
            <div key={exe} className="perm-row">
              <div>
                <div className="bold">{nm}</div>
                <div className="muted small">{exe}.exe · added as a game</div>
              </div>
              <button className="btn small" onClick={async () => setCustom(await n.reset(exe))}>
                Remove
              </button>
            </div>
          ))}
          {Object.keys(custom.ignored).map((exe) => (
            <div key={exe} className="perm-row">
              <div>
                <div className="bold">{exe}.exe</div>
                <div className="muted small">marked "not a game"</div>
              </div>
              <button className="btn small" onClick={async () => setCustom(await n.reset(exe))}>
                Undo
              </button>
            </div>
          ))}
        </>
      )}
    </div>
  );
}
