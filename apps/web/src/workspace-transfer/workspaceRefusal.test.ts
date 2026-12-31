import { describe, expect, it } from "vitest";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { resendUserInput } from "../dock/requests.ts";
import { workspaceRefusalOfError, workspaceRefusalOfText } from "./workspaceRefusal.ts";

// The host's own sentences: crates/goat2-host-ports/src/core/google_ai_transfer_tests.rs has the same two.
const BLOCKED = "This chat holds Google Workspace data (Gmail, Google Drive), and Grok cannot receive it. Choose another AI account for this chat.";
const CONSENT = "This chat holds Google Workspace data (Google Sheets), and Work Claude needs your permission to receive it. Allow it, then try again.";

describe("why the host kept a chat from an AI account", () => {
  it("reads the host's sentences and nothing else", () => {
    expect(workspaceRefusalOfText(BLOCKED)).toEqual({ kind: "blocked", connectors: ["gmail", "google-drive"], receiver: "Grok", instanceId: null });
    expect(workspaceRefusalOfText(`  ${CONSENT}\n`)).toEqual({ kind: "consent", connectors: ["google-sheets"], receiver: "Work Claude", instanceId: null });
    for (const other of ["", null, undefined, "The engine could not start.", BLOCKED.slice(0, -1), "x " + BLOCKED]) expect(workspaceRefusalOfText(other)).toBeNull();
  });

  it("prefers what a refused command says about itself", () => {
    const details = { googleAiTransfer: "google_ai_transfer_consent_required", connectors: ["gmail"], receiver: "Codex", providerInstanceId: "codex_2" };
    expect(workspaceRefusalOfError({ message: "refused", details })).toEqual({ kind: "consent", connectors: ["gmail"], receiver: "Codex", instanceId: "codex_2" });
    expect(workspaceRefusalOfError({ message: BLOCKED })?.kind).toBe("blocked");
    expect(workspaceRefusalOfError({ message: "The model is gone.", details: { reason: "model_gone" } })).toBeNull();
    expect(workspaceRefusalOfError(undefined)).toBeNull();
  });

  it("says it in the person's language wherever a host error shows", () => {
    expect(localizeHostError(BLOCKED, "ko")).toContain("Gmail, Google Drive");
    expect(localizeHostError(BLOCKED, "ko")).not.toContain("cannot receive");
    expect(localizeHostError(CONSENT, "en")).toBe("This chat holds Google Workspace data (Google Sheets), and Work Claude needs your permission to receive it.");
  });

  it("does not call a kept message an engine that failed", () => {
    const hold = { requestId: "resend:r1" as never, createdAt: "2026-12-28T00:00:00Z", summary: "The engine could not start. Retry or drop?" };
    const kept = resendUserInput({ ...hold, context: BLOCKED }).questions[0]!;
    expect(kept.question).not.toContain("engine");
    expect(kept.question).toContain("Grok");
    expect(kept.header).toBe("Message not sent");
    const old = resendUserInput({ ...hold, context: "This AI account cannot receive Google Workspace data. Choose another provider for this chat." }).questions[0]!;
    expect(old.header).toBe("Message not sent");
    expect(old.question).toContain("Google Workspace");
    expect(old.question).not.toContain("engine");
    const failed = resendUserInput({ ...hold, context: "spawn failed" }).questions[0]!;
    expect(failed.question).toBe("The engine could not start. Retry or drop?\n\nspawn failed");
  });
});
