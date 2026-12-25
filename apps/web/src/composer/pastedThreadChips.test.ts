import { describe, expect, it } from "vitest";
import { findPastedThreadLinks } from "@goat2/client/thread-link-paste";
import { threadKey } from "../host/threadIdentity.ts";
import { pastedThreadChipAttrs, type PastedThreadCard } from "./pastedThreadChips.ts";

const studio = { nodeId: "node-studio", name: "mac-studio" };
const cards: Record<string, PastedThreadCard> = {
  thr_local: { id: "thr_local", title: "Fix login" },
  [threadKey("thr_remote", studio)]: { id: "thr_remote", title: "Wave F", machine: studio },
  [threadKey("thr_twice", studio)]: { id: "thr_twice", title: "A", machine: studio },
  [threadKey("thr_twice", { nodeId: "node-mini", name: "mini" } as { nodeId: string })]: { id: "thr_twice", title: "B", machine: { nodeId: "node-mini", name: "mini" } },
};
const chip = (text: string) => pastedThreadChipAttrs(findPastedThreadLinks(text)[0]!, cards)!;

describe("pastedThreadChipAttrs", () => {
  it("names a thread on this machine by its card title", () => {
    expect(chip("[old](goat-thread://v1/thr_local)")).toMatchObject({
      threadId: "thr_local",
      title: "Fix login",
      source: "[Thread: Fix login](thread:thr_local)",
    });
  });
  it("finds the one other machine holding a GOAT link's id and names that machine", () => {
    expect(chip("goat-thread://v1/thr_remote")).toMatchObject({
      threadId: "thr_remote",
      host: "node-studio",
      machineName: "mac-studio",
      source: "[Thread: Wave F](thread:node-studio:thr_remote)",
    });
  });
  it("keeps a machine-scoped link on its machine, with the link's title when the card is not held", () => {
    expect(chip("[Thread: Elsewhere](thread:node-cc05:thr_x)")).toMatchObject({
      threadId: "thr_x",
      host: "node-cc05",
      title: "Elsewhere",
    });
  });
  it("falls back to a short id for an unknown bare link", () => {
    expect(chip("goat-thread://v1/thr_1f277bfd6711ee970a91b46f00fc8dbf").title).toBe("thr_1f27…8dbf");
  });
  it("makes a chip of a Codex app link only for a thread that is here", () => {
    const session = "019a2b3c-4d5e-7f60-8a9b-0c1d2e3f4a5b";
    const link = findPastedThreadLinks("codex://threads/" + session)[0]!;
    expect(pastedThreadChipAttrs(link, cards)).toBeNull();
    const imported = { id: "codex-" + session, title: "From Codex" };
    const made = pastedThreadChipAttrs(link, { ...cards, [imported.id]: imported });
    expect(made).toMatchObject({ threadId: imported.id, title: "From Codex" });
    expect(made).not.toHaveProperty("host");
  });
  it("leaves a link two other machines hold as text", () => {
    expect(pastedThreadChipAttrs(findPastedThreadLinks("goat-thread://v1/thr_twice")[0]!, cards)).toBeNull();
  });
});
