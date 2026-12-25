import assert from "node:assert/strict";
import { shortcutKey } from "../../src/palette.ts";

const press = (key, code, ...mods) => ({
  key,
  code,
  ctrlKey: mods.includes("ctrl"),
  altKey: mods.includes("alt"),
  shiftKey: mods.includes("shift"),
  metaKey: mods.includes("meta"),
});

// Ctrl+C and Ctrl+P on a Hebrew layout.
assert.equal(shortcutKey(press("ב", "KeyC", "ctrl")), "c");
assert.equal(shortcutKey(press("פ", "KeyP", "meta")), "p");
// Dvorak keeps its own positions.
assert.equal(shortcutKey(press("j", "KeyC", "ctrl")), "j");
assert.equal(shortcutKey(press("c", "KeyI", "ctrl")), "c");
// Typing, AltGr and named keys are left alone.
assert.equal(shortcutKey(press("ב", "KeyC")), "ב");
assert.equal(shortcutKey(press("ć", "KeyC", "ctrl", "alt")), "ć");
assert.equal(shortcutKey(press("Enter", "Enter", "ctrl")), "Enter");
