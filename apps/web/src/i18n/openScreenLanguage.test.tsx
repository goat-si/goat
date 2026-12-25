// @vitest-environment jsdom
// A screen that stays open while the language changes shows the new language everywhere. React Compiler keeps the
// result of a call whose arguments did not change, so a text helper that reads the language by itself keeps the old
// one. This file also runs in the unit-compiled project (vitest.config.ts), where that fault shows.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, it } from "vitest";
import { deriveComputerUseHelperStatus } from "../host/computerUseViewModel.ts";
import { ComputerUsePlatformReadinessCard } from "../settings/ComputerUsePlatformReadinessCard.tsx";
import { loadWebLocale, setWebLocaleForTest } from "./index.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLElement;
beforeAll(() => loadWebLocale("de"));
beforeEach(() => {
  setWebLocaleForTest("en");
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  setWebLocaleForTest(null);
});

const noop = () => {};
function readiness(platform: "linux" | "windows" | "unknown"): ReactNode {
  return (
    <ComputerUsePlatformReadinessCard
      platform={platform} permissions={null} permissionsCapability={true} permissionsError={null} actionError={null}
      checkingNow={false} helper={deriveComputerUseHelperStatus(null, { locale: "en" })} granteeLabel="GOAT" openedGuidePane={null}
      canOpenGuide={false} canOpenSettings={false} canRevealInFileManager={false} canCopyClipboard={false} copiedCommandId={null}
      cardStyle={{}} secondaryButtonStyle={{}} onRetryCheck={noop} onOpenGuide={noop} onOpenSystemSettings={noop}
      onRevealHelper={noop} onCopyCommand={noop}
    />
  );
}

it.each(["linux", "windows", "unknown"] as const)("Computer use readiness on %s follows a language change", (platform) => {
  act(() => root.render(readiness(platform)));
  const english = host.textContent;
  act(() => setWebLocaleForTest("de"));
  const switched = host.textContent;
  act(() => root.unmount());
  root = createRoot(host);
  act(() => root.render(readiness(platform)));
  expect(switched).not.toBe(english);
  expect(switched, "the open card reads like a card opened in German").toBe(host.textContent);
});
