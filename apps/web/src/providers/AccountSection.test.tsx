// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { AccountSection } from "./AccountSection.tsx";
import { DRIVERS } from "./catalogMeta.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

it("names OmO's own sign-in and describes it without another provider", () => {
  const omo = demoProviderEntries("2026-12-06T11:55:00.000Z").find((entry) => entry.driver === "omo")!;
  const port = {
    subscribe: () => () => {},
    onRefused: () => () => {},
    watchState: () => () => {},
    call: () => Promise.resolve({}),
  } as unknown as HostProviderPort;
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
  act(() =>
    root!.render(
      <ProvidersProvider port={port}>
        <AccountSection e={omo} onAddAccount={null} />
      </ProvidersProvider>,
    ),
  );
  expect(container.textContent).toContain("Uses your OmO sign-in");
  expect(DRIVERS.omo?.blurb).toBe("Coding agent with a team of helper agents.");
});
