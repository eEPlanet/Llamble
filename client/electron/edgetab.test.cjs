// node --test electron/edgetab.test.cjs
const test = require("node:test");
const assert = require("node:assert");
const { step, page, W, DWELL, LINGER } = require("./edgetab.cjs");

const area = { x: 0, y: 0, width: 1920, height: 1080 };
const off = { at: 0, shown: false, leftAt: 0, rect: null };
const run = (moves, wanted = true, a = area) => {
  let st = off;
  // times count from 1000 (Date.now() is never 0)
  for (const [x, y, t] of moves) st = step(st, { wanted, cursor: { x, y }, area: a, now: 1000 + t });
  return st;
};

test("nothing while no full-screen game runs", () => {
  assert.equal(run([[960, 0, 0], [960, 0, 1000]], false).shown, false);
});

test("the mouse held against the top edge brings the tab, centered at the top", () => {
  const st = run([[960, 0, 0], [960, 0, DWELL]]);
  assert.equal(st.shown, true);
  assert.deepEqual(st.rect, { x: (1920 - W) / 2, y: 0, width: W, height: 36 });
});

test("a cursor flicking past the edge doesn't", () => {
  assert.equal(run([[960, 0, 0], [960, 300, 60], [960, 300, 400]]).shown, false);
  assert.equal(run([[960, 0, 0], [960, 0, DWELL - 1]]).shown, false);
});

test("it stays while the mouse moves down onto it, then goes a while after it leaves", () => {
  const up = [[960, 0, 0], [960, 0, DWELL]];
  assert.equal(run([...up, [970, 20, DWELL + 100]]).shown, true);
  assert.equal(run([...up, [960, 600, DWELL + 100]]).shown, true);
  assert.equal(run([...up, [960, 600, DWELL + 100], [960, 600, DWELL + 100 + LINGER]]).shown, false);
  // coming back in time keeps it
  assert.equal(run([...up, [960, 600, DWELL + 100], [960, 10, DWELL + 900], [960, 10, DWELL + 100 + LINGER + 500]]).shown, true);
});

test("on a second screen the tab goes at that screen's top", () => {
  const right = { x: 1920, y: -200, width: 2560, height: 1440 };
  const st = run([[3000, -200, 0], [3000, -199, DWELL]], true, right);
  assert.equal(st.shown, true);
  assert.equal(st.rect.x, 1920 + (2560 - W) / 2);
  assert.equal(st.rect.y, -200);
  // the top of another screen isn't this one's edge
  assert.equal(run([[100, 0, 0], [100, 0, DWELL]], true, right).shown, false);
});

test("the tab names the Llamble key, and nothing else gets into the page", () => {
  assert.match(page("Shift+F1"), /Llamble <span class="k">Shift\+F1<\/span>/);
  assert.doesNotMatch(page("<script>x</script>"), /<script>/);
  assert.doesNotMatch(page(""), /class="k"/);
});
