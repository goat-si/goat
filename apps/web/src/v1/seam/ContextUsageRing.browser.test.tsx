import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { ContextUsageRing } from "../../threads/ContextUsageRing.tsx";

it("keeps the composer footer and input position fixed when usage updates and the popover opens", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const render = (used: number) => <div style={{ width: 480 }}><div data-editor style={{ height: 80 }}>Composer</div><div data-footer style={{ display: "flex", alignItems: "center" }}><ContextUsageRing usage={{ usedTokens: used, maxTokens: 100 }} onCompact={() => {}} /></div></div>;
  try {
    await act(async () => root.render(render(10)));
    const footer = host.querySelector<HTMLElement>("[data-footer]")!;
    const editor = host.querySelector<HTMLElement>("[data-editor]")!;
    const before = { footer: footer.getBoundingClientRect().height, editor: editor.getBoundingClientRect().top };
    await act(async () => root.render(render(95)));
    const button = host.querySelector<HTMLButtonElement>("[data-context-usage-ring] button")!;
    await act(async () => button.click());
    expect(document.querySelector("[data-context-usage-popover]")).not.toBeNull();
    expect(footer.getBoundingClientRect().height).toBe(before.footer);
    expect(editor.getBoundingClientRect().top).toBe(before.editor);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});
