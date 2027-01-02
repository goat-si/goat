// Runs beside the page that GOAT puts around an app, which has no script of its own. The app is in a sandboxed frame there
// and gets none of this. The first hello of that frame is the one of its first document, before any script of the app.
const { ipcRenderer } = require("electron") as typeof import("electron");
const { APP_PAGE_EDGE, APP_PAGE_HELLO, APP_PAGE_SCHEME, APP_PAGE_TAB_IN } = require("./channels.ts") as typeof import("./channels.ts");

// The app in the frame is light or dark as the element around it, like in an iframe of GOAT's window.
ipcRenderer.on(APP_PAGE_SCHEME, (_event, scheme: "light" | "dark") => { document.documentElement.style.colorScheme = scheme; });

let decided = false;
window.addEventListener("message", (event) => {
  const frame = document.querySelector("iframe");
  const data = event.data as { readonly type?: unknown; readonly bridges?: unknown } | null;
  if (decided || !frame || event.source !== frame.contentWindow || event.origin !== "null" || data?.type !== "goat.bridge.hello") return;
  decided = true;
  const bridges = Array.isArray(data.bridges) ? data.bridges.filter((name) => typeof name === "string") : [];
  ipcRenderer.postMessage(APP_PAGE_HELLO, { bridges }, event.ports.slice(0, 2));
});

// The two elements beside the frame are where Tab enters and leaves the app.
let entering = false;
const edge = (id: string) => document.getElementById(id);
ipcRenderer.on(APP_PAGE_TAB_IN, (_event, backward: boolean) => {
  entering = true;
  edge(backward ? "end" : "start")?.focus();
  entering = false;
  ipcRenderer.send(APP_PAGE_EDGE, { way: "in", backward });
});
window.addEventListener("focusin", (event) => {
  const id = (event.target as Element | null)?.id;
  if (!entering && event.isTrusted && (id === "start" || id === "end")) ipcRenderer.send(APP_PAGE_EDGE, { way: "out", backward: id === "start" });
});
