import test from "node:test";
import assert from "node:assert/strict";
import { distanceVolume, postFailure, townArea, townDoors, townMessage, townPost, townSpaces, townText, townTopic } from "../src/townlogic.ts";

const ch = (id, kind, position, parent_id = null, extra = {}) => ({ id, kind, name: id, position, parent_id, ...extra });
const opts = (o = {}) => ({ hidden: [], unread: () => false, people: () => 0, canPost: true, games: false, ...o });

test("the town gets the server's spaces in the flat app's order, and only the kinds it shows", () => {
  const list = townSpaces(
    [ch("v", "voice", 2), ch("t", "text", 1, "cat", { topic: "hi" }), ch("cat", "category", 0), ch("dm", "dm", 0), ch("app", "app", 3), ch("g", "game", 4), ch("town", "space_type", 5), ch("f", "forum", 6), ch("w", "watch", 7), ch("s", "stage", 8)],
    opts({ unread: (id) => id === "t", people: (id) => (id === "v" ? 3 : 0) }),
  );
  assert.deepEqual(list.map((s) => s.id), ["cat", "t", "v", "f", "w", "s"]);
  assert.deepEqual(list[1], { id: "t", kind: "text", name: "t", position: 1, parent: "cat", topic: "hi", can_post: true, unread: true });
  assert.equal(list[2].people, 3);
  assert.equal(list[2].can_post, undefined, "only chat and forums are posted in");
  assert.equal(list[3].unread, undefined);
});

test("someone who can't send gets can_post false, hidden spaces are marked, Games is one entry at the end", () => {
  const list = townSpaces([ch("t", "text", 0), ch("f", "forum", 1)], opts({ canPost: false, hidden: ["f"], games: true }));
  assert.equal(list[0].can_post, false);
  assert.equal(list[1].hidden, true);
  assert.equal(list[0].hidden, undefined);
  assert.deepEqual(list[2], { id: "games", kind: "games", name: "Games", position: 1e6, parent: null });
});

const author = { id: "u1", username: "ava", display_name: "Ava" };

test("a message for a wall: seconds, reply and edited marks, and a line for what a wall can't show", () => {
  assert.deepEqual(townMessage({ id: "m1", author, content: "hello", created_at: 1764700000123 }), { id: "m1", author: { user: "u1", name: "Ava" }, text: "hello", at: 1764700000 });
  const m = townMessage({ id: "m2", author: { id: "u2", username: "leo" }, content: "look", created_at: 1000, edited_at: 2000, reply_to: { id: "m1" }, attachments: [{ name: "cat.png" }] });
  assert.deepEqual(m, { id: "m2", author: { user: "u2", name: "leo" }, text: "look\n[file: cat.png]", at: 1, reply_to: "m1", edited: true });
  assert.equal(townText({ id: "m3", author, content: "", created_at: 0, voice: {}, attachments: [{ name: "rec.webm" }] }), "[voice message]");
});

test("a forum topic is a book and its posts are pages", () => {
  const card = { id: "p1", author, content: "The park needs a pool.", created_at: 5000, forum: { thread_id: null, title: "A pool in the park", tags: ["ideas"] }, reply_count: 3, last_activity: 9000 };
  assert.deepEqual(townTopic(card), { id: "p1", title: "A pool in the park", author: { user: "u1", name: "Ava" }, replies: 3, last_at: 9, tags: ["ideas"] });
  assert.deepEqual(townPost(card), { id: "p1", author: { user: "u1", name: "Ava" }, text: "The park needs a pool.", at: 5 });
  assert.equal(townTopic({ id: "p2", author, content: "", created_at: 0 }).title, "Untitled");
});

test("arcade doors: only this server's games, yours first then the busiest, green yellow red", () => {
  const l = (id, players, slots_free, extra = {}) => ({ id, game_name: id.toUpperCase(), players, slots_free, origin: { guild: "g1" }, ...extra });
  const doors = townDoors([l("open", 1, 5), l("full", 2, 0, { status: { line: "White to move" } }), l("fill", 3, 3), l("other", 9, 0, { origin: { guild: "g2" } }), l("mine", 1, 3, { mine: true }), l("dm", 1, 1, { origin: { guild: null } })], "g1");
  assert.deepEqual(doors.map((d) => [d.lobby, d.state]), [["mine", "open"], ["fill", "filling"], ["full", "full"], ["open", "open"]]);
  assert.deepEqual(doors[2], { lobby: "full", name: "FULL", state: "full", inside: 2, watching: 0, layout: "1v1", slots: 2, score: "White to move" });
  assert.equal(doors[0].friends, true);
  assert.equal(doors[1].layout, "ffa");
});

test("why a post failed, in the protocol's words", () => {
  assert.equal(postFailure(403, "You can't send messages here").code, "no_permission");
  assert.equal(postFailure(404, "not found").message, "You can't post there.");
  assert.equal(postFailure(429, "Slow mode: wait 4 s").code, "slow_mode");
  assert.equal(postFailure(400, "That message is too long").code, "too_long");
  assert.deepEqual(postFailure(0, ""), { code: "failed", message: "That didn't send." });
});

test("areas: a voice room of the server, a place of the town's own, or nowhere", () => {
  assert.deepEqual(townArea("space:abc"), { kind: "room", room: "abc" });
  assert.deepEqual(townArea("town:plaza"), { kind: "town", area: "town:plaza" });
  assert.deepEqual(townArea(null), { kind: "none" });
  assert.deepEqual(townArea("space:"), { kind: "town", area: "space:" });
});

test("quieter with distance: full within 3 m, silent by 20 m", () => {
  assert.equal(distanceVolume(0), 1);
  assert.equal(distanceVolume(3), 1);
  assert.equal(distanceVolume(11.5), 0.5);
  assert.equal(distanceVolume(20), 0);
  assert.equal(distanceVolume(400), 0);
  assert.equal(distanceVolume(NaN), 0);
});
