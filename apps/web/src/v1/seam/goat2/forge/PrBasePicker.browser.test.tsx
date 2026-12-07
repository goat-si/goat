import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { HostClient } from "../../../../host/client";
import { V1Boundary } from "../../V1Boundary";
import { PrBasePicker } from "./PrBasePicker";

let cleanup = () => {};
afterEach(() => cleanup());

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
