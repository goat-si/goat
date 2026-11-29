// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chatMarkdownServerConfig.ts @916b5cc. GOAT 2 has no v1 server config: no pull requests, no editors, no reveal-in-file-manager (v1's values for a missing config).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EditorId, EnvironmentId } from "@goat/contracts";
import { Atom } from "effect/reactivity";

const NO_MARKDOWN_EDITORS: ReadonlyArray<EditorId> = [];
const FIELDS = {
  isMacOS: false,
  pullRequestsEnabled: false,
  availableEditors: NO_MARKDOWN_EDITORS,
  revealInFileManagerLabel: undefined as string | undefined,
};

export const markdownServerConfigFieldsAtom = Atom.family((_environmentId: EnvironmentId | null) =>
  Atom.make(FIELDS).pipe(Atom.withLabel("markdown-server-config-fields")),
);
