import { useEffect, useRef, useState } from "react";
import { api, session } from "../api";
import { useStore } from "../store";
import { toast } from "../ui";
import { Toggle } from "./common";
import { testHearing } from "../listen";

/** Master Admin: talking with Llamble in voice calls (speech models, voice, notice). */
/** Master Admin: what the bot may look up (chat and voice). */
export function BotToolsAdmin() {
  const [t, setT] = useState<any>(null);
  useEffect(() => {
    api("/api/admin/bot-tools").then(setT).catch(() => {});
  }, []);
  if (!t) return null;
  const save = (patch: any) =>
    api("/api/admin/bot-tools", { method: "PUT", body: { ...t, ...patch } })
      .then(setT)
      .catch((e) => toast(e.message, "error"));
  return (
    <div>
      <div className="profile-section">What the AI can look up</div>
      <div className="perm-row">
        <div>
          <div className="bold">Time and calculator</div>
          <div className="muted small">Knows today's date and time (in each person's own time zone) and does exact maths instead of guessing.</div>
        </div>
        <Toggle on={t.basic} onChange={(v) => save({ basic: v })} />
      </div>
      <div className="perm-row">
        <div>
          <div className="bold">Internet: web search, reading web pages, weather</div>
          <div className="muted small">Searches go to DuckDuckGo (or your own SearXNG below); weather comes from Open-Meteo. Only the search words or place name are sent, never your chats. Kids get strict safe search.</div>
        </div>
        <Toggle on={t.web} onChange={(v) => save({ web: v })} />
      </div>
      {t.web && (
        <label>
          Your own SearXNG search (optional)
          <input placeholder="http://192.168.1.20:8888" defaultValue={t.searxng_url} onBlur={(e) => e.target.value !== t.searxng_url && save({ searxng_url: e.target.value })} />
        </label>
      )}
      <p className="muted small">Works with models that support tool calls (Qwen3, Llama 3.1+, Mistral, and most recent ones). Lent GPUs need the latest Windows app.</p>
    </div>
  );
}

export function VoiceAiAdmin() {
  const [d, setD] = useState<any>(null);
  const [busy, setBusy] = useState(false);
  const notice = useRef<HTMLTextAreaElement>(null);
  const load = () => api("/api/admin/voice-ai").then(setD).catch(() => {});
  useEffect(() => {
    load();
    const t = setInterval(load, 2000);
    return () => clearInterval(t);
  }, []);
  if (!d) return null;
  const s = d.settings;
  const st = d.status;
  const save = (patch: any) =>
    api("/api/admin/voice-ai", { method: "PUT", body: patch })
      .then(setD)
      .catch((e) => toast(e.message, "error"));
  const hear = async () => {
    setBusy(true);
    try {
      const r = await fetch(`${session.server}/api/admin/voice-ai/preview`, {
        method: "POST",
        headers: { Authorization: "Bearer " + session.token, "content-type": "application/json" },
        body: JSON.stringify({ voice: s.voice, speed: s.speed }),
      });
      if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || "couldn't make speech");
      const a = new Audio(URL.createObjectURL(await r.blob()));
      a.play();
    } catch (e: any) {
      toast(e.message, "error");
    }
    setBusy(false);
  };
  const pct = st.total_bytes ? Math.round((st.done_bytes / st.total_bytes) * 100) : 0;
  return (
    <div>
      <div className="profile-section">Talking with Llamble in voice calls</div>
      <p className="muted small">
        People say "Hey Llamble" in a voice call and it answers out loud for everyone. Speech is turned into text here on the NAS (Whisper) and answers are spoken by the speech engine below (Ming, or the light voice Kokoro). Nothing is
        sent anywhere else. Each server's owner decides whether Llamble listens in their server (Server Settings → AI Bot).
      </p>
      {!d.installed && <p className="error-text">This server build doesn't include the speech tools. Update the Llamble image.</p>}
      <div className="perm-row">
        <div>
          <div className="bold">Allow voice conversations on this Llamble server</div>
        </div>
        <Toggle on={s.enabled} onChange={(v) => save({ enabled: v })} />
      </div>
      {s.enabled && (
        <>
          <div className={"rs " + (st.stt === "ready" && st.tts === "ready" ? "ok" : st.error ? "err" : "off")}>
            <b>Speech models</b>{" "}
            {st.downloading
              ? `downloading ${st.downloading}… ${pct}%`
              : st.error
                ? st.error
                : st.stt === "ready" && st.tts === "ready"
                  ? "ready"
                  : "waiting to download"}
          </div>
          <label>
            Speech recognition
            <select value={s.stt} onChange={(e) => save({ stt: e.target.value })}>
              {d.stt_models.map((m: any) => (
                <option key={m.id} value={m.id}>
                  {m.label} — {m.note}
                </option>
              ))}
            </select>
          </label>
          <div className="row gap" style={{ alignItems: "flex-end" }}>
            <label style={{ flex: 1 }}>
              Llamble's voice
              <select value={s.voice} onChange={(e) => save({ voice: Number(e.target.value) })}>
                {d.voices.map((v: any) => (
                  <option key={v.sid} value={v.sid}>
                    {v.label}
                  </option>
                ))}
              </select>
            </label>
            <label>
              Speed
              <select value={s.speed} onChange={(e) => save({ speed: Number(e.target.value) })}>
                {[0.8, 0.9, 1, 1.1, 1.2, 1.35].map((x) => (
                  <option key={x} value={x}>
                    {x}×
                  </option>
                ))}
              </select>
            </label>
            <button className="btn" disabled={busy || st.tts !== "ready"} onClick={hear}>
              {busy ? "Speaking…" : "▶ Hear it"}
            </button>
          </div>
          <ListeningWhere />
          <label>
            Wake phrases (one per line; {"{name}"} is the bot's name)
            <textarea
              rows={4}
              defaultValue={(s.wake_phrases || []).join("\n")}
              placeholder={"hey {name}\nharo {name}"}
              onBlur={(e) => {
                const list = e.target.value.split("\n").map((x) => x.trim()).filter(Boolean);
                if (list.join("\n") !== (s.wake_phrases || []).join("\n")) save({ wake_phrases: list });
              }}
            />
          </label>
          <p className="muted small">Anything works, like "haro {"{name}"}" or a phrase without the name at all. Close spellings count too, since speech recognition isn't perfect. Use "{"{name}"}" alone to wake it by just its name at the start of a sentence.</p>
          <label>
            Keep listening after an answer (conversation mode)
            <select value={s.follow_up_secs ?? 20} onChange={(e) => save({ follow_up_secs: Number(e.target.value) })}>
              <option value={0}>Off: say the wake phrase every time</option>
              <option value={10}>10 seconds</option>
              <option value={20}>20 seconds</option>
              <option value={30}>30 seconds</option>
              <option value={60}>1 minute</option>
            </select>
          </label>
          <p className="muted small">After answering, it keeps listening to the person who asked, so they can just keep talking. Everyone else still needs the wake phrase. Saying "thanks" or "that's all" ends it early.</p>
          <MicTest />
          <div className="muted small">
            Since the server started: {d.activity.received} bits of speech received, {d.activity.recognized} understood, {d.activity.wakes} times called by name, {d.activity.answers} answers.
            {d.activity.last_error ? ` Last problem: ${d.activity.last_error}` : ""}
          </div>
          <label>
            Notice people see the first time they join a call where Llamble listens
            <textarea ref={notice} rows={4} defaultValue={s.notice} onBlur={(e) => e.target.value !== s.notice && save({ notice: e.target.value })} />
          </label>
          <p className="muted small">
            Kept in memory only: the last ~10 back-and-forths of each call, erased as it goes and when the call ends. Calls with a kid in them are saved as text for that kid's parents (Settings → Family).
          </p>
        </>
      )}
    </div>
  );
}

/** Master Admin: Llamble's speech engine (Ming, the light voice Kokoro), who goes first, and
 * what games may ask for. */
export function SpeechEngineAdmin() {
  const [d, setD] = useState<any>(null);
  const [live, setLive] = useState<any>(null);
  const load = () => api("/api/admin/voices").then(setD).catch(() => {});
  useEffect(() => {
    load();
    const t = setInterval(load, 3000);
    return () => clearInterval(t);
  }, []);
  if (!d) return null;
  const s = d.settings;
  const st = d.status;
  const dl = st.download;
  const save = (patch: any) =>
    api("/api/admin/voices", { method: "PUT", body: patch })
      .then(setD)
      .catch((e) => toast(e.message, "error"));
  const hear = async (id: string) => {
    try {
      const r = await fetch(`${session.server}/api/voices/hear`, {
        method: "POST",
        headers: { Authorization: "Bearer " + session.token, "content-type": "application/json" },
        body: JSON.stringify({ id }),
      });
      if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error || "couldn't make speech");
      new Audio(URL.createObjectURL(await r.blob())).play();
    } catch (e: any) {
      toast(e.message, "error");
    }
  };
  const pct = dl.total_bytes ? Math.round((dl.done_bytes / dl.total_bytes) * 100) : 0;
  const engine = st.engine === "ming" ? "Ming" : st.engine === "kokoro" ? "Kokoro (light voice)" : "none: captions only";
  return (
    <div>
      <div className="profile-section">Generated voices</div>
      <p className="muted small">
        One speech engine for everything that talks: "Hey Llamble" answers, voicemail greetings and games. Ming is the main voice (about 3 GB, downloaded once from Hugging Face); it runs on this computer's graphics when the container can
        use them, else on the CPU. Kokoro is a small light voice for when Ming is busy or slow. Nothing is sent anywhere else.
      </p>
      {!st.installed && <p className="error-text">This server build doesn't include the Ming voice engine. Update the Llamble image.</p>}
      <div className="perm-row">
        <div>
          <div className="bold">Generated voices (Ming)</div>
          <div className="muted small">Speaking now with: {engine}</div>
        </div>
        <Toggle on={s.enabled} onChange={(v) => save({ enabled: v })} />
      </div>
      {s.enabled && (
        <div className={"rs " + (dl.ming === "ready" ? "ok" : dl.error ? "err" : "off")}>
          <b>Ming</b> {dl.ming === "downloading" ? `downloading ${dl.file || ""}… ${pct}%` : dl.error ? dl.error : dl.ming === "ready" ? `ready${dl.device ? ` (running on the ${dl.device.toUpperCase()})` : ""}` : "waiting to download"}
        </div>
      )}
      <div className="perm-row">
        <div>
          <div className="bold">Light voice (Kokoro)</div>
          <div className="muted small">Small and quick on the CPU. Used when Ming isn't installed, and for Llamble's own answers when Ming can't keep up.</div>
        </div>
        <Toggle on={s.kokoro} onChange={(v) => save({ kokoro: v })} />
      </div>
      <label>
        Where it runs
        <select value={s.device} onChange={(e) => save({ device: e.target.value })}>
          <option value="auto">This computer's graphics if it has them, else the CPU</option>
          <option value="gpu">Graphics (GPU)</option>
          <option value="cpu">CPU</option>
          <option value="off">Off: captions only</option>
        </select>
      </label>
      <label>
        When games and Llamble both want to talk
        <select value={s.first} onChange={(e) => save({ first: e.target.value })}>
          <option value="games">Games first (lines due now)</option>
          <option value="llamble">Llamble's answers first</option>
        </select>
      </label>
      <label>
        Most of the engine games may use while Llamble waits: {s.games_max_share}%
        <input type="range" min={10} max={100} step={5} defaultValue={s.games_max_share} onMouseUp={(e) => save({ games_max_share: Number((e.target as HTMLInputElement).value) })} onTouchEnd={(e) => save({ games_max_share: Number((e.target as HTMLInputElement).value) })} />
      </label>
      <div className="perm-row">
        <div>
          <div className="bold">Game voices</div>
          <div className="muted small">Games may ask Llamble to say lines (announcers, characters). Off: games show captions instead. Each server's managers can also turn them off there.</div>
        </div>
        <Toggle on={s.game_voices} onChange={(v) => save({ game_voices: v })} />
      </div>
      {s.game_voices && (
        <div className="row gap">
          <label>
            Lines due now a minute per match
            <input type="number" min={1} max={120} defaultValue={s.lines_per_min} onBlur={(e) => save({ lines_per_min: Number(e.target.value) })} />
          </label>
          <label>
            Lines made ahead a minute per match
            <input type="number" min={1} max={600} defaultValue={s.ahead_lines_per_min} onBlur={(e) => save({ ahead_lines_per_min: Number(e.target.value) })} />
          </label>
          <label>
            Engine seconds per match
            <input type="number" min={1} max={3600} defaultValue={s.match_budget_s} onBlur={(e) => save({ match_budget_s: Number(e.target.value) })} />
          </label>
        </div>
      )}
      {s.game_voices && (
        <>
          <div className="perm-row">
            <div>
              <div className="bold">Warm up game voices when idle</div>
              <div className="muted small">
                {s.keep_lines === "none"
                  ? "Can't run while Keep voice lines is set to don't keep any: there's nowhere to keep what it makes."
                  : "Games can list fixed lines (questions, announcements). After a game is installed or updated, Llamble makes them ahead, only when nothing else is waiting, and keeps them in the saved voice lines. Off by default: games work without it."}
              </div>
            </div>
            <Toggle on={s.warm_up && s.keep_lines !== "none"} disabled={s.keep_lines === "none"} onChange={(v) => save({ warm_up: v })} />
          </div>
          {s.keep_lines !== "none" &&
            (st.warm || []).map((w: any) => (
              <div className="small" key={w.package}>
                {w.state === "done" ? "Warmed up" : w.state === "off" ? "Warm-up off" : w.state === "full" ? "Warm-up paused (cache full)" : "Warming up"}: {w.name} {w.done.toLocaleString()}/{w.total.toLocaleString()}
                {w.failed ? ` · ${w.failed.toLocaleString()} couldn't be made` : ""}
              </div>
            ))}
        </>
      )}
      <SavedVoiceLines s={s} save={save} />
      <div className="perm-row">
        <div>
          <div className="bold">Voice cloning</div>
          <div className="muted small">Presets may copy a voice from a recording. Each one needs a yes that the person allowed it, and cloned voices are never offered to kids.</div>
        </div>
        <Toggle on={s.cloning} onChange={(v) => save({ cloning: v })} />
      </div>
      <div className="small">
        Right now: {st.measured ? `${st.rtf}× real time` : "not measured yet"}
        {st.fast ? " · fast enough for games" : " · slow: games get captions or fewer lines"}
        {st.live_ok ? "" : " · Llamble's answers use the light voice or text"} · {st.queue_len} waiting · games used {st.games_share}% of the last minute
      </div>
      <div className="row gap" style={{ flexWrap: "wrap", marginTop: 6 }}>
        {d.defaults.map((p: any) => (
          <button key={p.id} className="btn" disabled={st.engine === "none"} onClick={() => hear(p.id)} title={p.test_line}>
            ▶ {p.name}
          </button>
        ))}
        <button className="btn" onClick={() => api("/api/admin/voices/live-test", { method: "POST", body: {} }).then(setLive).catch((e) => toast(e.message, "error"))}>
          Test Llamble's voice now
        </button>
      </div>
      {live && <p className="small">{live.engine === "none" ? "Text only" : `Speaks with ${live.engine === "ming" ? "Ming" : "Kokoro"}`}{live.note ? `: ${live.note}` : ""}</p>}
    </div>
  );
}

const mb = (b: number) => (b / 1048576).toLocaleString(undefined, { maximumFractionDigits: b < 10485760 ? 1 : 0 });

/** Master Admin: saved voice lines (game lines kept on disk for every match): how much each
 * game uses, clear one or all, and how long they're kept. */
function SavedVoiceLines({ s, save }: { s: any; save: (patch: any) => Promise<any> }) {
  const [d, setD] = useState<any>(null);
  const load = () => api("/api/admin/voices/saved").then(setD).catch(() => {});
  useEffect(() => {
    load();
    const t = setInterval(load, 5000);
    return () => clearInterval(t);
  }, []);
  const clear = (g?: any) => {
    const what = g ? `${g.name}'s saved voice lines (${mb(g.bytes)} MB, ${g.lines.toLocaleString()} lines)` : "every game's saved voice lines";
    if (!window.confirm(`Clear ${what}? Matches playing now aren't affected; lines are made again when games ask for them.`)) return;
    api(g ? `/api/admin/voices/saved/${encodeURIComponent(g.package)}` : "/api/admin/voices/saved", { method: "DELETE" })
      .then(load)
      .catch((e) => toast(e.message, "error"));
  };
  const keep = (v: string) => {
    if (v === "none" && !window.confirm("Don't keep any voice lines? Every saved line is deleted now, nothing new is saved, every match makes its own lines, and warm-up can't run.")) return;
    save({ keep_lines: v }).then(load);
  };
  return (
    <>
      <div className="profile-section">Saved voice lines</div>
      <p className="muted small">
        Lines games use in every match, kept on disk so later matches get them at once. A game's lines are cleared when it updates or is removed. Clearing never breaks a match being played: lines it asks for later are just made
        again.
      </p>
      <label>
        Keep voice lines
        <select value={s.keep_lines} onChange={(e) => keep(e.target.value)}>
          <option value="until_full">Until the space below is full (the least recently used go first)</option>
          <option value="days">Delete lines not used in a number of days</option>
          <option value="none">Don't keep any (every match makes its own)</option>
        </select>
      </label>
      {s.keep_lines === "days" && (
        <label>
          Days a line is kept after it was last used (1 to 365)
          <input type="number" min={1} max={365} defaultValue={s.keep_days} onBlur={(e) => Number(e.target.value) !== s.keep_days && save({ keep_days: Number(e.target.value) })} />
        </label>
      )}
      {s.keep_lines !== "none" && (
        <label>
          Most space saved lines may use (MB)
          <input type="number" min={10} max={100000} defaultValue={s.shared_cache_mb} onBlur={(e) => save({ shared_cache_mb: Number(e.target.value) })} />
        </label>
      )}
      {d && (
        <>
          <div className="muted small">
            {mb(d.bytes)} MB used, {d.lines.toLocaleString()} lines.
          </div>
          {d.games.map((g: any) => (
            <div className="row gap" key={g.package} style={{ alignItems: "center" }}>
              <div className="small" style={{ flex: 1 }}>
                <b>{g.name}</b> · {mb(g.bytes)} MB · {g.lines.toLocaleString()} lines
              </div>
              <button className="btn" onClick={() => clear(g)}>
                Clear
              </button>
            </div>
          ))}
          {d.games.length > 0 && (
            <button className="btn" onClick={() => clear()}>
              Clear all
            </button>
          )}
        </>
      )}
    </>
  );
}

/** Server managers: games may talk in this server (or show captions). */
export function GuildGameVoices({ guildId }: { guildId: string }) {
  const [on, setOn] = useState<boolean | null>(null);
  useEffect(() => {
    api(`/api/guilds/${guildId}/game-voices`).then((r: any) => setOn(r.game_voices)).catch(() => {});
  }, [guildId]);
  if (on === null) return null;
  return (
    <div className="perm-row">
      <div>
        <div className="bold">Game voices</div>
        <div className="muted small">Games started in this server may have Llamble say lines out loud. Off: they show captions.</div>
      </div>
      <Toggle
        on={on}
        onChange={(v) =>
          api(`/api/guilds/${guildId}/game-voices`, { method: "PUT", body: { game_voices: v } })
            .then(() => setOn(v))
            .catch((e) => toast(e.message, "error"))
        }
      />
    </div>
  );
}

/** Your "Game voices" volume (0 mutes them: captions only). Kept on the server, so every app
 * and the games get it. */
export function GameVoicesVolume() {
  const [v, setV] = useState<number | null>(null);
  useEffect(() => {
    api("/api/users/@me/game-voices").then((r: any) => setV(r.volume)).catch(() => {});
  }, []);
  if (v === null) return null;
  const put = (n: number) => api("/api/users/@me/game-voices", { method: "PUT", body: { volume: n } }).then((r: any) => setV(r.volume)).catch((e) => toast(e.message, "error"));
  return (
    <label>
      Game voices (lines games ask Llamble to say){v === 0 ? ": muted, captions only" : ""}
      <input type="range" min={0} max={100} step={5} defaultValue={v} onMouseUp={(e) => put(Number((e.target as HTMLInputElement).value))} onTouchEnd={(e) => put(Number((e.target as HTMLInputElement).value))} />
    </label>
  );
}

/** Server owners: let Llamble listen in this server's voice channels. */
export function GuildVoiceListen({ guildId, botEnabled, value, onChange }: { guildId: string; botEnabled: boolean; value: boolean; onChange: (v: boolean) => void }) {
  const available = useStore((s) => (s.config as any).voice_ai?.available as boolean | undefined);
  const me = useStore((s) => s.me);
  return (
    <div className="perm-row">
      <div>
        <div className="bold">Listen in voice rooms ("Hey Llamble")</div>
        <div className="muted small">
          {!available
            ? me?.instance_role === "master"
              ? "Turn on voice conversations first: Settings → AI Model → Talking with Llamble."
              : "The Llamble server's owner hasn't turned on voice conversations yet."
            : !botEnabled
              ? "Enable the AI bot above first."
              : "People in calls can say \"Hey Llamble\" and get a spoken answer. Everyone sees that it's listening."}
        </div>
      </div>
      <Toggle
        on={value}
        disabled={!available || !botEnabled}
        onChange={(v) =>
          api(`/api/guilds/${guildId}/voice-listen`, { method: "PUT", body: { voice_listen: v } })
            .then(() => onChange(v))
            .catch((e) => toast(e.message, "error"))
        }
      />
    </div>
  );
}

/** Say "Hey Llamble, …" and see exactly what it understood. */
export function MicTest() {
  const [state, setState] = useState<"idle" | "listening" | "thinking">("idle");
  const [res, setRes] = useState<{ text: string; wake: boolean; question: string | null; seconds: number } | null>(null);
  const bot = useStore((s) => s.config.bot?.name || "Llamble");
  const go = async () => {
    setRes(null);
    setState("listening");
    try {
      const p = testHearing(5);
      setTimeout(() => setState("thinking"), 5000);
      setRes(await p);
    } catch (e: any) {
      toast(e.message, "error");
    }
    setState("idle");
  };
  return (
    <div className="mic-test">
      <button className="btn" disabled={state !== "idle"} onClick={go}>
        {state === "listening" ? `🎙 Listening… say "Hey ${bot}, what time is it?"` : state === "thinking" ? "Working it out…" : "🎙 Test: what does it hear?"}
      </button>
      {res && (
        <div className="small" style={{ marginTop: 6 }}>
          Heard: <b>“{res.text || "(nothing)"}”</b> in {res.seconds.toFixed(1)}s ·{" "}
          {res.wake ? <span style={{ color: "var(--green)" }}>✓ heard its name — question: “{res.question}”</span> : <span style={{ color: "var(--yellow)" }}>didn't hear its name</span>}
        </div>
      )}
    </div>
  );
}

function ListeningWhere() {
  const cfg = useStore((s) => (s.config as any).voice_ai);
  const guilds = useStore((s) => s.guilds);
  if (!cfg) return <p className="error-text small">This app doesn't see the voice settings yet — reload the app.</p>;
  const names = (cfg.guilds as string[]).map((g) => guilds[g]?.name || "a server you're not in");
  return (
    <p className="small">
      {cfg.available ? (names.length ? <>Listening in: <b>{names.join(", ")}</b></> : "Not listening in any server yet: turn it on in Server Settings → AI Bot.") : "Not available yet (models still getting ready)."}
    </p>
  );
}
