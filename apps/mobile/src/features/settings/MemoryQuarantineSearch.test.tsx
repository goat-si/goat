import type { ReactNode } from "react";
import { expect, it, vi } from "vite-plus/test";

vi.mock("./components/SettingsMotion", () => ({
  SettingsSectionEntrance: ({ children }: { readonly children?: ReactNode }) => <>{children}</>,
  SettingsDisclosure: (props: {
    readonly label?: string;
    readonly collapsedLabel?: string;
    readonly expandedLabel?: string;
    readonly expanded: boolean;
    readonly onToggle: () => void;
    readonly children?: ReactNode;
  }) => (
    <div>
      <button type="button" onClick={props.onToggle}>
        {props.expanded ? (props.expandedLabel ?? props.label) : (props.collapsedLabel ?? props.label)}
      </button>
      {props.expanded ? props.children : null}
    </div>
  ),
}));
import {
  createNativeMemoryHarness,
  renderNative,
  nativeEnv,
  nativeSpace,
} from "../../testing/memoryNativeHarness";
import { SettingsMemoryRouteScreen } from "./SettingsMemoryRouteScreen";

it("disables quarantine during submitted search and restores the browse preference", async () => {
  const h = createNativeMemoryHarness();
  await h.waitForAtom(h.memory.syncStatus.permissionAtom(nativeEnv), Boolean);
  const view = renderNative(
    h,
    <SettingsMemoryRouteScreen
      route={{ params: { environmentId: nativeEnv, memorySpaceId: nativeSpace } }}
    />,
  );
  try {
    await view.render();
    await view.click("Include quarantined");
    await view.type("Search memory", "absent");
    await view.click("Search");
    const toggle = [...view.container.querySelectorAll<HTMLButtonElement>('[role="switch"]')].find(
      (element) => element.textContent === "Include quarantined",
    )!;
    expect(toggle.disabled).toBe(true);
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(view.container.textContent).toContain("Quarantined memories are excluded from search.");
    await view.click("Clear");
    expect(toggle.disabled).toBe(false);
    expect(toggle.getAttribute("aria-checked")).toBe("true");
  } finally {
    await view.unmount();
    h.dispose();
  }
});
