import { Node as ProseMirrorNode } from "@tiptap/pm/model";
import { describe, expect, it } from "vite-plus/test";

import { serializeEditorDoc } from "./composer-rich-text-doc";
import { schema } from "./composer-rich-text-doc.testkit";

describe("composer rich text document fences", () => {
  it.each([
    { fence: "```", body: "initial\n  ```\nsecret", outer: "````" },
    { fence: "~~~", body: "initial\n   ~~~\nsecret", outer: "~~~~" },
  ])("writes code holding an indented $fence closing fence inside a longer fence", (input) => {
    const doc = ProseMirrorNode.fromJSON(schema, {
      type: "doc",
      content: [
        {
          type: "codeBlock",
          attrs: { fence: input.fence, close: `\n${input.fence}` },
          content: [{ type: "text", text: input.body }],
        },
      ],
    });
    const stored = serializeEditorDoc(doc).value;
    expect(stored).toBe(`${input.outer}\n${input.body}\n${input.outer}`);
  });
});
