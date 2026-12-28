import { describe, expect, it } from "vitest";
import { PROJECT_LOGO_MAX_BYTES } from "@goat2/client/project-favicon";
import { mintProjectLogoUrl, readBoundedImage } from "./projectLogo.ts";

const listing = (tree: Record<string, ReadonlyArray<{ path: string; kind: "file" | "directory" }>>) => ({
  listed: [] as string[],
  async workspaceListEntries(_cwd: string, directoryPath: string) {
    this.listed.push(directoryPath);
    const entries = tree[directoryPath];
    return entries ? { ok: true as const, value: { workspaceListing: { entries, truncated: false } } } : { ok: false as const, error: { code: "not_found", reason: "directory_list_failed", message: "" } };
  },
});
const image = (bytes: number, type = "image/svg+xml") => async () => new Response(new Uint8Array(bytes), { headers: { "content-type": type } });

describe("project logo (GOAT 2, owner 2026-12-11)", () => {
  it("finds the repository logo, mints it inside the workspace and shows it from a blob: URL", async () => {
    const client = listing({ "": [{ path: "public", kind: "directory" }], public: [{ path: "public/favicon.svg", kind: "file" }] });
    const minted: string[] = [];
    const logo = await mintProjectLogoUrl(client as never, "/w/app", null, async (path) => {
      minted.push(path);
      return { url: "http://127.0.0.1:1/api/assets/tok", expiresAt: Date.now() + 60_000 };
    }, image(300));
    expect(minted).toEqual(["public/favicon.svg"]);
    expect(logo?.url.startsWith("blob:")).toBe(true);
    expect(logo?.sourcePath).toBe("public/favicon.svg");
  });

  it("uses the project's own faviconPath without listing, and ignores one that leaves the workspace", async () => {
    const client = listing({ "": [{ path: "favicon.ico", kind: "file" }] });
    const minted: string[] = [];
    const mint = async (path: string) => (minted.push(path), { url: "http://h/x", expiresAt: 0 });
    await mintProjectLogoUrl(client as never, "/w/app", "brand/mark.png", mint, image(10, "image/png"));
    expect(client.listed).toEqual([]);
    await mintProjectLogoUrl(client as never, "/w/app", "../../etc/x.png", mint, image(10, "image/png"));
    expect(minted).toEqual(["brand/mark.png", "favicon.ico"]);
  });

  it("is null (the folder) when the repository has no logo, never minting anything", async () => {
    let mints = 0;
    const logo = await mintProjectLogoUrl(listing({ "": [{ path: "README.md", kind: "file" }] }) as never, "/w/app", null, async () => (mints++, null));
    expect(logo).toBeNull();
    expect(mints).toBe(0);
  });

  it("refuses a logo over the 512 KiB cap, a non-image answer and a refusal", async () => {
    expect(PROJECT_LOGO_MAX_BYTES).toBe(512 * 1024);
    expect(await readBoundedImage("http://h/x", PROJECT_LOGO_MAX_BYTES, image(PROJECT_LOGO_MAX_BYTES + 1))).toBeNull();
    expect(await readBoundedImage("http://h/x", PROJECT_LOGO_MAX_BYTES, image(PROJECT_LOGO_MAX_BYTES))).not.toBeNull();
    expect(await readBoundedImage("http://h/x", PROJECT_LOGO_MAX_BYTES, image(10, "text/html"))).toBeNull();
    expect(await readBoundedImage("http://h/x", PROJECT_LOGO_MAX_BYTES, async () => new Response("", { status: 404, headers: { "content-type": "image/png" } }))).toBeNull();
  });
});
