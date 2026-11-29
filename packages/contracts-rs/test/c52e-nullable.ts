import type { ModelSelection, ChatAttachmentInput } from "../src/index.js";
const model: ModelSelection = { instanceId: "p", model: "m", options: null };
const attachment: ChatAttachmentInput = { type: "image", id: "i", name: "n", mimeType: "image/png", sizeBytes: 1, blob: null };
void [model, attachment];
