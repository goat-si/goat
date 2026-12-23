import { describe, expect, it } from "vite-plus/test";

import {
  MAX_PREVIEW_DATA_URL_LENGTH,
  MAX_VAULT_CHOICES,
  readSecretRequestExtras,
  readSecretRouteTrust,
  vaultChoiceAnswer,
} from "./secretRequestExtras.ts";

describe("readSecretRequestExtras", () => {
  it("reads nothing from an older host or a malformed value", () => {
    const none = { vaultChoices: [], vaultSkip: null, previewImageDataUrl: null };
    for (const value of [undefined, null, "x", [], {}, { vaultChoices: {}, vaultSkip: "new_reason", previewImageDataUrl: 5 }]) {
      expect(readSecretRequestExtras(value)).toEqual(none);
    }
  });

  it("copies only the known choice fields", () => {
    const { vaultChoices } = readSecretRequestExtras({
      vaultChoices: [
        { id: "s1", name: "Work", origin: "https://a.example", username: "jun", provider: "local_vault", value: "leak" },
        { id: "s1", name: "Repeated" },
        { id: "", name: "No id" },
        null,
      ],
    });
    expect(vaultChoices).toEqual([
      { id: "s1", name: "Work", origin: "https://a.example", username: "jun", provider: "local_vault" },
    ]);
  });

  it("offers no saved item while the host's sandbox is off", () => {
    const vaultChoices = [{ id: "s1", name: "Deploy" }];
    expect(readSecretRequestExtras({ vaultChoices, vaultSkip: "sandbox_bypass" })).toMatchObject({
      vaultChoices: [],
      vaultSkip: "sandbox_bypass",
    });
    expect(readSecretRequestExtras({ vaultChoices, vaultSkip: "account_choice" }).vaultChoices).toHaveLength(1);
  });

  it("limits the number of choices", () => {
    const vaultChoices = Array.from({ length: 50 }, (_, index) => ({ id: "s" + index, name: "n" }));
    expect(readSecretRequestExtras({ vaultChoices }).vaultChoices).toHaveLength(MAX_VAULT_CHOICES);
  });

  it("accepts only small raster previews", () => {
    const preview = (previewImageDataUrl: string) => readSecretRequestExtras({ previewImageDataUrl }).previewImageDataUrl;
    expect(preview("data:image/png;base64,iVBORw0KGgo=")).toBe("data:image/png;base64,iVBORw0KGgo=");
    for (const bad of [
      "data:image/svg+xml;base64,PHN2Zz4=",
      "data:text/html;base64,PGI+",
      "https://a.example/x.png",
      "data:image/png;base64,",
      'data:image/png;base64,AA" onerror="x',
      "data:image/png;base64," + "A".repeat(MAX_PREVIEW_DATA_URL_LENGTH),
    ]) {
      expect(preview(bad)).toBeNull();
    }
  });
});

describe("readSecretRouteTrust", () => {
  it("separates an older host from a route it cannot understand", () => {
    expect(readSecretRouteTrust(undefined, "studio")).toBeNull();
    expect(readSecretRouteTrust("local", "studio")).toEqual({ kind: "unverified", targetMachine: "studio" });
    expect(readSecretRouteTrust({ kind: "quantum_tunnel" }, "studio")).toEqual({
      kind: "unverified",
      targetMachine: "studio",
    });
  });

  it("drops fields of the wrong type", () => {
    expect(
      readSecretRouteTrust(
        { kind: "pen_relay_sealed", targetMachine: "lab", penLockEnabled: "true", hubName: " hub ", fileTtlSeconds: -1 },
        "studio",
      ),
    ).toEqual({ kind: "pen_relay_sealed", targetMachine: "lab", hubName: "hub" });
  });
});

describe("vaultChoiceAnswer", () => {
  it("answers with a reference only", () => {
    expect(vaultChoiceAnswer({ id: "s1", name: "Work" })).toEqual({
      type: "reference",
      reference: { provider: "local_vault", reference: "s1" },
    });
  });
});
