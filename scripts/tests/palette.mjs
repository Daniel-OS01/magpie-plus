import assert from "node:assert/strict";
import { recordedKey, shortcutKey } from "../../src/palette.ts";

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

// The shortcut recorder names keys the global-hotkey crate can parse.
for (const [name, ...event] of [
  ["A", "ש", "KeyA", "alt"],
  ["Q", "/", "KeyQ", "alt"],
  ["'", ",", "Quote", "ctrl"],
  [",", "ת", "Comma", "ctrl"],
  ["1", "!", "Digit1", "ctrl", "shift"],
  ["/", "?", "Slash", "ctrl", "shift"],
  ["=", "+", "Equal", "ctrl", "shift"],
  ["NumpadAdd", "+", "NumpadAdd", "ctrl"],
  // unchanged: Latin letters, other Latin layouts, named keys
  ["A", "a", "KeyA", "alt"],
  ["A", "a", "KeyQ", "alt"],
  [",", ",", "KeyW", "alt"],
  ["-", "-", "Slash", "ctrl"],
  ["Space", " ", "Space", "alt"],
  ["F5", "F5", "F5"],
  ["ArrowUp", "ArrowUp", "ArrowUp", "ctrl"],
]) {
  assert.equal(recordedKey(press(...event)), name);
}
