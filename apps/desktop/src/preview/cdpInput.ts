// The keys and presses that automation sends over CDP, told apart from those of this computer's keyboard and mouse. A <webview>
// never reports such keys, but the page of a popup or of an app shows its before-input-event raw key presses and every release,
// and its before-mouse-event everything. Electron calls the listener before sendCommand returns, so nothing of the person can
// come in between.
type Contents = Pick<Electron.WebContents, "id" | "debugger" | "getType">;

/** An event that main raises on a page for input it knows to be the person's, also in the middle of a step of an agent. */
export const PERSON_ACTS = "goat2-person-acts" as never;

let sendingTo: number | undefined;

/** Whether the input that Electron tells of now is one of CDP. */
export const isInputOverCdp = (contents: Pick<Electron.WebContents, "id">): boolean => sendingTo === contents.id;

export function debuggerThatMarksInput(contents: Contents): Electron.Debugger {
  const real = contents.debugger;
  if (contents.getType?.() === "webview") return real;
  const sendCommand: Electron.Debugger["sendCommand"] = (method, ...rest) => {
    if (method !== "Input.dispatchKeyEvent" && method !== "Input.dispatchMouseEvent") return real.sendCommand(method, ...rest);
    const outer = sendingTo;
    sendingTo = contents.id;
    try {
      return real.sendCommand(method, ...rest);
    } finally {
      sendingTo = outer;
    }
  };
  return new Proxy(real, {
    get(target, name) {
      if (name === "sendCommand") return sendCommand;
      const value: unknown = Reflect.get(target, name, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
}
