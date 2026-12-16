// The Llamble Store's public key: the only key a native game or game server must be signed with
// before the desktop app runs it on this PC. It's built into the app, never taken from the
// Llamble server it's connected to, so a server can't hand over its own key and get any program
// run as a "game" (security review H1). It's the PUBLIC half: it can check signatures, not make
// them; the private half never leaves the Store.
// A new key goes in next to the old one (both trusted) until every game is re-signed.
const STORE_KEYS = [
  // store.llamble.com, from https://store.llamble.com/api/public-key
  "y5fwf1QoA5UFpf4Zwjw/UGIzSp3k+GwaInB2HHGwj5I=",
];

/** The keys games are checked with. LLAMBLE_TRUST_STORE_KEY (comma separated) adds keys for a
 *  test store; setting it needs control of the PC already. */
function trustedKeys() {
  const extra = String(process.env.LLAMBLE_TRUST_STORE_KEY || "")
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean);
  return [...STORE_KEYS, ...extra];
}

module.exports = { trustedKeys, STORE_KEYS };
