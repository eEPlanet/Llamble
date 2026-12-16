const test = require("node:test");
const assert = require("node:assert");
const { pickFeed, compare } = require("./updatefeed.cjs");

test("compares versions as numbers", () => {
  assert.ok(compare("0.2.100", "0.2.99") > 0);
  assert.ok(compare("0.2.9", "0.2.10") < 0);
  assert.strictEqual(compare("0.2.84", "0.2.84"), 0);
});

test("stable by default", () => {
  assert.deepStrictEqual(pickFeed({ mine: "0.2.83" }), { provider: "github", prerelease: false });
  assert.deepStrictEqual(pickFeed({ mine: "0.2.83", server: "0.2.83" }), { provider: "github", prerelease: false });
});

test("follows a server on a newer (test) build, exactly that build", () => {
  assert.deepStrictEqual(pickFeed({ mine: "0.2.83", server: "0.2.86" }), {
    provider: "generic",
    url: "https://github.com/eEPlanet/Llamble/releases/download/v0.2.86",
    version: "0.2.86",
  });
});

test("never follows a server backwards", () => {
  assert.deepStrictEqual(pickFeed({ mine: "0.2.90", server: "0.2.86" }), { provider: "github", prerelease: false });
});

test("a server can only name a version, not a place", () => {
  for (const bad of ["0.2.86/../../evil", "../x", "0.2.86?x=1", "", "0.0.0.1", "v0.2.86", "0.2.86 ", "1.2"]) {
    assert.deepStrictEqual(pickFeed({ mine: "0.2.83", server: bad }), { provider: "github", prerelease: false }, bad);
  }
});

test("test builds switch: newest release, test builds included", () => {
  assert.deepStrictEqual(pickFeed({ mine: "0.2.83", testBuilds: true }), { provider: "github", prerelease: true });
  assert.deepStrictEqual(pickFeed({ mine: "0.2.83", server: "0.2.86", testBuilds: true }), { provider: "github", prerelease: true });
});
