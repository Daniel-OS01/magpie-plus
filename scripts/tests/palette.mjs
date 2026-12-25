import assert from "node:assert/strict";
import { recordedKey, sendClipText, shortcutKey, tabIndex, withoutClips } from "../../src/palette.ts";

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
  ["[", "]", "BracketLeft", "ctrl"],
  ["]", "[", "BracketRight", "ctrl"],
  ["[", "[", "BracketLeft", "ctrl"],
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

// A range of only image clips must not reach the clipboard.
const image = { kind: "clip", clip_kind: "image", content: "" };
const clip = (content) => ({ kind: "clip", clip_kind: "text", content });
const sent = [];
assert.equal(sendClipText([image, image], (text) => sent.push(text)), false);
assert.deepEqual(sent, []);
assert.equal(sendClipText([clip("a"), image, clip("b")], (text) => sent.push(text)), true);
assert.deepEqual(sent, ["a\nb"]);

// An image query opens Local Files wherever the user moved that tab.
assert.equal(tabIndex([{ id: "clips" }, { id: "local" }], "local"), 1);
assert.equal(tabIndex([{ id: "clips" }], "local"), 0);

// Deleting a clip twice hides that clip only, also in a list that changed.
const rows = [{ kind: "clip", id: 1 }, { kind: "clip", id: 2 }, { kind: "file", id: 1 }];
const once = withoutClips(rows, [1]);
assert.deepEqual(once, rows.slice(1));
assert.deepEqual(withoutClips(once, [1]), once);
