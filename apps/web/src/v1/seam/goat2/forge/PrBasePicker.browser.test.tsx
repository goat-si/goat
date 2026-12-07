import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { HostClient } from "../../../../host/client";
import { HostProvider } from "../../../../host/HostProvider";
import { V1Boundary } from "../../V1Boundary";
import { PrBasePicker } from "./PrBasePicker";
import { V1GitActionsControl } from "./V1GitActionsControl";
import { installForgePort } from "./forgePort";
import { createTestForgePort } from "./forgeUi.fixtures";

let cleanup = () => {};
afterEach(() => { cleanup(); installForgePort(null); });

it("lists only base remote branches, excludes the head, and searches", async () => {
  const listRefs = vi.fn(async (input: { query?: string }) => ({ ok: true, value: {
    isRepo: true, hasPrimaryRemote: true, primaryRemote: "upstream", nextCursor: null, totalCount: 3,
    refs: input.query ? [
      { name: "upstream/main", remoteName: "upstream" },
      { name: "upstream/topic", remoteName: "upstream" },
      { name: "origin/wrong", remoteName: "origin" },
    ].filter((ref) => ref.name.includes(input.query!)) : [],
  } }));
  const client = { listRefs } as unknown as HostClient;
  function Example() {
    const [value, setValue] = useState("");
    return <PrBasePicker client={client} cwd="/repo" threadId="t1" head="topic" value={value} onChange={setValue} />;
  }
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><Example /></V1Boundary>);
  await expect.element(page.getByRole("option", { name: "main" })).toBeInTheDocument();
  expect(document.querySelector('option[value="topic"]')).toBeNull();
  expect(document.querySelector('option[value="wrong"]')).toBeNull();
  await page.getByRole("combobox", { name: "Base branch" }).selectOptions("main");
  expect((document.querySelector("select") as HTMLSelectElement).value).toBe("main");
  await page.getByPlaceholder("Search base branches").fill("main");
  await expect.poll(() => listRefs.mock.calls.some(([input]) => input.query === "upstream/main")).toBe(true);
});

it.each([true, false])("sends a base only when the host supports it (%s)", async (supported) => {
  const sent: Array<{ prBaseBranch?: string }> = [];
  const base = createTestForgePort({ enabled: true, onGitAction: (action) => sent.push(action) });
  installForgePort({ ...base, supportsPrBaseSelection: () => supported });
  const client = {
    setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }),
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
    listRefs: async () => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 1, refs: [{ name: "origin/main", remoteName: "origin" }] } }),
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  if (supported) {
    await expect.element(page.getByRole("option", { name: "main" })).toBeInTheDocument();
    await page.getByRole("combobox", { name: "Base branch" }).selectOptions("main");
  } else {
    expect(document.querySelector('select[aria-label="Base branch"]')).toBeNull();
  }
  await page.getByRole("button", { name: "Create PR", exact: true }).click();
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0]?.prBaseBranch).toBe(supported ? "main" : undefined);
});
