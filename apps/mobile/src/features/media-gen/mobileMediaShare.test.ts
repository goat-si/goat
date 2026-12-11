import { describe, expect, it, vi } from "vite-plus/test";
import { EnvironmentId } from "@goat2/contracts";
import type { MediaLibraryItem } from "@goat2/client";
const mocks = vi.hoisted(() => ({
  fetch: vi.fn(async () => ({ status: 200 })),
  share: vi.fn(async () => {}),
  target: { nodeId: "node" },
}));
vi.mock("expo-file-system", () => {
  class Directory {
    uri: string;
    constructor(...parts: Array<string | Directory>) {
      this.uri = parts.map((part) => (typeof part === "string" ? part : part.uri)).join("/");
    }
    create() {}
    list() {
      return [];
    }
    get exists() {
      return false;
    }
    delete() {}
  }
  class File {
    uri: string;
    constructor(directory: Directory, name: string) {
      this.uri = `${directory.uri}/${name}`;
    }
  }
  return { Directory, File, Paths: { cache: "file:///cache" } };
});
vi.mock("expo-sharing", () => ({ isAvailableAsync: async () => true, shareAsync: mocks.share }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => "00000000-0000-4000-8000-000000000000" }));
vi.mock("../../connection/penHttpTunnel", () => ({
  PEN_HTTP_HOST: "pen.invalid",
  isPenHttpUrl: () => true,
  extractPenRequestPath: (url: string) => new URL(url).pathname,
  resolvePenTarget: async () => mocks.target,
  fetchPenToSink: mocks.fetch,
}));
import { shareMobileMedia } from "./mobileMediaShare";
describe("shareMobileMedia", () => {
  it("downloads the full capability through the tunnel and shares the named cache file", async () => {
    const environmentId = EnvironmentId.make("e");
    const item = {
      url: "/api/media-gen/file/abc",
      fileName: "result.png",
      mimeType: "image/png",
    } as MediaLibraryItem;
    await shareMobileMedia(environmentId, item);
    expect(mocks.fetch).toHaveBeenCalledWith(
      expect.objectContaining({
        target: mocks.target,
        path: item.url,
        sinkPath: expect.stringMatching(/\/result\.png$/),
      }),
    );
    expect(mocks.share).toHaveBeenCalledWith(
      expect.stringMatching(/\/result\.png$/),
      expect.objectContaining({ mimeType: "image/png" }),
    );
  });
  it("rejects missing media", async () => {
    await expect(
      shareMobileMedia(EnvironmentId.make("e"), {} as MediaLibraryItem),
    ).rejects.toThrow();
  });
});
