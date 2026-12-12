// Run with: node --test src/lib/shortcuts.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { isLetter } from "./shortcuts.ts";

test("a letter shortcut works with Caps Lock on", () => {
	assert.equal(isLetter({ key: "c", shiftKey: false }, "c"), true);
	assert.equal(isLetter({ key: "C", shiftKey: false }, "c"), true);
});

test("Shift keeps doing what it did", () => {
	assert.equal(isLetter({ key: "C", shiftKey: true }, "c"), false);
	assert.equal(isLetter({ key: "c", shiftKey: true }, "c"), true); // Shift with Caps Lock
	assert.equal(isLetter({ key: "v", shiftKey: false }, "c"), false);
});
