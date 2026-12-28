import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  deleteInTurn,
  parseStringList,
  parseWebScope,
  recordedKey,
  scriptResult,
  searchByImage,
  sendClipText,
  shortcutKey,
  tabIndex,
  withoutClips,
} from "../../src/palette.ts";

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
// A delete that fails half way still reports the clips that went before it.
const failing = async (id) => {
  if (id === 2) throw "locked";
};
assert.deepEqual(await deleteInTurn([1, 2, 3], failing), { gone: [1], error: "locked" });
assert.deepEqual(await deleteInTurn([1, 3], failing), { gone: [1, 3], error: null });

// A class that turns right to left for its ellipsis must isolate the path in
// it, or a Hebrew folder lands on the wrong side and "/" at the far end.
const read = (file) => readFileSync(new URL(`../../src/${file}`, import.meta.url), "utf8");
const rtl = [...read("App.css").matchAll(/^\.([\w-]+) \{[^}]*direction: rtl;/gm)].map((m) => m[1]);
assert.deepEqual(rtl, ["pv-ws-target", "folder-path"]);
const spans = [...(read("App.tsx") + read("PreviewWindow.tsx")).matchAll(/className="([^"]*)"[^>]*>(?=\s*(<bdi dir="ltr">)?)/g)].filter((m) =>
  m[1].split(" ").some((name) => rtl.includes(name)),
);
assert.equal(spans.length, 6);
for (const [span, , bdi] of spans) assert.ok(bdi, span);

// An image query drops the text results before it asks, so a slow or failed
// search leaves nothing unrelated to open.
const imageRun = async (search, { again = false, live = true } = {}) => {
  let list = ["text result"];
  let during;
  let error = null;
  await searchByImage({
    search: () => {
      during = list;
      return search();
    },
    again,
    live: () => live,
    clear: () => (list = []),
    show: (hits) => (list = hits),
    fail: (e) => (error = e),
  });
  return { during, list, error };
};
const found = async () => ["photo"];
const notReady = async () => Promise.reject("not ready");
assert.deepEqual(await imageRun(found), { during: [], list: ["photo"], error: null });
assert.deepEqual(await imageRun(notReady), { during: [], list: [], error: "not ready" });
assert.deepEqual(await imageRun(found, { live: false }), { during: [], list: [], error: null });
// the same image asked again keeps its rows meanwhile
assert.deepEqual((await imageRun(found, { again: true })).during, ["text result"]);

// A script's full output replaces the list only if the user is still there.
assert.equal(scriptResult("fullOutput", true, true), "output");
assert.equal(scriptResult("fullOutput", false, true), "output");
assert.equal(scriptResult("fullOutput", true, false), "done");
assert.equal(scriptResult("fullOutput", false, false), "error");
for (const same of [true, false]) {
  assert.equal(scriptResult("compact", true, same), "line");
  assert.equal(scriptResult("silent", true, same), null);
  assert.equal(scriptResult("silent", false, same), "error");
}

// Damaged or non-array saved tab lists (e.g. from a hand-edited or corrupted
// settings import) must fall back to empty rather than crashing startup.
for (const bad of [null, "", "{", "{}", "null", "123", "true", '"local"']) {
  assert.deepEqual(parseStringList(bad), []);
}
assert.deepEqual(parseStringList('["local", 42, null, "clips"]'), ["local", "clips"]);
assert.deepEqual(parseStringList('["web", "stars"]'), ["web", "stars"]);

// Saved web scope falls back to "all" when damaged.
assert.equal(parseWebScope("all"), "all");
assert.equal(parseWebScope("bookmarks"), "bookmarks");
assert.equal(parseWebScope("history"), "history");
for (const bad of [null, "", "bogus", "{}"]) {
  assert.equal(parseWebScope(bad), "all");
}
