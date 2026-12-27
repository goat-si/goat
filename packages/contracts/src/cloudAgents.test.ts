import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";

import { CloudRunRegisterInput, cloudRunUrl, isCloudAgentProvider, parseCloudRunReference } from "./cloudAgents.ts";

const agent = "session_1a2b3c4d5e6f";

describe("parseCloudRunReference", () => {
  it("accepts an id or the provider's own page and rebuilds the link from the id", () => {
    expect(parseCloudRunReference("claudeCloud", { externalId: agent })).toEqual({
      ok: true,
      externalId: agent,
      url: `https://claude.ai/code/${agent}`,
    });
    expect(
      parseCloudRunReference("claudeCloud", { url: `https://claude.ai/code/${agent}` }),
    ).toMatchObject({ ok: true, url: `https://claude.ai/code/${agent}` });
    expect(
      parseCloudRunReference("claudeCloud", { url: "https://claude.ai/code/session_ABCdef123" }),
    ).toMatchObject({ ok: true, externalId: "session_ABCdef123" });
    expect(
      parseCloudRunReference("devinCloud", { url: "https://app.devin.ai/sessions/abc123def456" }),
    ).toMatchObject({ ok: true, externalId: "abc123def456" });
    for (const id of ["cse_ABCdef12345", "cshk_ABCdef12345"]) {
      const url = `https://claude.ai/code/${id}`;
      expect(parseCloudRunReference("claudeCloud", { url })).toEqual({ ok: true, externalId: id, url });
    }
    const task = "task_e_68ab12cd34ef";
    const url = `https://chatgpt.com/codex/tasks/${task}`;
    expect(parseCloudRunReference("codexCloud", { url })).toEqual({ ok: true, externalId: task, url });
  });

  it("refuses providers whose run page is not confirmed", () => {
    for (const provider of ["grokCloud", "antigravityCloud"] as const) {
      expect(isCloudAgentProvider(provider)).toBe(true);
      expect(parseCloudRunReference(provider, { externalId: agent }).ok).toBe(false);
      expect(parseCloudRunReference(provider, { url: `https://claude.ai/code/${agent}` }).ok).toBe(false);
    }
  });

  it.each([
    ["http", `http://claude.ai/code/${agent}`, /https/u],
    ["another origin", `https://claude.ai.evil.test/code/${agent}`, /claude\.ai/u],
    ["internal address", `https://169.254.169.254/code/${agent}`, /claude\.ai/u],
    ["user info", `https://me:pw@claude.ai/code/${agent}`, /user name/u],
    ["a port", `https://claude.ai:8443/code/${agent}`, /port/u],
    ["a query", `https://claude.ai/code/${agent}?next=https://evil.test`, /query/u],
    ["another path", `https://claude.ai/settings/${agent}`, /run page/u],
    ["an oversized url", `https://claude.ai/code/${"a".repeat(2100)}`, /2048/u],
  ])("refuses %s", (_name, url, message) => {
    const result = parseCloudRunReference("claudeCloud", { url });
    expect(result.ok).toBe(false);
    if (!result.ok) expect(result.message).toMatch(message);
  });

  it("refuses ids in another provider's format, mismatched pairs, and nothing at all", () => {
    expect(parseCloudRunReference("claudeCloud", { externalId: "bc-abcdefgh" }).ok).toBe(
      false,
    );
    expect(parseCloudRunReference("claudeCloud", { externalId: "cse_../../etc" }).ok).toBe(false);
    expect(parseCloudRunReference("codexCloud", { externalId: "cse_ABCdef12345" }).ok).toBe(false);
    expect(parseCloudRunReference("claudeCloud", { externalId: "session_../../etc" }).ok).toBe(false);
    expect(
      parseCloudRunReference("claudeCloud", {
        externalId: agent,
        url: "https://claude.ai/code/session_0000000000000000",
      }),
    ).toMatchObject({ ok: false, message: "externalId and url name different runs." });
    expect(parseCloudRunReference("devinCloud", {})).toMatchObject({ ok: false });
  });

  it("keeps rebuilt links on the provider origin", () => {
    expect(new URL(cloudRunUrl("devinCloud", "abc123def456")).origin).toBe("https://app.devin.ai");
  });
});

describe("CloudRunRegisterInput", () => {
  const decode = Schema.decodeUnknownSync(CloudRunRegisterInput);
  const base = { provider: "claudeCloud", externalId: agent, repo: "goat-si/goat" };
  it("caps launcher names, repositories and branches", () => {
    expect(decode({ ...base, launchedBy: "Grok Bot" }).launchedBy).toBe("Grok Bot");
    expect(() => decode({ ...base, launchedBy: "x".repeat(65) })).toThrow();
    expect(() => decode({ ...base, launchedBy: "Bot\n$(id)" })).toThrow();
    expect(() => decode({ ...base, launchedBy: "Bot", repo: "https://github.com/a/b" })).toThrow();
    expect(() => decode({ ...base, launchedBy: "Bot", branch: "--upload-pack=x" })).toThrow();
    expect(() => decode({ ...base, launchedBy: "Bot", externalId: "b".repeat(161) })).toThrow();
  });
});
