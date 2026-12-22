import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  PUBLIC_WEBHOOK_BASE_URL_MAX_LENGTH,
  parsePublicWebhookBaseUrl,
} from "@goat2/client/runtime/webhookAddress";
import { publicWebhookPreview, shownWebhookUrl } from "./publicWebhookBase.ts";

describe("parsePublicWebhookBaseUrl", () => {
  it("follows the cases the host's own check reads", () => {
    const cases = JSON.parse(
      readFileSync(
        new URL("../../../../../crates/goat2-contracts/src/public_webhook_base_url_v1.json", import.meta.url),
        "utf8",
      ),
    ) as { accepted: string[]; refused: string[] };
    expect(cases.accepted.length).toBeGreaterThan(0);
    expect(cases.refused.length).toBeGreaterThan(0);
    for (const raw of cases.accepted) expect(parsePublicWebhookBaseUrl(raw), raw).toBe(raw);
    for (const raw of cases.refused) expect(parsePublicWebhookBaseUrl(raw), raw).toBeNull();
    const base = "https://hooks.example.com/";
    const longest = base + "a".repeat(PUBLIC_WEBHOOK_BASE_URL_MAX_LENGTH - base.length);
    expect(parsePublicWebhookBaseUrl(longest)).toBe(longest);
    expect(parsePublicWebhookBaseUrl(longest + "a")).toBeNull();
  });
});

describe("shownWebhookUrl", () => {
  const local = { webhookUrl: "http://127.0.0.1:4100/v1/hooks/sched_1/tok", webhookPath: "/v1/hooks/sched_1/tok" };

  it("puts the host's path, URL token included, on the public base", () => {
    expect(shownWebhookUrl(local, "https://hooks.example.com")).toBe("https://hooks.example.com/v1/hooks/sched_1/tok");
    expect(shownWebhookUrl(local, "https://example.com/goat")).toBe("https://example.com/goat/v1/hooks/sched_1/tok");
  });

  it("keeps the local address without a usable base and a full address the host reported", () => {
    expect(shownWebhookUrl(local, null)).toBe(local.webhookUrl);
    expect(shownWebhookUrl(local, "http://hooks.example.com")).toBe(local.webhookUrl);
    expect(shownWebhookUrl({ webhookUrl: "https://relay.example/v1/hooks/whpub_x" }, "https://hooks.example.com")).toBe(
      "https://relay.example/v1/hooks/whpub_x",
    );
    expect(shownWebhookUrl({}, "https://hooks.example.com")).toBeNull();
  });
});

describe("publicWebhookPreview", () => {
  it("shows the shape of a routine address, or nothing for an unusable base", () => {
    expect(publicWebhookPreview("https://hooks.example.com")).toBe("https://hooks.example.com/v1/hooks/<id>");
    expect(publicWebhookPreview("https://hooks.example.com/")).toBeNull();
    expect(publicWebhookPreview("")).toBeNull();
  });
});
