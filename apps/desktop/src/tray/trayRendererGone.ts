// In-app routing also fires did-start-loading. The surviving document won't publish a new menu.
interface RendererContents {
  on(event: "did-navigate" | "render-process-gone", listener: () => void): unknown;
  once(event: "destroyed", listener: () => void): unknown;
}

export function onTrayRendererGone(contents: RendererContents, gone: () => void): void {
  contents.on("did-navigate", gone);
  contents.on("render-process-gone", gone);
  contents.once("destroyed", gone);
}
