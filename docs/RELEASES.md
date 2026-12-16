# Releases: test builds and stable

Llamble has two channels.

**During the beta, every build that passes is promoted to stable by itself**, so pushes reach everyone right away, as before. The last job of `build.yml` does it. To switch to promoting by hand (after the beta), set the repository variable `AUTO_PROMOTE` to `false` (GitHub → Settings → Secrets and variables → Actions → Variables). Everything below about test builds then applies.

| | Test builds (edge) | Stable |
|---|---|---|
| Made by | every push to `main`, automatically (`build.yml`) | a person running **Promote to stable** (`promote.yml`) |
| Server image | `ghcr.io/eeplanet/llamble:edge` and `:0.2.N` | `ghcr.io/eeplanet/llamble:latest` and `:stable` |
| GitHub release | `v0.2.N`, marked **Pre-release** | the same `v0.2.N`, now marked **Latest** |
| Windows and Android apps | apps whose server runs it, or with **Get test builds** on | everyone else's, by themselves |
| Windows server | download by hand from the pre-release | download from the latest release |
| Website and download links | not shown | shown |
| Who should use it | the people testing that build | everyone |

## How testers get test builds

- **Run the Llamble server on `:edge`.** Change the image line to `ghcr.io/eeplanet/llamble:edge` (TrueNAS: Apps → Llamble → Edit → the YAML; compose: edit the file, then `docker compose pull && docker compose up -d`). The server updates to each test build when you update it. **The Windows and Android apps of everyone on that server follow it**: when the server runs a newer build than the app, the app updates to exactly that build from its GitHub pre-release. Nobody has to change a setting, and people on other servers aren't affected.
- **Get test builds** (Settings → About, in the Windows and Android apps): that one app takes every test build as soon as it's out, whatever its server runs.
- Going back to stable: switch the server back to `:latest` and turn the switch off. Apps never go backwards, so they stay on the test build until stable passes it at the next promote.

Promoting never rebuilds anything: the stable release is exactly the files and image that were tested.

## Why it works

Everything that updates people follows GitHub's **releases/latest**, which never points at a pre-release or a draft:
- the Windows app (electron-updater with the GitHub provider, `allowPrerelease` off because versions are plain `0.2.N`; `client/electron/updatefeed.cjs` picks the feed),
- the Android app (`Updater.java` reads `api.github.com/repos/eEPlanet/Llamble/releases/latest`),

unless the app's server runs a newer build (then the app takes exactly `v<that version>`, from the repo's own releases only; the server can only name a version number) or the person turned on Get test builds (then the newest release, test builds included).
- llamble.com's version line and download buttons, the README's Download link, and the server's "download the app" link.

Servers follow the `:latest` image tag, which only the promote workflow moves.

## Promote a build

1. Try the test build: run `:edge` on a test server (or pull `:0.2.N`) and install the Windows/Android apps from its pre-release.
2. GitHub → **Actions** → **Promote to stable** → **Run workflow**. Leave the version empty for the newest test build, or type one like `0.2.90`.
3. The workflow checks that the build of that commit finished green, that the release has all four downloads (`Llamble-Setup.exe`, `latest.yml`, `Llamble.apk`, `LlambleServer-Setup.exe`) and that it isn't older than today's stable. Then it tags the image `:latest` and `:stable` and makes the release **Latest**.
4. Windows apps pick it up within 4 hours (or at the next start), Android apps when they come to the front, servers at their next update.

The plan is a weekly promote during the public beta, plus a promote whenever a fix can't wait.

## Undo a bad release

Fix forward when you can: push the fix, let it build, promote it.

If you must go back, run **Promote to stable** with the older version and tick **Allow going back**. Know that:
- installed apps **won't** go back by themselves (they never downgrade), only new downloads get the older version;
- servers that already started the bad version may have upgraded their database, and an older server can fail on it. Tell admins to restore a backup or wait for the fix.

## Notes

- `Clean up old releases` (cleanup.yml) keeps the stable release and the newest test build, and deletes the rest.
- If a server runs a build that isn't on GitHub (still building, or someone's own build), apps stay where they are and the Windows app shows "Server is on test build 0.2.N". The web app is always the server's own.
- Builds made before this setup only have `:sha-…` image tags, so they can't be promoted. The first test build after it can.
