# Llamble Play

Llamble Play is the site eE Planet runs for people who don't belong to any Llamble: games,
lobbies with voice, quick match and friends. It is the first part of the stranger network.

It is the same Llamble server image started with `LLAMBLE_PLAY=1`
(`deploy/truenas-play-compose.yaml` runs it beside your own Llamble for testing).

## What players get

- Sign-up for people 18 and over. Sign-ups start **closed**: only people with an invite from
  staff can make an account. The Master Admin opens them with `PUT /api/play/settings
  {"signups_open": true}`.
- Games, lobbies, quick match, lobby and game voice, friends (requests and invites, no messages).
- Block and Report on every other player's seat in a lobby, and on friends.

## What players don't get

Servers, DMs, parties, text chat (lobby chat included), files, pictures, profile text, forums,
shows, apps and the AI. The server refuses them with an allow-list (`server/src/play.rs`), so
anything added to Llamble later stays closed on Play until someone opens it on purpose.

## Safety

- Names go through a filter (slurs, sexual words, contact apps, pretending to be staff).
- At most `LLAMBLE_PLAY_SIGNUPS_PER_DAY` (default 3) new accounts per address a day.
- Every player counts as a stranger: player-hosted matches always go through the relay, so no
  player sees another's home IP address.
- Staff ban with `POST /api/play/bans/{user_id} {"reason": "..."}`: the account is signed out
  everywhere, leaves its lobby, can't sign in, and its sign-up address can't make accounts for
  `LLAMBLE_PLAY_IP_BAN_DAYS` (default 30). `DELETE` lifts it, `GET /api/play/bans` lists them.
- Staff (admins) see the normal Llamble app, with reports under Settings.

## Settings

| Variable | Default | What it does |
| --- | --- | --- |
| `LLAMBLE_PLAY` | off | `1` makes this Llamble Llamble Play |
| `LLAMBLE_PLAY_SIGNUPS_PER_DAY` | 3 | new accounts per address a day |
| `LLAMBLE_PLAY_IP_BAN_DAYS` | 30 | how long a banned account's address can't sign up |
| `LLAMBLE_VOICE_TCP_PORT` / `LLAMBLE_VOICE_UDP_PORT` | 7881 / 7882 | voice ports, for a second Llamble on the same machine |

The site's address is the normal public address setting, and games come from the store the site
is linked to, so both can move to other machines without changes here.

## Not built yet

Voice clips with reports, a staff page for bans, a switch in the app for opening sign-ups,
letting other Llambles fill quick matches from Play, and a Llamble Play desktop download.
