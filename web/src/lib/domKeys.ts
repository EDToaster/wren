/** Maps DOM `KeyboardEvent.code` values to HID keyboard usages (page 0x07). */
const MAP: Record<string, number> = {
  Enter: 0x28, Escape: 0x29, Backspace: 0x2a, Tab: 0x2b, Space: 0x2c,
  Minus: 0x2d, Equal: 0x2e, BracketLeft: 0x2f, BracketRight: 0x30, Backslash: 0x31,
  Semicolon: 0x33, Quote: 0x34, Backquote: 0x35, Comma: 0x36, Period: 0x37, Slash: 0x38,
  CapsLock: 0x39, PrintScreen: 0x46, ScrollLock: 0x47, Pause: 0x48, Insert: 0x49,
  Home: 0x4a, PageUp: 0x4b, Delete: 0x4c, End: 0x4d, PageDown: 0x4e,
  ArrowRight: 0x4f, ArrowLeft: 0x50, ArrowDown: 0x51, ArrowUp: 0x52, NumLock: 0x53,
  NumpadDivide: 0x54, NumpadMultiply: 0x55, NumpadSubtract: 0x56, NumpadAdd: 0x57,
  NumpadEnter: 0x58, NumpadDecimal: 0x63, IntlBackslash: 0x64, ContextMenu: 0x65, NumpadEqual: 0x67,
  IntlRo: 0x87, KanaMode: 0x88, IntlYen: 0x89, Convert: 0x8a, NonConvert: 0x8b,
  ControlLeft: 0xe0, ShiftLeft: 0xe1, AltLeft: 0xe2, MetaLeft: 0xe3,
  ControlRight: 0xe4, ShiftRight: 0xe5, AltRight: 0xe6, MetaRight: 0xe7,
  MediaPlayPause: 0x80cd, MediaTrackNext: 0x80b5, MediaTrackPrevious: 0x80b6, MediaStop: 0x80b7,
  AudioVolumeMute: 0x80e2, AudioVolumeUp: 0x80e9, AudioVolumeDown: 0x80ea,
};
for (let i = 0; i < 26; i++) MAP[`Key${String.fromCharCode(65 + i)}`] = 0x04 + i;
for (let d = 1; d <= 9; d++) MAP[`Digit${d}`] = 0x1d + d;
MAP.Digit0 = 0x27;
for (let f = 1; f <= 12; f++) MAP[`F${f}`] = 0x39 + f;
for (let f = 13; f <= 24; f++) MAP[`F${f}`] = 0x68 + (f - 13);
for (let d = 1; d <= 9; d++) MAP[`Numpad${d}`] = 0x58 + d;
MAP.Numpad0 = 0x62;

export function hidFromDomCode(code: string): number | undefined {
  return MAP[code];
}
