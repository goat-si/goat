// @vitest-environment jsdom
// #5632: Settings › Computer use › Cursor stayed English in a Korean app. useCuaCopy read the language only to subscribe
// and dropped the value, so React Compiler (on in the app, and in this file's unit-compiled run) memoized the copy on
// the locale argument alone: a catalog that finished loading after the first render never reached the card.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { defaultFakeHostSettings, FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { resetWebCatalogsForTest, setWebLocaleForTest } from "../i18n/index.ts";
import { resetAgentCursorSettingsForTests } from "../surfaces.ts";
import { ComputerUseCursorSettingsCard } from "./ComputerUseCursorSettingsCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  document.documentElement.lang = "";
  document.body.innerHTML = "";
  resetAgentCursorSettingsForTests();
});

/** Yields inside act() until the card shows `text` (the Korean catalog is a lazy import), for at most 10 s. */
async function settleUntilShows(container: HTMLElement, text: string): Promise<void> {
  const deadline = Date.now() + 10_000;
  while (!container.textContent?.includes(text) && Date.now() < deadline) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10)); // discipline-allow: test-fixed-sleep a poll turn for a lazy catalog import under act(); the loop ends on the text or its 10 s bound, no fake child
    });
  }
}

function renderCard(locale?: "ko"): HTMLElement {
  const fake = new FakeHost(demoWorld(), { runStepMs: 60_000 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
        <ComputerUseCursorSettingsCard
          hostSettings={defaultFakeHostSettings()}
          settingsStatus="live"
          {...(locale ? { locale } : {})}
        />
      </HostProvider>,
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    client.close();
    container.remove();
  });
  return container;
}

describe("Computer use cursor card in Korean (#5632)", () => {
  it("shows Korean once the Korean catalog loads after the first render", async () => {
    resetWebCatalogsForTest();
    document.documentElement.lang = "ko-KR";
    const container = renderCard();
    await settleUntilShows(container, "에이전트 커서 표시");
    expect(container.textContent).toContain("에이전트 커서 표시");
    expect(container.textContent).toContain("창 테두리");
    expect(container.textContent).not.toContain("Show agent cursor");
  });

  it("shows Korean for an explicit locale whose catalog loads later", async () => {
    resetWebCatalogsForTest();
    document.documentElement.lang = "en";
    const container = renderCard("ko");
    await settleUntilShows(container, "에이전트 커서 표시");
    expect(container.textContent).toContain("에이전트 커서 표시");
    expect(container.textContent).not.toContain("Show agent cursor");
  });
});
