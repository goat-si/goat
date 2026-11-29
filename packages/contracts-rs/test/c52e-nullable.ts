import type { ModelSelection, ChatAttachmentInput } from "../src/index.js";
const model: ModelSelection = { instanceId: "p", model: "m", options: null };
const attachment: ChatAttachmentInput = { type: "image", id: "i", name: "n", mimeType: "image/png", sizeBytes: 1, blob: null };
void [model, attachment];

import type { ProjectCreateInput, ProjectUpdateInput } from "../src/index.js";
// Closed project commands reject null options, unlike persisted/open ModelSelection.
// @ts-expect-error null options are invalid in project creation
const closedCreate: ProjectCreateInput = { title: "x", defaultModelSelection: { instanceId: "p", model: "m", options: null } };
// @ts-expect-error null options are invalid in project updates
const closedUpdate: ProjectUpdateInput = { projectId: "p", defaultModelSelection: { instanceId: "p", model: "m", options: null } };
void [closedCreate, closedUpdate];
