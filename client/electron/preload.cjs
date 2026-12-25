const { contextBridge, ipcRenderer } = require("electron");

// which native game build this computer runs (null: none, web builds only)
const gamePlatform =
  process.platform === "win32" && process.arch === "x64" ? "windows-x64" : process.platform === "darwin" ? "macos" : process.platform === "linux" && process.arch === "x64" ? "linux-x64" : null;

contextBridge.exposeInMainWorld("llambleNative", {
  platform: process.platform,
  // native game builds (see electron/nativegame.cjs): the app checks and runs them
  nativeGame: gamePlatform && {
    platform: gamePlatform,
    start: (o) => ipcRenderer.invoke("native-game-start", o),
    // the game page's Download / Update, My Settings → Games → Installed games, Uninstall
    download: (o) => ipcRenderer.invoke("native-game-download", o),
    installed: () => ipcRenderer.invoke("native-game-installed"),
    uninstall: (pkg) => ipcRenderer.invoke("native-game-uninstall", pkg),
    send: (msg) => ipcRenderer.send("native-game-send", msg),
    rt: (f) => ipcRenderer.send("native-game-rt", f),
    area: (r) => ipcRenderer.send("native-game-area", r),
    fullscreen: (on) => ipcRenderer.invoke("native-game-fullscreen", on),
    stop: () => ipcRenderer.send("native-game-stop"),
    on: (cb) => {
      const h = (_e, v) => cb(v);
      ipcRenderer.on("native-game", h);
      return () => ipcRenderer.removeListener("native-game", h);
    },
  },
  // player-hosted games (see electron/gamehost.cjs): hosting a match on this PC, and direct
  // links to a player's host
  gameHost: gamePlatform && {
    ready: (o) => ipcRenderer.invoke("game-host-ready", o),
    event: (d) => ipcRenderer.send("game-host-event", d),
    link: (d) => ipcRenderer.send("game-link-event", d),
    send: (o) => ipcRenderer.send("game-link-send", o),
    on: (cb) => {
      const h = (_e, v) => cb("host", v);
      const l = (_e, v) => cb("link", v);
      ipcRenderer.on("game-host", h);
      ipcRenderer.on("game-link", l);
      return () => {
        ipcRenderer.removeListener("game-host", h);
        ipcRenderer.removeListener("game-link", l);
      };
    },
  },
  getScreenSources: () => ipcRenderer.invoke("screen-sources"),
  setScreenSource: (choice) => ipcRenderer.invoke("set-screen-source", choice),
  // instant replay (Windows): keeps the last seconds of your game; Alt+F10 saves
  replay: {
    set: (o) => ipcRenderer.invoke("replay-set", o),
    save: (secs) => ipcRenderer.invoke("replay-save", secs),
    on: (cb) => {
      const s = (_e, v) => cb("state", v);
      const d = (_e, v) => cb("saved", v);
      ipcRenderer.on("replay-state", s);
      ipcRenderer.on("replay-saved", d);
      return () => {
        ipcRenderer.removeListener("replay-state", s);
        ipcRenderer.removeListener("replay-saved", d);
      };
    },
  },
  // sharing a window's area of the screen (when it shows another window on top of itself)
  shareArea: {
    start: (sourceId) => ipcRenderer.invoke("share-area-start", sourceId),
    stop: () => ipcRenderer.invoke("share-area-stop"),
    on: (cb) => {
      const h = (_e, v) => cb(v);
      ipcRenderer.on("share-area", h);
      return () => ipcRenderer.removeListener("share-area", h);
    },
  },
  // native recording (Windows): the helper records a window/screen on the graphics card to MP4
  nativeRec: {
    start: (o) => ipcRenderer.invoke("native-rec-start", o),
    stop: () => ipcRenderer.invoke("native-rec-stop"),
    on: (cb) => {
      const s = (_e, v) => cb("stat", v);
      const d = (_e, v) => cb("done", v);
      ipcRenderer.on("native-rec-stat", s);
      ipcRenderer.on("native-rec-done", d);
      return () => {
        ipcRenderer.removeListener("native-rec-stat", s);
        ipcRenderer.removeListener("native-rec-done", d);
      };
    },
  },
  appAudio: {
    start: (key, sourceId, mode) => ipcRenderer.invoke("app-audio-start", key, sourceId, mode),
    stop: (key) => ipcRenderer.invoke("app-audio-stop", key),
  },
  flash: () => ipcRenderer.send("flash"),
  setTitleBarColor: (c) => ipcRenderer.send("titlebar-color", c),
  setUnread: (n) => ipcRenderer.send("unread", n),
  focus: () => ipcRenderer.send("focus"),
  isFocused: () => ipcRenderer.invoke("is-focused"),
  version: () => ipcRenderer.invoke("app-version"),
  setAutostart: (on) => ipcRenderer.send("set-autostart", on),
  quit: () => ipcRenderer.send("quit"),
  // the whole window full screen (a web game or app asked): for real, not a big window
  fullscreen: (on) => ipcRenderer.invoke("window-fullscreen", !!on),
  onFullscreen: (cb) => {
    const h = (_e, on) => cb(!!on);
    ipcRenderer.on("window-fullscreen", h);
    return () => ipcRenderer.removeListener("window-fullscreen", h);
  },
  // the "how to get back" note over everything (native games' windows too)
  fullscreenNote: (text) => ipcRenderer.send("fullscreen-note", String(text || "")),
  llambleKeyWanted: (on) => ipcRenderer.send("llamble-key-wanted", !!on),
  // the Llamble panel drawn over a game's own window (the overlay window), like Steam's overlay
  gameOverlayPanel: (info) => ipcRenderer.send("game-overlay-panel", info ? { name: String(info.name || ""), leaveFull: !!info.leaveFull, key: String(info.key || "") } : null),
  onGamePanelAction: (cb) => {
    const h = (_e, a) => cb(String(a));
    ipcRenderer.on("game-panel-action", h);
    return () => ipcRenderer.removeListener("game-panel-action", h);
  },
  onHotkey: (cb) => {
    const h = (_e, k) => cb(k);
    ipcRenderer.on("hotkey", h);
    return () => ipcRenderer.removeListener("hotkey", h);
  },
  metrics: () => ipcRenderer.invoke("app-metrics"),
  recordings: {
    begin: (id, meta) => ipcRenderer.invoke("rec-begin", id, meta),
    append: (id, data) => ipcRenderer.invoke("rec-append", id, data),
    meta: (id, meta) => ipcRenderer.invoke("rec-meta", id, meta),
    list: () => ipcRenderer.invoke("rec-list"),
    read: (id, offset, length) => ipcRenderer.invoke("rec-read", id, offset, length),
    remove: (id) => ipcRenderer.invoke("rec-remove", id),
    reveal: (id) => ipcRenderer.invoke("rec-reveal", id),
    folder: () => ipcRenderer.invoke("rec-folder"),
  },
  ptt: {
    start: (vk) => ipcRenderer.invoke("ptt-start", vk),
    stop: () => ipcRenderer.invoke("ptt-stop"),
    on: (cb) => {
      const h = (_e, down) => cb(down);
      ipcRenderer.on("ptt-state", h);
      return () => ipcRenderer.removeListener("ptt-state", h);
    },
  },
  games: {
    current: () => ipcRenderer.invoke("games-current"),
    running: () => ipcRenderer.invoke("games-running"),
    custom: () => ipcRenderer.invoke("games-custom"),
    mark: (exe, name) => ipcRenderer.invoke("games-mark", exe, name),
    reset: (exe) => ipcRenderer.invoke("games-reset", exe),
    enable: (on) => ipcRenderer.invoke("games-enable", on),
    on: (cb) => {
      const h = (_e, g) => cb(g);
      ipcRenderer.on("games-update", h);
      return () => ipcRenderer.removeListener("games-update", h);
    },
  },
  llm: {
    gpus: () => ipcRenderer.invoke("llm-gpus"),
    start: (cfg) => ipcRenderer.invoke("llm-start", cfg),
    stop: () => ipcRenderer.invoke("llm-stop"),
    status: () => ipcRenderer.invoke("llm-status"),
    chat: (job) => ipcRenderer.send("llm-chat", job),
    sysState: (gpuIndex) => ipcRenderer.invoke("sys-state", gpuIndex),
    on: (cb) => {
      const a = (_e, d) => cb("status", d);
      const b = (_e, d) => cb("log", d);
      const c = (_e, d) => cb("job", d);
      ipcRenderer.on("llm-status", a);
      ipcRenderer.on("llm-log", b);
      ipcRenderer.on("llm-job", c);
      return () => {
        ipcRenderer.removeListener("llm-status", a);
        ipcRenderer.removeListener("llm-log", b);
        ipcRenderer.removeListener("llm-job", c);
      };
    },
  },
  onUpdateReady: (cb) => {
    const h = (_e, v) => cb(v);
    ipcRenderer.on("update-ready", h);
    return () => ipcRenderer.removeListener("update-ready", h);
  },
  installUpdate: () => ipcRenderer.send("install-update"),
  checkUpdate: () => ipcRenderer.send("check-update"),
  // which version the server runs, and whether this person wants test builds (updatefeed.cjs)
  updatePrefs: (p) => ipcRenderer.send("update-prefs", { server: String(p?.server || ""), testBuilds: !!p?.testBuilds }),
  onUpdateStatus: (cb) => {
    const h = (_e, s) => cb(s);
    ipcRenderer.on("update-status", h);
    return () => ipcRenderer.removeListener("update-status", h);
  },
  // the hotkeys (Settings → Overlay & replay): all set at once; paused while recording a key
  hotkeys: {
    set: (keys) => ipcRenderer.invoke("hotkeys-set", keys),
    pause: (on) => ipcRenderer.send("hotkeys-pause", !!on),
  },
  overlay: {
    set: (o) => ipcRenderer.send("overlay-set", o),
    hide: (hidden) => ipcRenderer.send("overlay-hide", !!hidden),
    onState: (cb) => {
      const h = (_e, s) => cb(s);
      ipcRenderer.on("overlay-state", h);
      return () => ipcRenderer.removeListener("overlay-state", h);
    },
    onNote: (cb) => {
      const h = (_e, t) => cb(t);
      ipcRenderer.on("overlay-note", h);
      return () => ipcRenderer.removeListener("overlay-note", h);
    },
    update: (snap) => ipcRenderer.send("overlay-update", snap),
    edit: (on) => ipcRenderer.send("overlay-edit", on),
    editShown: () => ipcRenderer.send("overlay-edit-shown"),
    onSnapshot: (cb) => {
      const h = (_e, s) => cb(s);
      ipcRenderer.on("overlay-snapshot", h);
      return () => ipcRenderer.removeListener("overlay-snapshot", h);
    },
    onEdit: (cb) => {
      const h = (_e, on) => cb(on);
      ipcRenderer.on("overlay-edit", h);
      return () => ipcRenderer.removeListener("overlay-edit", h);
    },
    alarm: (p) => ipcRenderer.send("overlay-alarm", p),
    alarmAction: (a) => ipcRenderer.send("overlay-alarm-action", a),
    interactive: (on) => ipcRenderer.send("overlay-interactive", !!on),
    onAlarm: (cb) => {
      const h = (_e, p) => cb(p);
      ipcRenderer.on("overlay-alarm", h);
      return () => ipcRenderer.removeListener("overlay-alarm", h);
    },
    onAlarmAction: (cb) => {
      const h = (_e, a) => cb(a);
      ipcRenderer.on("alarm-action", h);
      return () => ipcRenderer.removeListener("alarm-action", h);
    },
    // a game lobby question (Join / Not now) shown over another game
    // the Llamble panel over a game (sent by the main process); the panel's buttons
    onPanel: (cb) => {
      const h = (_e, p) => cb(p);
      ipcRenderer.on("overlay-panel", h);
      return () => ipcRenderer.removeListener("overlay-panel", h);
    },
    panelAction: (a) => ipcRenderer.send("overlay-panel-action", String(a)),
    ask: (p, id) => ipcRenderer.send("overlay-ask", p ? { ...p } : { clear: String(id || "") }),
    askAnswer: (a) => ipcRenderer.send("overlay-ask-action", { id: String(a.id), yes: !!a.yes }),
    onAsk: (cb) => {
      const h = (_e, p) => cb(p);
      ipcRenderer.on("overlay-ask", h);
      return () => ipcRenderer.removeListener("overlay-ask", h);
    },
    onAskAction: (cb) => {
      const h = (_e, a) => cb(a);
      ipcRenderer.on("ask-action", h);
      return () => ipcRenderer.removeListener("ask-action", h);
    },
  },
  images: {
    status: () => ipcRenderer.invoke("img-status"),
    prepare: (cfg) => ipcRenderer.invoke("img-prepare", cfg),
    generate: (job, gpu) => ipcRenderer.invoke("img-generate", job, gpu),
    on: (cb) => {
      const h = (_e, s) => cb(s);
      ipcRenderer.on("img-status", h);
      return () => ipcRenderer.removeListener("img-status", h);
    },
  },
  readAsset: (name) => ipcRenderer.invoke("read-asset", name),
  pickFile: (opts) => ipcRenderer.invoke("pick-file", opts),
  onInvite: (cb) => {
    const h = (_e, code) => cb(code);
    ipcRenderer.on("invite", h);
    return () => ipcRenderer.removeListener("invite", h);
  },
});

// the shared-sound line (see main.cjs appAudioStart): hand its port to the page, which passes it on to its sound thread
ipcRenderer.on("app-audio-port", (e, key) => window.postMessage({ llambleAppAudioPort: key }, "*", e.ports));
