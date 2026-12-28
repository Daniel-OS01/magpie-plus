type KeyPress = Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">;

const LATIN = /^[a-z]$/i;

/// The key to match shortcuts on. Under Ctrl or Cmd a layout without Latin
/// letters (Hebrew: C types "ב") falls back to the physical key; a Latin
/// letter stays as typed, so Dvorak and AZERTY keep their own positions. Not
/// with Alt: AltGr arrives as Ctrl+Alt and types letters (Polish "ć").
export function shortcutKey(e: KeyPress): string {
  if (!(e.ctrlKey || e.metaKey) || e.altKey || LATIN.test(e.key)) return e.key;
  return /^Key([A-Z])$/.exec(e.code)?.[1].toLowerCase() ?? e.key;
}

/// Names the global-hotkey crate accepts for the punctuation keys.
const PUNCTUATION: Record<string, string> = {
  Backquote: "`",
  Backslash: "\\",
  BracketLeft: "[",
  BracketRight: "]",
  Comma: ",",
  Equal: "=",
  Minus: "-",
  Period: ".",
  Quote: "'",
  Semicolon: ";",
  Slash: "/",
};

/// Where the Hebrew layout types ASCII punctuation on another key's place.
const HEBREW: Record<string, string> = {
  KeyQ: "/",
  KeyW: "'",
  Quote: ",",
  Slash: ".",
  Backquote: ";",
  BracketLeft: "]",
  BracketRight: "[",
};

/// The key's name in a recorded global shortcut, one the backend can
/// register: the physical key wherever the character is not ("ש", "!").
export function recordedKey(e: KeyPress): string {
  if (LATIN.test(e.key)) return e.key.toUpperCase();
  if (e.key === " ") return "Space";
  if (e.key.length === 1 && /^Numpad(\d|Add|Decimal|Divide|Multiply|Subtract)$/.test(e.code)) return e.code;
  const digit = /^Digit(\d)$/.exec(e.code);
  if (digit) return digit[1];
  // punctuation of another Latin layout (Dvorak: W types ",") stays as typed
  const ascii = /^[!-~]$/.test(e.key) && HEBREW[e.code] !== e.key;
  const letter = /^Key([A-Z])$/.exec(e.code);
  if (letter) return ascii ? e.key : letter[1];
  return ascii && !e.shiftKey ? e.key : PUNCTUATION[e.code] ?? e.key;
}

/// Hands the text of a range of clips, one per line, to `send`. Image clips
/// have no text; with nothing to send it returns false, so an empty string
/// never replaces the clipboard.
export function sendClipText(
  range: { kind: string; clip_kind?: string; content?: string }[],
  send: (text: string) => void,
): boolean {
  const text = range
    .filter((r) => r.kind === "clip" && r.clip_kind !== "image")
    .map((r) => r.content)
    .join("\n");
  if (text) send(text);
  return text !== "";
}

/// Where a tab sits in the user's own order; the first tab when it is hidden.
export function tabIndex(tabs: { id: string }[], id: string): number {
  return Math.max(0, tabs.findIndex((tab) => tab.id === id));
}

/// The rows without the clips that were deleted. By id: other kinds of rows
/// number theirs from 1 too, and a position means another row by now.
export function withoutClips<T extends { kind: string; id?: string | number }>(rows: T[], ids: number[]): T[] {
  return rows.filter((r) => !(r.kind === "clip" && ids.includes(r.id as number)));
}

/// Deletes one after another up to the first failure. What went before it is
/// gone all the same, so the caller hears of both.
export async function deleteInTurn(
  ids: number[],
  del: (id: number) => Promise<unknown>,
): Promise<{ gone: number[]; error: unknown }> {
  const gone: number[] = [];
  try {
    for (const id of ids) {
      await del(id);
      gone.push(id);
    }
  } catch (e) {
    return { gone, error: e ?? "failed" };
  }
  return { gone, error: null };
}

/// Runs an image search. Rows of an earlier query go before it is asked, so
/// neither a slow answer nor a failure leaves them for Enter to open.
export async function searchByImage<T>(o: {
  search: () => Promise<T[]>;
  again: boolean;
  live: () => boolean;
  clear: () => void;
  show: (hits: T[]) => void;
  fail: (e: unknown) => void;
}): Promise<void> {
  if (!o.again) o.clear();
  try {
    const hits = await o.search();
    if (o.live()) o.show(hits);
  } catch (e) {
    if (o.live()) o.fail(e);
  }
}

/// How a finished script shows. Full output takes the list's place only in
/// the view it was started from (`sameView`); elsewhere a footer line does.
export function scriptResult(
  mode: "fullOutput" | "compact" | "silent",
  ok: boolean,
  sameView: boolean,
): "output" | "error" | "line" | "done" | null {
  if (mode === "fullOutput" && sameView) return "output";
  if (!ok) return "error";
  if (mode === "fullOutput") return "done";
  return mode === "compact" ? "line" : null;
}

/// Parse a JSON-encoded list of strings from localStorage (such as saved tab
/// order or hidden tabs). Damaged or non-array values fall back to empty
/// instead of throwing or returning a non-array at startup.
export function parseStringList(raw: string | null): string[] {
  if (!raw) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((x): x is string => typeof x === "string");
  } catch {
    return [];
  }
}

/// Validate a saved web scope preference from localStorage.
export function parseWebScope(raw: string | null): "all" | "bookmarks" | "history" {
  if (raw === "bookmarks" || raw === "history") return raw;
  return "all";
}
