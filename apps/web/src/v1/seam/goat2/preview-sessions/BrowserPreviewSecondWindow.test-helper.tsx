import { createRoot } from "react-dom/client";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { noteBrowserOwner } from "../browser/personHold.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import type { HostClient } from "../../../../host/client.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { Goat2BrowserHost } from "../browser/Goat2BrowserHost.tsx";

/** Loaded in a separate iframe realm so the second card has its own ownership store. */
export function mountSecondWindow(threadId: string, client: HostClient) {
  const root = createRoot(document.body);
  const card: PreviewCard = { id: "second", threadId, target: "second.test", thread: "Browse", status: "working", kind: "browser", image: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==" };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}><V1Boundary><PreviewSessionCards cards={[card]} stopped={false} onStop={() => undefined} onTakeOver={() => undefined} onResume={() => undefined} /></V1Boundary></HostProvider>);
  return { noteBrowserOwner, close: () => root.unmount() };
}

/** A real hosted browser card, with this iframe's own bridge and ownership store. */
export function mountSecondHostedWindow(threadId: string, client: HostClient) {
  const root = createRoot(document.body);
  const card: PreviewCard = { id: "second-hosted", threadId, tabId: "agent-tab", target: "second.test", thread: "Browse", status: "working", kind: "browser" };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
    <V1Boundary><Goat2BrowserHost /><div style={{ position: "relative", width: 500, height: 400 }}><PreviewSessionCards cards={[card]} stopped={false} onStop={() => undefined} onTakeOver={() => undefined} onResume={() => undefined} /></div></V1Boundary>
  </HostProvider>);
  return { close: () => root.unmount() };
}
