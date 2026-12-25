// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { V1I18n } from "../i18n.tsx";
import { threadMayMove } from "../sidebar/threadMenu";
import { MoveToProjectRow } from "./MoveToProjectRow.tsx";

const openProjectMove = vi.hoisted(() => vi.fn());
vi.mock("../sidebar/projectMove.tsx", () => ({ openProjectMove }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const card = { id: "t1", kind: "user", title: "Fix login" } as unknown as ThreadCard;

let root: Root | null = null;
afterEach(() => { act(() => root?.unmount()); root = null; document.body.innerHTML = ""; openProjectMove.mockClear(); });
async function click(connection: string) {
  const client = { command: vi.fn(), getSnapshot: () => ({ connection }) } as never;
  root = createRoot(document.body.appendChild(document.createElement("div")));
  act(() => root?.render(<V1I18n><MoveToProjectRow client={client} card={card} /></V1I18n>));
  await act(async () => { document.querySelector<HTMLElement>("[data-move-to-project-row]")?.click(); });
  return client;
}

it("opens the project picker for the thread", async () => {
  const client = await click("open");
  await vi.waitFor(() => expect(openProjectMove).toHaveBeenCalledWith(client, card));
  expect(document.querySelector('[role="alert"]')).toBeNull();
});

it("says so when the host is not connected", async () => {
  await click("closed");
  expect(openProjectMove).not.toHaveBeenCalled();
  expect(document.querySelector('[role="alert"]')?.textContent).toBeTruthy();
});

it("is for a person's own live thread", () => {
  expect(threadMayMove(card)).toBe(true);
  for (const over of [{ kind: "worker" }, { sideChatOf: "t0" }, { archivedAt: "2026-12-01T00:00:00Z" }]) {
    expect(threadMayMove({ ...card, ...over } as ThreadCard)).toBe(false);
  }
});
