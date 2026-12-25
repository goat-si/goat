// When a window's page is gone for the menu bar item: a new document replaced it, its process died, or its contents were
// destroyed. did-start-loading also fires for a page change inside the app (the web app's router), after which the page
// lives on and sends no new menu, so it is not a sign that the page is gone (mainIpcHandlers.ts trackRendererLifecycle).
interface RendererContents {
  on(event: "did-navigate" | "render-process-gone", listener: () => void): unknown;
  once(event: "destroyed", listener: () => void): unknown;
}

export function onTrayRendererGone(contents: RendererContents, gone: () => void): void {
  contents.on("did-navigate", gone);
  contents.on("render-process-gone", gone);
  contents.once("destroyed", gone);
}
