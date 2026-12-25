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
