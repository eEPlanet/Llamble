// Where the desktop app looks for its next version (see docs/RELEASES.md).
//  - Stable (the default): GitHub's latest release, which skips test builds.
//  - "Get test builds" switched on: the newest release, test builds included.
//  - The Llamble server it's connected to runs a newer build than the app (a server on the
//    :edge image): exactly that build, so testers on a test server get the matching app without
//    doing anything. Only eEPlanet's own GitHub releases are ever used; the server only names a
//    version number, and the app never goes backwards.
const REPO = "eEPlanet/Llamble";
const VERSION = /^\d{1,4}\.\d{1,4}\.\d{1,6}$/;

/** 0.2.89 vs 0.2.90: >0 if a is newer */
function compare(a, b) {
  const pa = String(a).split(".").map(Number);
  const pb = String(b).split(".").map(Number);
  for (let i = 0; i < 3; i++) if ((pa[i] || 0) !== (pb[i] || 0)) return (pa[i] || 0) - (pb[i] || 0);
  return 0;
}

/**
 * @param {{ mine: string, server?: string, testBuilds?: boolean }} o
 * @returns {{ provider: "generic", url: string, version: string } | { provider: "github", prerelease: boolean }}
 */
function pickFeed({ mine, server, testBuilds }) {
  // with test builds on, the newest release is at least as new as any server's build
  if (testBuilds) return { provider: "github", prerelease: true };
  if (server && VERSION.test(server) && VERSION.test(mine) && compare(server, mine) > 0) {
    return { provider: "generic", url: `https://github.com/${REPO}/releases/download/v${server}`, version: server };
  }
  return { provider: "github", prerelease: false };
}

module.exports = { pickFeed, compare, REPO };
