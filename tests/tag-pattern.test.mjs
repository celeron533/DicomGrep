import { strict as assert } from "node:assert";
import { test } from "node:test";
import { normalizeTagPattern } from "../ui/tagPattern.mjs";

test("normalizes tag patterns with or without commas and parentheses", () => {
  for (const text of ["(0010,0010)", "0010,0010", "00100010", "(00100010)"]) {
    assert.equal(normalizeTagPattern(text), "00100010");
  }
  for (const text of ["(0011,xx01)", "0011xx01", "(0011XX01)"]) {
    assert.equal(normalizeTagPattern(text), "0011xx01");
  }
});

test("rejects malformed tag patterns", () => {
  for (const text of ["001,00010", "(00100010", "00100010)", "0010,,0010", "0010001", "00100010x"]) {
    assert.equal(normalizeTagPattern(text), null);
  }
});
