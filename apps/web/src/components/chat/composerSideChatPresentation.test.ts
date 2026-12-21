import { expect, it } from "vitest";
import { composerTextCommandIsLocal } from "./composerSideChatPresentation";

it("recognizes offered usage, feedback and fork commands as local", () => {
  const options = {
    hasAttachmentsOrContext: false,
    usageLimits: true,
    codexFeedback: true,
    fork: true,
  };
  expect(composerTextCommandIsLocal("/usage-limits", options)).toBe(true);
  expect(composerTextCommandIsLocal("/feedback details", options)).toBe(true);
  expect(composerTextCommandIsLocal("/fork", options)).toBe(true);
  expect(composerTextCommandIsLocal("ordinary", options)).toBe(false);
});

it("recognizes feedback text even when a preview-tab reference is present", () => {
  const options = {
    hasAttachmentsOrContext: false,
    usageLimits: false,
    codexFeedback: true,
    fork: false,
  };
  expect(
    composerTextCommandIsLocal(
      "/feedback details [Tab](goat-context://v1/preview-tab/tab_1)",
      options,
    ),
  ).toBe(true);
});

it("shows a side-chat action when an unreferenced reply remains in the draft", async () => {
  const { composerSideChatIsLocal } = await import("./composerSideChatPresentation");
  type Draft = import("../../composerDraftStore").ComposerThreadDraftState;
  type Props = import("./ChatComposer").ChatComposerProps;
  const draft = {
    images: [],
    files: [],
    persistedAttachments: [],
    terminalContexts: [],
    previewAnnotations: [],
    reviewComments: [],
    threadContexts: [],
    previewTabs: [],
    replyTo: {},
  } as unknown as Draft;
  const props = {
    multipleModelSelections: null,
    editingQueuedAttachments: null,
    activePendingProgress: null,
  } as unknown as Props;
  expect(
    composerSideChatIsLocal("/side hi", true, draft, draft, { props, selectedProvider: "codex" }),
  ).toBe(true);
});

it("refuses to run /fork as a local command when attachments, attached context, or preparing images are present", async () => {
  const { composerSideChatIsLocal } = await import("./composerSideChatPresentation");
  type Draft = import("../../composerDraftStore").ComposerThreadDraftState;
  type Props = import("./ChatComposer").ChatComposerProps;

  expect(
    composerTextCommandIsLocal("/fork", {
      hasAttachmentsOrContext: true,
      usageLimits: false,
      codexFeedback: false,
      fork: true,
    }),
  ).toBe(false);
  expect(
    composerTextCommandIsLocal("/fork", {
      hasAttachmentsOrContext: false,
      hasPreparingImages: true,
      usageLimits: false,
      codexFeedback: false,
      fork: true,
    }),
  ).toBe(false);
  expect(
    composerTextCommandIsLocal("/fork", {
      hasAttachmentsOrContext: false,
      forkHasContext: true,
      usageLimits: false,
      codexFeedback: false,
      fork: true,
    }),
  ).toBe(false);

  const emptyDraft = {
    prompt: "/fork",
    images: [],
    files: [],
    nonPersistedImageIds: [],
    persistedAttachments: [],
    terminalContexts: [],
    previewAnnotations: [],
    reviewComments: [],
    threadContexts: [],
    previewTabs: [],
    replyTo: null,
  } as unknown as Draft;
  const forkProps = {
    multipleModelSelections: null,
    editingQueuedAttachments: null,
    activePendingProgress: null,
    forkCommand: { description: "Fork conversation", run: () => {} },
  } as unknown as Props;

  // Empty draft allows /fork
  expect(
    composerSideChatIsLocal("/fork", false, emptyDraft, emptyDraft, {
      props: forkProps,
      selectedProvider: "codex",
    }),
  ).toBe(true);

  // Preparing images via option or prop blocks /fork
  expect(
    composerSideChatIsLocal("/fork", false, emptyDraft, emptyDraft, {
      props: forkProps,
      selectedProvider: "codex",
      hasPreparingImages: true,
    }),
  ).toBe(false);
  expect(
    composerSideChatIsLocal("/fork", false, emptyDraft, emptyDraft, {
      props: { ...forkProps, hasPreparingImages: true },
      selectedProvider: "codex",
    }),
  ).toBe(false);

  // Attached images, files, persistedAttachments, terminal context, preview annotations,
  // review comments, thread contexts, preview tabs, or replyTo all block /fork
  const guardedDrafts: Array<Partial<Draft>> = [
    { images: [{}] as unknown as Draft["images"] },
    { files: [{}] as unknown as Draft["files"] },
    { persistedAttachments: [{}] as unknown as Draft["persistedAttachments"] },
    { terminalContexts: [{ text: "npm test" }] as unknown as Draft["terminalContexts"] },
    { previewAnnotations: [{}] as unknown as Draft["previewAnnotations"] },
    { reviewComments: [{}] as unknown as Draft["reviewComments"] },
    { threadContexts: [{}] as unknown as Draft["threadContexts"] },
    { previewTabs: [{}] as unknown as Draft["previewTabs"] },
    { replyTo: {} as unknown as Draft["replyTo"] },
  ];
  for (const patch of guardedDrafts) {
    const dirty = { ...emptyDraft, ...patch } as Draft;
    expect(
      composerSideChatIsLocal("/fork", false, dirty, dirty, {
        props: forkProps,
        selectedProvider: "codex",
      }),
    ).toBe(false);
  }
});
