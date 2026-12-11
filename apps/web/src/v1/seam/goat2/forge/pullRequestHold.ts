// Mirrors the retired forge helper's pullRequestHoldReason and markdown-text-lines (@ 82fda87602); the host remains authoritative.
import { unified } from "unified";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import type { PullRequestDetail } from "@goat2/contracts-rs";

interface Node { readonly type: string; readonly value?: string; readonly children?: ReadonlyArray<Node> }
const parser = unified().use(remarkParse).use(remarkGfm);
const holdLabels = new Set(["hold", "on-hold", "do-not-merge", "dont-merge"]);
function inline(node: Node): string {
  if (node.type === "text" || node.type === "inlineCode") return node.value ?? "";
  if (node.type === "break") return "\n";
  if (node.type === "html" || node.type === "image" || node.type === "footnoteReference") return "";
  return (node.children ?? []).map(inline).join("");
}
function hasHold(node: Node): boolean {
  if (node.type === "paragraph" || node.type === "heading") return inline(node).split("\n").some((line) => /^HOLD\b/u.test(line.trim()));
  return (node.children ?? []).some(hasHold);
}
export function pullRequestIsHeld(detail: PullRequestDetail): boolean {
  if (detail.summary.isDraft) return true;
  if (detail.summary.labels?.some(({ name }) => holdLabels.has(name.trim().toLowerCase().replaceAll(/['’]/g, "").replaceAll(/[^a-z0-9]+/g, "-").replaceAll(/^-|-$/g, "")))) return true;
  return detail.body !== undefined && hasHold(parser.parse(detail.body) as Node);
}
