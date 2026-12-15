import { describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId } from "@goat2/contracts";

vi.mock("./MobileBotFollowedThread", () => ({
  sectionLabel: (key: string, text: string) => ({ key, text, render: () => null }),
}));
vi.mock("./MobileBotTaskList", () => ({ carded: (items: unknown[]) => items }));
vi.mock("./MobileBotComputer", () => ({ MobileBotComputer: () => null }));
vi.mock("./MobileBotConnectedComputers", () => ({ MobileBotConnectedComputers: () => null }));
vi.mock("./MobileBotChannelsRow", () => ({ MobileBotChannelsRow: () => null }));
vi.mock("./MobileBotLibrary", () => ({ MobileBotLibrary: () => null }));
vi.mock("./MobileBotMemory", () => ({ MobileBotMemory: () => null }));

import { mobileBotChannelItems } from "./mobileBotChannelItems";
import { mobileBotComputerItems } from "./mobileBotComputerItems";
import { mobileBotLibraryItems } from "./mobileBotLibraryItems";

// Korean Bot Home showed these headings in English, "GOAT's active work" built from an English possessive.
const ko = (source: string, options?: Readonly<Record<string, unknown>>) =>
  "KO:" + source.replace(/\{(\w+)\}/g, (_, key: string) => String(options?.[key] ?? ""));
const labels = (items: ReadonlyArray<{ readonly key: string }>) =>
  items.flatMap((item) => ("text" in item ? [(item as { text: string }).text] : []));
const environmentId = EnvironmentId.make("env");

describe("Bot Home section headings", () => {
  it("translate the computer, channel, file and memory sections as whole messages", () => {
    expect(
      labels(
        mobileBotComputerItems(
          { environmentId, connected: true, botId: null, botName: "GOAT", workKey: "", onManage: undefined, onPair: undefined },
          ko,
        ),
      ),
    ).toEqual(["KO:Connected computers", "KO:GOAT's active work"]);
    expect(labels(mobileBotChannelItems({ environmentId, onOpenChannels: () => {} }, ko))).toEqual(["KO:Channels"]);
    expect(
      labels(
        mobileBotLibraryItems(
          {
            environmentId,
            connected: true,
            active: true,
            botName: "GOAT",
            member: null,
            capabilities: undefined,
            onDraft: undefined,
            refreshKey: undefined,
            wordings: {} as never,
            onWordingChange: () => {},
          },
          ko,
        ),
      ),
    ).toEqual(["KO:Files", "KO:Memory"]);
  });
});
