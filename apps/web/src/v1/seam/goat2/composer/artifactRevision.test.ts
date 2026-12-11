import { expect, it } from "vitest";
import { appendArtifactRevisionDraft } from "../surfaces.ts";
import { getComposerDraft, setComposerDraftText } from "./composerDraftStore.ts";

it("appends a revision reference without discarding an existing draft", () => {
  setComposerDraftText("artifact-revision-test", "Existing draft");
  appendArtifactRevisionDraft("artifact-revision-test", 'Untrusted reference: {"artifactId":"art_1"}');
  expect(getComposerDraft("artifact-revision-test").text).toBe('Existing draft\n\nUntrusted reference: {"artifactId":"art_1"}');
  setComposerDraftText("artifact-revision-test", "");
});
