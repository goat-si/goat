// @vitest-environment jsdom
// The hosted sign-in while its key crypto is still a chunk on the way (#7115).
import { beforeEach, expect, it, vi } from "vitest";

const chunk = vi.hoisted(() => ({ load: vi.fn() }));
vi.mock("./hostedChunks.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./hostedChunks.ts")>()),
  loadHostedKeyCrypto: chunk.load,
}));

import { __resetHostedAuthStoreForTests, bootstrapHostedAuthIfNeeded, getHostedAuthSnapshot, signOutHostedAuth, startHostedProviderSignIn } from "./hostedAuth.ts";

const fetchImpl = vi.fn(async () => new Response("{}", { status: 500 }));
function begin() {
  startHostedProviderSignIn("google");
  return bootstrapHostedAuthIfNeeded({
    hostedOrigin: true,
    loc: { hash: "#web_auth=g2w_key_chunk_code_123456789", pathname: "/", search: "" },
    hist: { replaceState: () => undefined },
  });
}

beforeEach(() => {
  chunk.load.mockReset();
  fetchImpl.mockClear();
  __resetHostedAuthStoreForTests({ fetchImpl, navigate: () => undefined });
});

it("sends no exchange when the person signs out before the key crypto arrives", async () => {
  let arrive!: () => void;
  chunk.load.mockImplementation(async () => {
    await new Promise<void>((resolve) => { arrive = resolve; });
    return import("@goat2/pen-protocol/client/crypto");
  });
  const pending = begin();
  expect(getHostedAuthSnapshot().status).toBe("loading");
  signOutHostedAuth();
  arrive();
  await expect(pending).resolves.toBeNull();
  expect(fetchImpl).not.toHaveBeenCalled();
  expect(getHostedAuthSnapshot()).toMatchObject({ status: "unauthenticated", error: null });
});

it("says the sign-in did not finish when the key crypto does not load, not the loader's own text", async () => {
  chunk.load.mockRejectedValue(new TypeError("Failed to fetch dynamically imported module: https://example.com/a.js"));
  await expect(begin()).resolves.toBeNull();
  expect(fetchImpl).not.toHaveBeenCalled();
  const { status, error } = getHostedAuthSnapshot();
  expect(status).toBe("unauthenticated");
  expect(error).toBeTruthy();
  expect(error).not.toMatch(/module|https/iu);
});
