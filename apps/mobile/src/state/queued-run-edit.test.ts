import { describe, expect, it, vi } from "vite-plus/test";
import { Atom } from "effect/reactivity";
import {
  ATTACHMENT_ONLY_BOOTSTRAP_PROMPT,
  restoreAttachmentOnlyBootstrapPrompt,
  formatComposerContextReference,
  collectComposerContextReferences,
} from "@goat2/shared/composerContextReferences";
import {
  ChatAttachmentId,
  ComposerContextId,
  EnvironmentId,
  ThreadId,
  TurnItemId,
  MessageId,
  RunId,
  type ChatAttachment,
  type OrchestrationMessageContext,
} from "@goat2/contracts";

import { appAtomRegistry } from "./atom-registry";
import {
  activeComposerDraftKey,
  beginQueuedRunEdit,
  getQueuedRunEdit,
  queuedEditDraftKey,
  removeQueuedRunEditAttachment,
  resolveQueuedEditPayload,
  setActiveComposerDraftText,
  startQueuedRunEditSave,
  type QueuedRunEdit,
} from "./queued-run-edit";
import { threadComposerErrorsAtom } from "./thread-composer-error";
import {
  appendComposerDraftAttachments,
  flushComposerDrafts,
  getComposerDraftSnapshot,
  setComposerDraftText,
  setComposerDraftContext,
  waitForComposerDraftsLoaded,
} from "./use-composer-drafts";

vi.mock("expo-file-system", () => {
  let document = '{"schemaVersion":1,"drafts":{}}';
  return {
    Directory: class {
      create() {}
      list() {
        return [];
      }
    },
    File: class {
      exists = true;
      parentDirectory = null;
      name = "drafts.json";
      create() {}
      moveSync() {}
      async text() {
        return document;
      }
      write(value: string) {
        document = value;
      }
    },
    Paths: { document: "/documents" },
  };
});
vi.mock("../features/sharing/incoming-share-storage", () => ({
  loadIncomingShareDrafts: async () => [],
}));

const image = (id: string): ChatAttachment => ({
  type: "image",
  id: ChatAttachmentId.make(id),
  name: `${id}.png`,
  mimeType: "image/png",
  sizeBytes: 10,
});

function edit(attachments: ReadonlyArray<ChatAttachment>): QueuedRunEdit {
  return {
    runId: RunId.make("run-1"),
    messageId: MessageId.make("message-1"),
    originalText: "original",
    existingAttachments: attachments,
  };
}

function context(attachmentIds: ReadonlyArray<string>): OrchestrationMessageContext {
  return {
    version: 1,
    records: attachmentIds.map((attachmentId, index) => ({
      version: 1,
      kind: "image",
      contextId: ComposerContextId.make(`ctx-${index}`),
      label: `${attachmentId}.png`,
      attachmentId,
      name: `${attachmentId}.png`,
      mimeType: "image/png",
      sizeBytes: 10,
    })),
  };
}

describe("resolveQueuedEditPayload", () => {
  it("resends the kept server attachments ahead of the newly uploaded ones", () => {
    const payload = resolveQueuedEditPayload({
      edit: edit([image("kept")]),
      draftContext: undefined,
      draftAttachments: [{ id: "draft-1" }],
      uploaded: [image("uploaded")],
    });

    expect(payload.attachments.map((attachment) => attachment.id)).toEqual(["kept", "uploaded"]);
  });

  it("rebinds context records from the draft's ids to the uploaded ones", () => {
    const payload = resolveQueuedEditPayload({
      edit: edit([]),
      draftContext: context(["draft-1"]),
      draftAttachments: [{ id: "draft-1" }],
      uploaded: [image("uploaded")],
    });

    expect(payload.context?.records).toEqual([
      expect.objectContaining({ attachmentId: "uploaded" }),
    ]);
  });

  it("drops the record of an attachment the user removed", () => {
    const payload = resolveQueuedEditPayload({
      edit: edit([image("kept")]),
      draftContext: context(["kept", "gone"]),
      draftAttachments: [],
      uploaded: [],
    });

    expect(payload.attachments.map((attachment) => attachment.id)).toEqual(["kept"]);
    expect(payload.context?.records).toEqual([expect.objectContaining({ attachmentId: "kept" })]);
  });
});

describe("beginQueuedRunEdit", () => {
  it.each(["", "Ultrathink:\n"])(
    "opens attachment-only edits without the placeholder and treats them as untouched (%j)",
    (prefix) => {
      const threadKey = `env-exit:attachment-only-${prefix.length}`;
      const original = {
        ...edit([image("kept")]),
        originalText: prefix + ATTACHMENT_ONLY_BOOTSTRAP_PROMPT,
      };
      const runs = Atom.make<ReadonlyArray<{ readonly id: RunId; readonly status: string }> | null>(
        [{ id: original.runId, status: "queued" }],
      );
      beginQueuedRunEdit(threadKey, original, runs);
      const draft = getComposerDraftSnapshot(queuedEditDraftKey(threadKey, original.runId));
      expect(draft.text).toBe(prefix.trimEnd());
      expect(
        restoreAttachmentOnlyBootstrapPrompt(draft.text, original.existingAttachments.length > 0),
      ).toBe(original.originalText);
      expect(getQueuedRunEdit(threadKey)).toEqual({ ...original, originalText: prefix.trimEnd() });
      appAtomRegistry.set(runs, [{ id: original.runId, status: "running" }]);
      expect(getQueuedRunEdit(threadKey)).toBeNull();
      expect(appAtomRegistry.get(threadComposerErrorsAtom)[threadKey]?.message).toBeUndefined();
    },
  );

  it("silently drops an untouched edit when its run starts", () => {
    const threadKey = "env-exit:thread-untouched";
    const runId = RunId.make("run-1");
    const runs = Atom.make<ReadonlyArray<{ readonly id: RunId; readonly status: string }> | null>([
      { id: runId, status: "queued" },
    ]);
    beginQueuedRunEdit(threadKey, edit([]), runs);

    appAtomRegistry.set(runs, [{ id: runId, status: "running" }]);

    expect(getQueuedRunEdit(threadKey)).toBeNull();
    expect(getComposerDraftSnapshot(threadKey).text).toBe("");
    expect(getComposerDraftSnapshot(queuedEditDraftKey(threadKey, runId)).text).toBe("");
    expect(appAtomRegistry.get(threadComposerErrorsAtom)[threadKey]?.message).toBeUndefined();
  });

  it("recovers text after a server attachment was removed", async () => {
    await waitForComposerDraftsLoaded();
    const threadKey = "env-exit:thread-removed-recover";
    const runId = RunId.make("run-1");
    const runs = Atom.make<ReadonlyArray<{ readonly id: RunId; readonly status: string }> | null>([
      { id: runId, status: "queued" },
    ]);
    beginQueuedRunEdit(threadKey, edit([image("removed")]), runs);
    removeQueuedRunEditAttachment(threadKey, "removed");

    appAtomRegistry.set(runs, [{ id: runId, status: "running" }]);
    await flushComposerDrafts();

    expect(getQueuedRunEdit(threadKey)).toBeNull();
    expect(getComposerDraftSnapshot(threadKey).text).toBe("original");
    expect(getComposerDraftSnapshot(queuedEditDraftKey(threadKey, runId)).text).toBe("");
    expect(appAtomRegistry.get(threadComposerErrorsAtom)[threadKey]?.message).toBe(
      "That message already started. Your edit is back in the composer.",
    );
  });

  it("recovers changed text into an empty thread draft", async () => {
    await waitForComposerDraftsLoaded();
    const threadKey = "env-exit:thread-changed-recover";
    const runId = RunId.make("run-1");
    const runs = Atom.make<ReadonlyArray<{ readonly id: RunId; readonly status: string }> | null>([
      { id: runId, status: "queued" },
    ]);
    beginQueuedRunEdit(threadKey, edit([]), runs);
    setComposerDraftText(queuedEditDraftKey(threadKey, runId), "revised");

    appAtomRegistry.set(runs, [{ id: runId, status: "running" }]);
    await flushComposerDrafts();

    expect(getQueuedRunEdit(threadKey)).toBeNull();
    expect(getComposerDraftSnapshot(threadKey).text).toBe("revised");
    expect(getComposerDraftSnapshot(queuedEditDraftKey(threadKey, runId)).text).toBe("");
    expect(appAtomRegistry.get(threadComposerErrorsAtom)[threadKey]?.message).toBe(
      "That message already started. Your edit is back in the composer.",
    );
  });

  it("ends a changed edit when its run starts, without the thread's composer mounted", () => {
    const threadKey = "env-exit:thread-exit";
    const runId = RunId.make("run-1");
    const runs = Atom.make<ReadonlyArray<{ readonly id: RunId; readonly status: string }> | null>([
      { id: runId, status: "queued" },
    ]);
    setComposerDraftText(threadKey, "other work");
    beginQueuedRunEdit(threadKey, edit([]), runs);
    setComposerDraftText(queuedEditDraftKey(threadKey, runId), "changed");

    appAtomRegistry.set(runs, [{ id: runId, status: "running" }]);

    expect(getQueuedRunEdit(threadKey)).toBeNull();
    expect(getComposerDraftSnapshot(threadKey).text).toBe("other work");
    expect(appAtomRegistry.get(threadComposerErrorsAtom)[threadKey]?.message).toBe(
      "That message already started, so the edit was discarded.",
    );
  });

  it("recovers an attachment-only edit into an empty thread draft", async () => {
    await waitForComposerDraftsLoaded();
    const threadKey = "env-exit:thread-attachment-only";
    const runId = RunId.make("run-1");
    const runs = Atom.make<ReadonlyArray<{ readonly id: RunId; readonly status: string }> | null>([
      { id: runId, status: "queued" },
    ]);
    beginQueuedRunEdit(threadKey, { ...edit([]), originalText: "" }, runs);
    const attachment = {
      id: "new-image",
      type: "image" as const,
      name: "photo.png",
      mimeType: "image/png" as const,
      sizeBytes: 3,
      previewUri: "data:image/png;base64,YWJj",
      dataUrl: "data:image/png;base64,YWJj",
    };
    appendComposerDraftAttachments(queuedEditDraftKey(threadKey, runId), [attachment]);

    appAtomRegistry.set(runs, [{ id: runId, status: "running" }]);

    expect(getQueuedRunEdit(threadKey)).toBeNull();
    // The recovery merge publishes after awaiting hydration; this await on the same load resumes after it.
    await waitForComposerDraftsLoaded();
    expect(getComposerDraftSnapshot(threadKey).attachments).toEqual([attachment]);
    expect(getComposerDraftSnapshot(queuedEditDraftKey(threadKey, runId)).attachments).toEqual([]);
    expect(appAtomRegistry.get(threadComposerErrorsAtom)[threadKey]?.message).toBe(
      "That message already started. Your edit is back in the composer.",
    );
  });

  it("lets a failed save retire an edit whose run started while saving", () => {
    const threadKey = "env-save:thread-started";
    const runId = RunId.make("run-1");
    const runs = Atom.make<ReadonlyArray<{ readonly id: RunId; readonly status: string }> | null>([
      { id: runId, status: "queued" },
    ]);
    setComposerDraftText(threadKey, "other work");
    beginQueuedRunEdit(threadKey, edit([]), runs);
    setComposerDraftText(queuedEditDraftKey(threadKey, runId), "changed");
    const finishSave = startQueuedRunEditSave(threadKey);
    appAtomRegistry.set(runs, [{ id: runId, status: "running" }]);
    expect(getQueuedRunEdit(threadKey)).not.toBeNull();
    expect(finishSave?.(false)).toBe(false);
    expect(getQueuedRunEdit(threadKey)).toBeNull();
    expect(getComposerDraftSnapshot(threadKey).text).toBe("other work");
  });

  it("reports a cleared edit as discarded when the run starts", () => {
    const threadKey = "env-exit:thread-cleared";
    const runId = RunId.make("run-1");
    const runs = Atom.make<ReadonlyArray<{ readonly id: RunId; readonly status: string }> | null>([
      { id: runId, status: "queued" },
    ]);
    beginQueuedRunEdit(threadKey, edit([]), runs);
    setComposerDraftText(queuedEditDraftKey(threadKey, runId), "");

    appAtomRegistry.set(runs, [{ id: runId, status: "running" }]);

    expect(getQueuedRunEdit(threadKey)).toBeNull();
    expect(getComposerDraftSnapshot(threadKey).text).toBe("");
    expect(appAtomRegistry.get(threadComposerErrorsAtom)[threadKey]?.message).toBe(
      "That message already started, so the edit was discarded.",
    );
  });

  it("treats a removed server attachment as a change when the run starts", () => {
    const threadKey = "env-exit:thread-removed";
    const runId = RunId.make("run-1");
    const runs = Atom.make<ReadonlyArray<{ readonly id: RunId; readonly status: string }> | null>([
      { id: runId, status: "queued" },
    ]);
    setComposerDraftText(threadKey, "other work");
    beginQueuedRunEdit(threadKey, edit([image("kept")]), runs);
    removeQueuedRunEditAttachment(threadKey, "kept");

    appAtomRegistry.set(runs, [{ id: runId, status: "running" }]);

    expect(getQueuedRunEdit(threadKey)).toBeNull();
    expect(appAtomRegistry.get(threadComposerErrorsAtom)[threadKey]?.message).toBe(
      "That message already started, so the edit was discarded.",
    );
  });
});

describe("activeComposerDraftKey", () => {
  const threadKey = "env:thread";
  const editKey = queuedEditDraftKey(threadKey, RunId.make("run-1"));

  it("keeps a queued edit's draft while that edit is open", () => {
    expect(activeComposerDraftKey(threadKey, editKey, edit([]))).toBe(editKey);
  });

  it("falls back to the thread's draft once the edit has ended", () => {
    expect(activeComposerDraftKey(threadKey, editKey, null)).toBe(threadKey);
  });
});

it.each([
  { threadKey: "env-settings:new-thread", draftKey: "new-task:draft-settings" },
  { threadKey: "env-settings:pending-thread", draftKey: "pending-task:message-settings" },
])("keeps settings prompt changes in $draftKey", async ({ threadKey, draftKey }) => {
  await waitForComposerDraftsLoaded();
  setComposerDraftText(threadKey, "other work");
  setComposerDraftText(draftKey, "task prompt");

  setActiveComposerDraftText(threadKey, draftKey, "ultrathink\ntask prompt");

  expect(getComposerDraftSnapshot(draftKey).text).toBe("ultrathink\ntask prompt");
  expect(getComposerDraftSnapshot(threadKey).text).toBe("other work");
});

it("redirects a settings callback after the queued edit ends", () => {
  const threadKey = "env-settings:thread-settings";
  const editKey = queuedEditDraftKey(threadKey, RunId.make("run-1"));
  setActiveComposerDraftText(threadKey, editKey, "updated in settings");
  expect(getComposerDraftSnapshot(threadKey).text).toBe("updated in settings");
  expect(getComposerDraftSnapshot(editKey).text).toBe("");
});

describe("queued edit context changes", () => {
  it.each(["reply-only", "unchanged", "text-and-reply", "already-referenced"] as const)(
    "handles %s when the run starts",
    async (scenario) => {
      await waitForComposerDraftsLoaded();
      const threadKey = `env-exit:context-${scenario}`;
      const runId = RunId.make("run-1");
      const runs = Atom.make<ReadonlyArray<{ readonly id: RunId; readonly status: string }> | null>(
        [{ id: runId, status: "queued" }],
      );
      const reply = {
        version: 1 as const,
        kind: "response" as const,
        contextId: ComposerContextId.make("response_answer"),
        label: "Done",
        citation: {
          version: 1 as const,
          environmentId: EnvironmentId.make("env"),
          threadId: ThreadId.make("thread"),
          messageId: MessageId.make("answer"),
          text: "Done",
          start: 0,
          end: 4,
          prefix: "",
          suffix: "",
        },
        itemId: TurnItemId.make("item"),
      };
      beginQueuedRunEdit(
        threadKey,
        scenario === "unchanged"
          ? { ...edit([]), context: { version: 1, records: [reply] } }
          : edit([]),
        runs,
      );
      const target = queuedEditDraftKey(threadKey, runId);
      if (scenario === "text-and-reply") setComposerDraftText(target, "Edited message");
      if (scenario === "already-referenced")
        setComposerDraftText(target, `${formatComposerContextReference(reply)} original`);
      if (scenario !== "unchanged")
        setComposerDraftContext(target, { version: 1, records: [reply] });
      appAtomRegistry.set(runs, [{ id: runId, status: "running" }]);
      await flushComposerDrafts();
      if (scenario === "unchanged") {
        expect(getComposerDraftSnapshot(threadKey).text).toBe("");
        expect(appAtomRegistry.get(threadComposerErrorsAtom)[threadKey]?.message).toBeUndefined();
      } else {
        expect(getComposerDraftSnapshot(threadKey).context?.records).toContainEqual(reply);
        const recovered = getComposerDraftSnapshot(threadKey);
        const message = scenario === "text-and-reply" ? "Edited message" : "original";
        expect(recovered.text).toBe(`${formatComposerContextReference(reply)} ${message}`);
        expect(
          collectComposerContextReferences(recovered.text).filter(
            (ref) => ref.contextId === reply.contextId,
          ),
        ).toHaveLength(1);
        setComposerDraftText(threadKey, `${recovered.text} continued`);
        expect(getComposerDraftSnapshot(threadKey).context?.records).toContainEqual(reply);
      }
      expect(getQueuedRunEdit(threadKey)).toBeNull();
    },
  );
});

it("does not add a reference for an unchanged reply when only the text changed", async () => {
  const { queuedReplySnapshot, recoverQueuedReplyText } = await import("./recoverQueuedReply");
  const reply = {
    version: 1 as const,
    kind: "response" as const,
    contextId: ComposerContextId.make("response_unchanged"),
    label: "Done",
    citation: {
      version: 1 as const,
      environmentId: EnvironmentId.make("env"),
      threadId: ThreadId.make("thread"),
      messageId: MessageId.make("answer"),
      text: "Done",
      start: 0,
      end: 4,
      prefix: "",
      suffix: "",
    },
    itemId: TurnItemId.make("item"),
  };
  const context = { version: 1 as const, records: [reply] };
  expect(recoverQueuedReplyText("Edited message", context, queuedReplySnapshot(context))).toBe(
    "Edited message",
  );
});
