// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { setWebLocaleForTest } from "../../../i18n/index.ts";
import { RightPanelTab } from "./RightPanelTab";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const noop = () => undefined;
let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

function renderTab(sleeping: boolean) {
  setWebLocaleForTest("en");
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  act(() => {
    root!.render(
      <RightPanelTab
        surface={{ id: "browser:tab-1", kind: "preview", resourceId: "tab-1" }}
        width={160}
        dragDisabled
        active={false}
        pending={false}
        title="Example"
        audio="audible"
        sleeping={sleeping}
        canToggleAudio={false}
        audioRuntimeTabId={null}
        previewUrl="https://example.com"
        previewCapturedUrl={null}
        theme="light"
        environmentId={null}
        pullRequestStatusSeed={undefined}
        renaming={false}
        canRename={false}
        ownsDesktopTitleBar={false}
        tabId="tab-1"
        panelId="panel-1"
        onActivate={noop}
        onClose={noop}
        onAuxClick={noop}
        onContextMenu={noop}
        onStartRename={noop}
        onFinishRename={noop}
      />,
    );
  });
  return container.querySelector<HTMLElement>('[role="tab"]')!;
}

describe("sleeping browser tab", () => {
  it("mutes the icon and tells assistive tech that the page sleeps", () => {
    const tab = renderTab(true);
    expect(tab.querySelector("[data-sleeping]")?.className).toContain("opacity-50");
    expect(tab.getAttribute("aria-description")).toBe("Playing audio, Sleeping to save memory");
  });

  it("draws an awake tab as before", () => {
    const tab = renderTab(false);
    expect(tab.querySelector("[data-sleeping]")).toBeNull();
    expect(tab.getAttribute("aria-description")).toBe("Playing audio");
  });
});
