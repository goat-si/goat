import { createRoot } from "react-dom/client";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { noteBrowserOwner } from "../browser/personHold.ts";

/** Loaded in a separate iframe realm so the second card has its own ownership store. */
export function mountSecondWindow(threadId: string) {
  const root = createRoot(document.body);
  const card: PreviewCard = { id: "second", threadId, target: "second.test", thread: "Browse", status: "working", kind: "browser", image: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==" };
  root.render(<PreviewSessionCards cards={[card]} stopped={false} onStop={() => undefined} onTakeOver={() => undefined} onResume={() => undefined} />);
  return { noteBrowserOwner, close: () => root.unmount() };
}
