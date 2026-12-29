// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProvidersMode } from "./ProvidersMode.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-11-30T12:00:00.000Z");
const AT = "2026-11-30T11:55:00.000Z";

let activeRoot: Root | null = null;
let activeHost: HTMLDivElement | null = null;

afterEach(() => {
  if (activeRoot) {
    const root = activeRoot;
    act(() => root.unmount());
    activeRoot = null;
  }
  if (activeHost) {
    activeHost.remove();
    activeHost = null;
  }
});

function mount(node: React.ReactNode): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  activeHost = container;
  activeRoot = root;
  act(() => {
    root.render(node);
  });
  return container;
}

function makePort(
  entries: ServerProviderEntry[],
  callImpl: (method: string, payload: unknown) => Promise<unknown> = async () => ({}),
): HostProviderPort {
  return {
    subscribe: (listener: (list: ServerProviderEntry[]) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: callImpl as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

describe("ProvidersMode refresh error state", () => {
  it("renders ProvidersMode refresh error state using --goat2-danger", async () => {
    const entries = demoProviderEntries(AT);
    const failingCall = vi.fn().mockRejectedValue(new Error("Host refresh failed"));
    const hostValue = { client: { setDocumentHidden: () => {} }, now: () => new Date(NOW) } as unknown as HostContextValue;

    const container = mount(
      <HostProvider value={hostValue}>
        <ProvidersProvider port={makePort(entries, failingCall)}>
          <ProvidersMode
            ui={DEFAULT_UI}
            setUi={() => {}}
            top={null}
            rail={null}
            nav={null}
          />
        </ProvidersProvider>
      </HostProvider>,
    );

    const refreshBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Check all providers again"]');
    expect(refreshBtn).not.toBeNull();
    await act(async () => {
      refreshBtn?.click();
      await Promise.resolve();
    });

    // The status is text beside the button (Label in Name), not inside it.
    const statusSpan = container.querySelector<HTMLSpanElement>("[data-providers-check-status]");
    expect(statusSpan?.textContent).toBe("Check failed");
    expect(statusSpan?.style.color).toBe("var(--goat2-danger, #D83A3A)");
  });
});
