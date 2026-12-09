import assert from "node:assert/strict";
import test from "node:test";
import { compareVersions } from "../ui/releaseVersion.mjs";

test("compares GitHub v-prefixed stable tags with app versions", () => {
  assert.equal(compareVersions("v2.0.1", "2.0.1"), 0);
  assert.equal(compareVersions("v2.0.2", "2.0.1"), 1);
  assert.equal(compareVersions("v2.0.9", "2.0.10"), -1);
});

test("applies semantic prerelease ordering to app versions", () => {
  assert.equal(compareVersions("2.1.0", "2.1.0-rc.1"), 1);
  assert.equal(compareVersions("2.1.0-rc.2", "2.1.0-rc.1"), 1);
  assert.equal(compareVersions("2.1.0-alpha", "2.1.0-1"), 1);
});

test("rejects malformed or non-semantic release tags", () => {
  assert.throws(() => compareVersions("v2.0", "2.0.1"), /Invalid release version/);
  assert.throws(() => compareVersions("v2.0.1-rc.01", "2.0.1"), /Invalid release version/);
  assert.throws(() => compareVersions("https://example.com", "2.0.1"), /Invalid release version/);
});
