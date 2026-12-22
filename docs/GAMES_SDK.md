# Llamble Games: how games run, are sold and are protected

Status: current as of Dec 22, 2026 (Llamble 0.2.93). This page describes what Llamble does today. Each section is marked:

- **Built:** in the released Llamble and the Llamble Store.
- **Partly built:** some of it is in, and the section says which part.
- **Planned:** agreed, not built yet.

The developer reference (message formats, the manifest's every field, the Godot SDK) is the Llamble Games SDK, which eE Planet gives to studios: `LOBBY_PROTOCOL.md`, `REFEREE_PROTOCOL.md`, `REALTIME_PROTOCOL.md`, `HOSTING_PROTOCOL.md`, `SPEECH_PROTOCOL.md`, `OVERLAY.md` and `APP_PROTOCOL.md`. Where this page and the SDK differ, the SDK wins.

This page replaces the first design from Nov 9. That design had games run their whole match in the host player's browser, with the Llamble only relaying messages (`ll.send`, `ll.save`, `ll.snapshot`). It was never built that way and those calls don't exist.

---

## 1. Principles (built)

1. **Games always start through Llamble.** The app checks the license (or seat) and opens the game. A release build opened any other way shows only "Open this game from Llamble."
2. **The Llamble runs the rules, not the player's device.** Turn-based games have a referee and real-time games have a game server. Both run on the Llamble (or on a player's PC, when the Llamble allows it, §5). Players' copies show the game and send moves or inputs. So results and stats from a Llamble-run match can be trusted.
3. **Walled off by default.** A web game runs in a sandboxed frame with its own origin. It never gets session tokens, emails, other servers or real user IDs.
4. **The app and the Llamble do the trusted work.** Seats, kid rules, voice rooms, stats and results are decided by the Llamble server. A game can't fake them.
5. **What a person buys is theirs.** A Llamble never owns a license. Members lend what they own to the Llamble they play on (§6).

## 2. Kinds of games and where they run (built)

| Kind | Example | Rules run on | Players' copies |
|---|---|---|---|
| **Turn-based** | Classic Board Games | a referee (`referee-jsonl/1`) on the Llamble | web build in every app; native builds in the desktop app (§7) |
| **Real-time** | Camo Panic | a dedicated game server (`llamble-rt/1`) on the Llamble | the same |
| **Player-hosted or coordinated** | any game whose manifest allows it | one player's PC (Windows app), with the Llamble coordinating (§5) | the same |
| **Nothing to run** | single-player games like Little Cat Big Scat | nowhere (`"server": "none"`) | the same |

- Every game has a **web build**, which runs on the web, in the Windows app and in the Android app. A game can also ship **native builds** for the desktop app (§7).
- **Platforms that ship today:** the web app, the Windows app and the Android app. The desktop app's code already runs macOS and Linux game builds, but there's no released macOS or Linux app yet (planned).
- **Godot** is the first engine the SDK supports: the Godot SDK (`LlambleSDK` autoload) works in a web export and in a native build, and a real-time game's server is a headless export of the same project. Other engines can speak the protocols directly.
- **Single-player games you own** play straight from the Llamble Store on your device, in a private lobby on your Llamble. Their files are never installed on the Llamble.

## 3. Packages and the store (built)

- A game is a package (`.llgame`) with a manifest (`llamble-game.json`), its web build, optional native builds, and its server build if it has one.
- The **Llamble Store** (store.llamble.com) signs every package it lists. The Llamble checks the store's Ed25519 signature and every file's SHA-256 hash before anything is unpacked. Unsigned packages can't be installed.
- Games are off on a new Llamble. The Master Admin turns them on by linking the Llamble to a Llamble Store account, then adds games from the store with one click.
- The manifest declares what the game keeps between matches (`storage`), its stats and achievements, its rating, its lobby settings and how it may be hosted. The store refuses packages that don't follow the rules.
- Studios upload through their studio account on the store. The store's owner can make every item and build wait for review before it shows (off by default).

## 4. Lobbies, voice, stats and saves (built)

- **Lobbies:** the Llamble holds every lobby (`llamble-lobby/1`). Games show it and ask for changes, so everything is checked on the server: seats, the line for seats, the next-up queue, spectators, teams, the host role, tournaments (single elimination or round robin) and who may join.
- **Voice:** every lobby has its own voice room, plus team and spectator rooms when the game uses them. Llamble never moves anyone into a voice room without their OK.
- **Stats, achievements and levels** are Llamble's own, kept per person on the Llamble. Matches run by the Llamble's referee or game server count as verified; player-hosted matches are marked "hosted by a player".
- **Saves:** the referee keeps no files. The Llamble asks it for the match's save after every move and keeps it, so a match can be picked up again, or moved to a new host. Anything else a game keeps is declared in its manifest's `storage`, and Llamble erases it on that schedule.
- Because progress lives on the Llamble, not the device, you keep it when you switch between the browser, the Windows app and your phone.
- **Not built yet:** moving your progress to another Llamble, exporting it, and a way for games to migrate their save format between major versions.

## 5. Networking (built)

How players' traffic travels depends on the kind of game:

- **Turn-based games:** moves go to the Llamble's API, and the referee's views come back over the gateway (the app's WebSocket to its Llamble).
- **Real-time games (`llamble-rt/1`):** inputs and snapshots go over the same gateway WebSocket, as binary frames. Snapshots and continuous input are "latest wins", so a slow connection gets the newest state instead of a backlog, while one-shot inputs (a click, a jump) are never lost. Games choose their rates (30 a second by default, at most 128). The Llamble forwards at once and only protects against abuse. There is no UDP transport yet.
- **Player-hosted matches:** members of this Llamble and its sister Llambles connect straight to the host's PC; strangers, browsers, phones and spectators go through the Llamble's relay (the same gateway path). A dropped direct link falls back to the relay mid-match. A host who drops keeps their seat for 60 seconds; with 3 or more players the hosting can move to someone else.
- **Native games that bring their own multiplayer** (Unreal replication, Unity Netcode, Steam networking) keep it. Llamble doesn't carry that traffic.
- **Planned:** a UDP relay, and game messages over the voice server's data channel when players are on voice.

### 5.1 Player-hosted matches (Dec 3, built)
Games whose server normally runs on the instance (a referee or a real-time game server) can also run on one player's PC, with the instance coordinating. Code: `server/src/games/hosting.rs` (the rules), `server/src/games/hostlink.rs` (the host's app, connection details, the relay), `client/electron/gamehost.cjs` (the Windows app's host agent and direct links).
- **Game hosting on this Llamble** (Settings → Games on this Llamble): *Llamble runs games* (the default), *Players host* (no game servers or referees run on the instance; admins can make exceptions per game) or *Both, Llamble chooses*. A server can pick a narrower setting for its lobbies (Server Settings → Games), never a wider one. *Relay only* turns direct links off.
- The instance picks the host (the lobby's host, else the best connection among people on the Windows app; kids only if a parent allows it). The host's app downloads the game's server build, checks it against the store's signature, runs it, and passes its lines over the gateway. For the instance it's a game server like any other.
- **Direct or relayed, per player:** members of this Llamble and sister instances connect straight to the host; people from the stranger network are relayed both ways; "Always use the relay" (My Settings → Games, or a parent for a kid) and relay only relay everyone they cover; spectators, browsers and phones are relayed. The relay is the gateway's existing real-time transport. A dropped direct link falls back to the relay mid-match.
- **The host is a player like any other.** Leaving gets the game's own rule, as on an instance-run match (a forfeit by default: a 2-player game ends, recorded, with no new host). The hosting only moves when the match goes on without their seat (3+ players): the new host reloads the shared save (turn-based) or takes the state over (real-time games that support it). A host who disconnects keeps their seat for the reconnect window (60 s, or the game's `reconnect_s`); the match waits and goes on on their PC when they're back, and past the window it's their forfeit (or the hosting moves, with 3+ players).
- Matches hosted by a player are marked "hosted by a player": casual stats count; tournaments (and later ranked play) need an instance-run server.
- Instance-run games are unchanged: everyone connects to the instance.
- Launch tickets aren't built yet; `hostlink::launch_ticket` and the app's `checkTicket` are where they go.

### 5.2 Speech: games asking Llamble to talk (Dec 4, built)
Llamble has one speech engine for everything that talks (`server/src/tts/`): Ming-3.0-tts-0.5B is the main voice (the Rust port `ming-tts-wgpu` in `worker` mode, built into the image from a pinned commit; the model downloads when an admin turns generated voices on), and Kokoro stays as the optional light voice. A game server asks for lines with events on its stdout (`voice_style`, `say`, `play`, `cancel`) and hears `voice_ready`, `voice_failed` and `voice_status` back; players get the clips with the game's other real-time messages (`voice_clip`, `voice_play`, `voice_stop`), so web players hear them too. The SDK's `docs/SPEECH_PROTOCOL.md` is the reference.
- **One queue, five classes:** game lines due now, Llamble's live answers ("Hey Llamble"), game lines made ahead, background work (voicemail greetings, "Hear it"), then warm-up (only when nothing else waits). The admin picks games first or Llamble first, and the most of the engine games may use while Llamble waits (Settings → AI Model → Generated voices). Matches share fairly (the one that used the engine least goes next).
- **Speed is measured on every line** (real-time factor). When Ming can't keep up, Llamble's own answers use Kokoro (or text) and say so, and games get `voice_status` with `fast: false` (or `available: false, reason: "busy"`) so they plan fewer lines or show captions. It recovers by itself.
- **Per match:** clips are cached (the same voice and words again is instant), and the admin's limits apply (lines a minute: 20 due now and 120 made ahead by default; lines already cached are free; characters a line, engine seconds, clips per player). Lines kids will hear are checked; a server's managers can turn game voices off there (Server Settings → AI Bot); each person has a "Game voices" volume (0: captions only).
- **Making lines ahead (Dec 4, second part; SPEECH_PROTOCOL.md section 8):** `say_many` (up to 64 lines, one answer each); `need_by_ms` on made-ahead lines (earliest first within a match, still under the classes and fair share; a missed one still plays when ready unless `ttl_s` drops it); lines made while the lobby waits (a pre-game world's match id, or with the manifest's `speech.lobby` the game server gets `voice_lobby {match, game, players}` with the id the next match will have; the lobby keeps the server warm, the match starts on that server, and a lobby's clip cache carries to its next match); `voice_progress` (asked with `voice_progress_ask`, pushed at most once a second while made-ahead lines are made); a shared cache on disk for lines marked `shared` (per package + version + voice + text, LRU under the owner's size, 500 MB by default, cleared when the game updates or is removed; hits answer `cached: true` at once); warm-up of a package's fixed lines (manifest `speech.warm`) after install or update, a fifth scheduler class that runs only when nothing else waits, resumable, shown to admins ("Warming up: Quiz Night 340/1,200") with an owner switch; and `media_play` / `media_stop` for the game's own filler clips (manifest `speech.media`, also served by `/api/games/media/...`), timed for everyone like `play`. Code: `server/src/tts/shared.rs`, `warm.rs`, `games.rs`, `sched.rs`; lobby time in `games/rt.rs` (`pre_sync`) and `games/lobby.rs` (`speech_sync`).
- **Saved voice lines are the owner's (Dec 5):** warm-up is off unless the owner turns it on (`warm_up: false` by default; saved settings keep what they had), so games must work with no warm lines. Settings → AI Model → Generated voices has "Saved voice lines": each game's space (MB and lines) with a Clear button, Clear all, and "Keep voice lines" (`keep_lines`): `until_full` (the default: LRU under the size cap), `days` (lines not used in `keep_days`, 1-365, default 30, go; checked at start and every hour) or `none` (nothing is written to the shared cache, every match makes its own lines, warm-up can't run and its switch says why, and switching to it deletes what's there; `voice_progress` then has no `warm`). Clearing never breaks a running match: a clip already read is already sent, and a line asked for later is made again. Each clear and each change of `keep_lines` is logged with the admin's id. Cached lines are a bonus for games, never required (SPEECH_PROTOCOL.md section 8.5).
- API: `GET/PUT /api/admin/voices` (also `shared_cache_mb`, `warm_up`, `keep_lines`, `keep_days`; status has `shared` and `warm`), `GET /api/admin/voices/saved` (each game's `bytes` and `lines`), `DELETE /api/admin/voices/saved/{package}` (one game), `DELETE /api/admin/voices/saved` (all), `POST /api/admin/voices/live-test`, `GET/POST /api/voices/presets`, `DELETE /api/voices/presets/{id}`, `POST /api/voices/hear`, `GET/PUT /api/guilds/{gid}/game-voices`, `GET/PUT /api/users/@me/game-voices`.

## 6. Seats and licenses (built)

All of this is done by the **Llamble and the apps**. The game itself never sees licenses.

- **Who may play:** someone joining a lobby as a player needs one of: their own copy (a store-signed license tied to their linked Llamble Store account), a free game, or a seat lent to this Llamble. The full order is below.
- **A seat is held** by every lobby member who isn't spectating, from joining until they leave or have been disconnected for 60 seconds. Free games have no limit.
- **No seat free:** joiners wait in line for that game, and a freed seat goes to the front of the line.
- **Spectating** never needs a seat.
- **Where licenses come from:** each member links their own Llamble account on the instance (My
  Settings → Llamble account). The instance then gets that member's games and seat packs as
  store-signed personal licenses: when they link, when they press Refresh, and every 6 hours.
  Nothing paid belongs to the instance itself: everything is a person's, lent. A seat pack has a
  number of Llambles it can be lent to at once and a total of seats shared across them (2
  Llambles, 10 seats: 3 here, 7 there). The member lends part (or all) of it here, this
  instance's approver approves each lend, and the member moves seats or takes it back any time,
  from Llamble or from their account on the store. Seats in use are never moved or taken: they go
  back when the match using them ends, then Llamble releases them to the store. The same goes
  for a license the store revokes. License files are no longer added by hand (ones added before
  still count, shown as older license files).
- **Reserved seats:** on each Llamble, only the pack's owner (not admins) names people (themselves
  too) with a seat that's always theirs; the rest are shared, first come. Reserved seats are never
  in the shared line. With "Let others use my reserved seats when idle", someone else may use an
  idle one; its person gets it back when that match ends, never mid-game.
- **Seat order:** (1) your own personal copy, (2) a seat reserved for you, (3) a shared seat,
  (4) someone's idle reserved seat they share, (5) a guest seat on a copy in your lobby. A
  personal copy always wins, so a reserved seat stays free while its person plays on their own
  copy. Reserving a seat for someone with a personal copy of that game (or add-on) here is
  refused ("Bran has a personal copy. No need to reserve a seat for them."); if someone with a
  reserved seat gets a copy later, the pack owner sees "Bran has a personal copy now; this seat
  can go back to the shared seats" with a one-click give-back. Only the pack owner, while
  reserving, learns whether someone has a personal copy, nothing else about their purchases.
- **Add-ons** have their own licenses of the same kinds and are lent the same way; the seats lent
  for an add-on add up into one pool per Llamble. An add-on is on in a match only if every player
  is covered (their own copy, it comes with the game, it's free, or a pool seat), checked at
  match start; the host picks add-ons in the lobby (see the SDK's LOBBY_PROTOCOL.md).

### 6.1 Game updates (Dec 4, built)

- **When:** every hour, when someone opens Games (at most every few minutes), and when a game manager presses "Check now" on Games. The Llamble asks the store what's current for each installed package (version, release, channel) and the store's details for it.
- **Details** (rating, description, tagline, pictures, game types) refresh at once, without a download: they lay over the installed package's own. If the store's rating is above this Llamble's highest allowed rating, the game is hidden until an admin OKs that rating on Games ("Show it at ..."); a higher rating later hides it again.
- **New versions:** Settings → Games → "New versions of games": **Update automatically** (the default) or **Ask first** (game managers see "Update available" on Games and press Update). Either way an update installs between matches: a match already playing finishes on the version it started with (its players keep getting that version's files), and its lobby moves to the new version before its next match. An update that keeps the same version (the same version signed again) waits until no match uses that version. Game servers and referees of a version nobody uses any more stop; the next match starts the new build.
- **Roll backs:** a game is out of date when the store's version OR release differs from the installed one, never by comparing versions, so a lower version the store calls current (a roll back) installs like any update.
- **Caches:** each install has a build tag (`build` on `GET /api/games` and on the play address). The apps add it to the game's address and to game pictures, so a browser, the desktop app or the Android app's web view never shows an old build from its cache. The desktop app's cached native builds (and player-hosted server builds) remember which signed manifest they were made from: an update starts a fresh copy, and files an older build left behind are removed.
- API (signed in): `POST /api/games/updates/check` (`{"soft": true}` from the Games page; without it, managers only), `GET /api/games/updates` (managers), `POST /api/games/updates/{package}/apply` (managers), `POST /api/games/updates/{package}/rating-ok` (admins).

## 7. Native builds in the desktop app (built)

A game package can carry a client build per platform next to its web build:

```json
"client": {
  "web": "client/web/index.html",
  "windows-x64": "client/windows/Chess.exe",
  "macos": "client/macos/Chess.zip",
  "linux-x64": "client/linux/chess"
}
```


```json
"client": {
  "web": "client/web/index.html",
  "windows-x64": "client/windows/Chess.exe",
  "macos": "client/macos/Chess.zip",
  "linux-x64": "client/linux/chess"
}
```

- Each build is its entry's folder (files beside the entry, like a `.pck`, belong to it). `macos` is one universal `.app`, zipped. The old form (`"client": {"web": ...}` or a bare path) still works.
- The store hashes every build's files into the signed manifest (`client_builds`: entry, folder, and a SHA-256 per file). An upload whose listed builds are missing is refused.
- The Llamble server hands each device only the build it asks for (`POST /api/games/play/{id}?platform=linux-x64` gives a token that reads that build's folder and the signed manifest, nothing else). Browsers and Android always get the web build.
- The desktop app runs its platform's build when there is one, with no prompt, else the web build. It downloads the build from its own Llamble server, checks the store's signature on the manifest (with the store's key built into the app, never a key the server sends), that the manifest is for that package and version, and every file's hash, before it runs anything. Builds are cached per package version and checked again at every launch; a game update (even the same version signed again) starts a fresh copy (§6.1).
- Launch: `-- --llamble-session=<base64 JSON {game, lobby?, intro_seen?, intro_off?, watch?, display}>`. `display` is `window` (in the Llamble window: `--wid <the window's handle>`, on Linux also `--display-driver x11`; the app places the game's window over its game area, since a window started with `--wid` can't move itself), `own` (macOS: the game keeps its own window and places it over the game area itself) or `fullscreen` (the person's "Start games full screen" setting: `--fullscreen`, no `--wid`).
- Bridge: stdout lines `LLAMBLE:{json}` carry exactly what the web frame posts; stdin gets the same JSON lines the frame receives (hello first). Extra messages for native builds: the game sends `{"op": "window", "handle": "<native window handle>"}` (the app places that window); the app sends `{"op": "area", "x", "y", "w", "h", "scale", "shown"}` (physical pixels, relative to the Llamble window's content; screen pixels on macOS) at launch and whenever the game area moves, resizes, hides or shows.
- Full screen (web and native): the game sends `{"op": "fullscreen", "on": true}`; the app decides and answers `{"op": "fullscreen", "on": ...}`.
- If the game's process ends mid-match it counts as a disconnect: the lobby and the seat wait through the server's grace period, and opening the game again picks up where it was.


- Only the Windows desktop app is released today, so in practice that means Windows builds.
- **Planned:** a launch-only path for games that keep their own launcher and multiplayer (no Llamble SDK), join and invite hooks for such games, per-chunk downloads for very large games, and engine plugins for Unreal and Unity.

## 8. Web games and the frame (built)

- The app loads a web game from its own Llamble with a short-lived play token (`POST /api/games/play/{id}` gives the address). The token reads only that game's files.
- The frame is `sandbox="allow-scripts allow-pointer-lock"`, with no `allow-same-origin`. So the game has its own opaque origin: it can't read the app's storage or tokens, can't call Llamble's API as the person, and can't navigate the app.
- The game talks to the app only through `postMessage`, with the messages in the SDK.
- **Planned:** a Content-Security-Policy on game files so a web game can reach only its own files.

## 9. Kids (built)

- Every game has a rating. A game above the Llamble's highest allowed rating, or above a kid's limit set by their guardian, doesn't show and can't start.
- Kids join lobbies like anyone else. A kid can host a player-hosted match only when a parent allows it.
- Quiet hours keep kids out of game voice.
- Kids have no store accounts. Getting a game needs a parent to buy or gift it.
- **Planned:** a guardian's explicit OK before a kid can play a game with a native build.

## 10. Native game safety (partly built)

A native program can't be sandboxed the way a web game is: it can reach the PC like any program you install. A publisher's signature proves where a build came from; it doesn't make the program harmless.

**Built:**
- The desktop app downloads a native build only from its own Llamble. It checks the store's signature on the manifest against the store's key built into the app (not one a server hands it), that the manifest is for that package and version, and every file's SHA-256, before it runs anything. It checks again at every launch.
- Game servers, referees and app servers run on the Llamble with an empty environment (only `TMPDIR`, a scratch folder of their own), in their package's folder, and with no network access.
- On a Linux Llamble (the Docker image included) each one is locked in with Landlock and a seccomp filter: it can read only its own package and the system's libraries, write only its scratch folder (and an app its own data folder), and can't open network sockets, signal Llamble or read Llamble's memory. Llamble's database, keys, uploads and other packages' files are out of its reach. Needs Linux 5.13 or newer with Landlock turned on; where it's missing, admins see "Files not locked on this system" in Settings → Games.
- On the Windows server each one runs in an AppContainer with no capabilities: it can read its own package (and what Windows lets every app read, like its own system folders), write only its scratch folder (`TEMP`/`TMP`/`TMPDIR`) and an app its own data folder, and has no network, loopback included. Llamble's data in %LOCALAPPDATA% is out of its reach. If the AppContainer can't be made, the program isn't started. Every Windows build checks this before it ships (`llamble-server sandbox-selftest`).

**Planned:**
- Verified publisher accounts and Authenticode-signed executables, checked at install and launch.
- An automated malware scan and review before a native build is listed, and again for every update.
- An install notice: "This is a full program. It can access your computer like any app you install."
- A per-Llamble switch for native builds, and a guardian's OK for kids (§9).
- Running game servers as their own user with access to their own files only.
- A documented threat model for native games and for player-hosted servers.

## 11. Planned, not built

- **Show tickets and guest passes:** a temporary pass to one show for people without an account. Free tickets first; paid tickets later through the Llamble Store, which would sell and sign them so a Llamble can check them offline. Nothing is built yet.
- macOS and Linux desktop apps.
- A UDP relay for real-time and native games.
- Moving and exporting progress between Llambles.
- Launch tickets for player-hosted matches (`hostlink::launch_ticket` and the app's `checkTicket` are where they go).

## 12. Naming

Call these **Games** in the app. Use "Quick match", "Host a lobby" and "Launch game" on a game's page, and avoid other products' terms for in-chat games.
