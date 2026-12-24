import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { McpApprovalSummaryLine } from "./McpApprovalSummaryLine.tsx";
import { ComposerPendingApprovalPanel } from "../components/chat/ComposerPendingApprovalPanel.tsx";
import { RuntimeRequestId } from "@goat2/contracts";

describe("approval summary display", () => {
  it("renders untrusted names as text and describes only the name", () => {
    const html = renderToStaticMarkup(<McpApprovalSummaryLine kind="permission" detail={'mcp__github__delete_<img>'} />);
    expect(html).toContain("&lt;img&gt;");
    expect(html).not.toContain("<img>");
    expect(html).toContain("By its name, it deletes something.");
  });
  it("retains the original request when the provider cannot resume", () => {
    const html = renderToStaticMarkup(<ComposerPendingApprovalPanel pendingCount={1} approval={{ requestId: RuntimeRequestId.make("r1"), requestKind: "permission", createdAt: "2026-12-25", detail: "mcp__github__delete_issue: original request", responseCapability: "not_resumable" }} />);
    expect(html).toContain("mcp__github__delete_issue: original request");
    expect(html).toContain("Provider process is gone");
  });
});
