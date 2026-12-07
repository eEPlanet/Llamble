// When to try a dropped connection again. Every reconnect (the gateway, voice rooms) waits a
// random time that grows with each failed try (exponential backoff with full jitter), so the
// phones and PCs that all lost the server in the same second (a restart for an update) don't
// all come back in the same second: a burst like that looks like an attack to some routers
// (CrowdSec's port-scan check banned the server for it). No DOM here, so it can be tested in node.

export type BackoffOptions = {
  /** the first try after a drop: a random moment in [firstMin, firstMax] ms */
  firstMin?: number;
  firstMax?: number;
  /** the longest wait between tries */
  cap?: number;
  /** the server said it's restarting: the first try is a random moment in [restartMin, restartMax] */
  restartMin?: number;
  restartMax?: number;
  /** the network came back or the app came on screen: a random moment in [0, soonMax] */
  soonMax?: number;
  /** a connection that stayed up this long counts as stable: the next drop starts over */
  stableMs?: number;
  random?: () => number;
};

export class Backoff {
  readonly firstMin: number;
  readonly firstMax: number;
  readonly cap: number;
  readonly restartMin: number;
  readonly restartMax: number;
  readonly soonMax: number;
  readonly stableMs: number;
  private random: () => number;
  /** failed tries since the last stable connection */
  attempt = 0;
  private openedAt = 0;

  constructor(o: BackoffOptions = {}) {
    this.firstMin = o.firstMin ?? 1000;
    this.firstMax = o.firstMax ?? 5000;
    this.cap = o.cap ?? 60_000;
    this.restartMin = o.restartMin ?? 2000;
    this.restartMax = o.restartMax ?? 15_000;
    this.soonMax = o.soonMax ?? 2000;
    this.stableMs = o.stableMs ?? 30_000;
    this.random = o.random ?? Math.random;
  }

  private between(lo: number, hi: number) {
    return Math.round(lo + this.random() * Math.max(0, hi - lo));
  }

  /** The upper end of the wait for the next try (it doubles each time, up to the cap). */
  ceiling(attempt = this.attempt) {
    return Math.min(this.cap, this.firstMax * 2 ** Math.min(attempt, 20));
  }

  /** The wait before try number `attempt` (0 = the first try after a drop), for callers that count tries themselves. */
  delayFor(attempt: number): number {
    return attempt <= 0 ? this.between(this.firstMin, this.firstMax) : this.between(this.firstMin, this.ceiling(attempt));
  }

  /** The connection dropped (or a try failed): how long to wait before the next try. */
  next(): number {
    this.closed();
    const d = this.delayFor(this.attempt);
    this.attempt++;
    return d;
  }

  /**
   * The server said it's restarting (an update). `hintMs` is the moment it picked for us, used
   * when it's in the restart range; otherwise a random one in that range.
   */
  restarting(hintMs?: number): number {
    this.closed();
    this.attempt = Math.max(this.attempt, 1);
    const h = Number(hintMs);
    if (Number.isFinite(h) && h >= this.restartMin && h <= this.restartMax) return Math.round(h);
    return this.between(this.restartMin, this.restartMax);
  }

  /** The network came back or the app came on screen: try soon (a little jitter, no backoff). */
  soon(): number {
    return this.between(0, this.soonMax);
  }

  /** Connected. The tries count starts over once it has stayed up for `stableMs`. */
  opened(now = Date.now()) {
    this.openedAt = now;
  }

  /** Disconnected (also called by next/restarting): a connection that was stable resets the count. */
  closed(now = Date.now()) {
    if (this.openedAt && now - this.openedAt >= this.stableMs) this.attempt = 0;
    this.openedAt = 0;
  }

  reset() {
    this.attempt = 0;
    this.openedAt = 0;
  }
}
