// Keydown events shaped like the end of a CJK IME composition (ui-state/ime.ts, issue 5566). macOS WebKit, Chromium and
// Electron report that Escape with isComposing, or with isComposing false and keyCode 229 (VK_PROCESSKEY). The keyCode
// is set on the event itself, as ui-state/ime.test.tsx does, so the test never depends on KeyboardEventInit support.
export type ImeEscapeShape = "keyCode229" | "isComposing";
export const IME_ESCAPE_SHAPES: readonly ImeEscapeShape[] = ["keyCode229", "isComposing"];

export function imeEscape(shape: ImeEscapeShape): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key: "Escape", isComposing: shape === "isComposing", bubbles: true, cancelable: true });
  if (shape === "keyCode229") Object.defineProperty(event, "keyCode", { value: 229, configurable: true });
  return event;
}

export function plainEscape(): KeyboardEvent {
  return new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
}
