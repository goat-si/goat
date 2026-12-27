import { textDirection } from "@goat2/client/text-direction";

type HastNode = {
  type?: string;
  tagName?: string;
  value?: string;
  properties?: Record<string, unknown>;
  children?: HastNode[];
};

// Raw HTML such as `<li>a</li><li>b</li>` has no whitespace between its
// blocks, so they add their own to keep the words apart.
const BLOCK_TAGS = new Set([
  "blockquote",
  "br",
  "details",
  "div",
  "h1",
  "h2",
  "h3",
  "h4",
  "h5",
  "h6",
  "hr",
  "li",
  "ol",
  "p",
  "summary",
  "table",
  "td",
  "th",
  "tr",
  "ul",
]);

function proseText(node: HastNode): string {
  if (node.type === "text") return node.value ?? "";
  if (node.tagName === "code") return " ";
  const text = (node.children ?? []).map(proseText).join("");
  return node.tagName && BLOCK_TAGS.has(node.tagName) ? ` ${text} ` : text;
}

function isolateInlineCode(node: HastNode): void {
  if (node.tagName === "pre") return;
  if (node.tagName === "code") {
    node.properties = { ...node.properties, dir: "ltr" };
    return;
  }
  node.children?.forEach(isolateInlineCode);
}

// Korean words stay whole; Japanese and Chinese have no spaces, so a text with them wraps between any two characters.
const isKoreanOnly = (prose: string) =>
  /[가-힣]/.test(prose) && !/[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]/u.test(prose);

function markHangul(node: HastNode): void {
  node.properties = { ...node.properties, "data-hangul": "" };
}

/** Marks each item on its own, nested ones included, so one Chinese item does not change its Korean neighbours. */
function markKoreanItems(node: HastNode): void {
  if (node.tagName === "li" && isKoreanOnly(proseText(node))) markHangul(node);
  node.children?.forEach(markKoreanItems);
}

/**
 * Gives each top-level block the direction of its own words, so an Arabic or
 * Hebrew reply reads right to left beside English ones. Lines inside a list or
 * quote follow it, keeping markers and rules on one side. Inline code is left
 * out of the count and isolated left to right, so its punctuation stays put.
 */
export function rehypeTextDirection() {
  return (tree: HastNode) => {
    for (const block of tree.children ?? []) {
      if (block.type !== "element" || block.tagName === "pre") continue;
      const prose = proseText(block);
      const dir = textDirection(prose);
      if (block.tagName === "p" && isKoreanOnly(prose)) markHangul(block);
      if (block.tagName === "ul" || block.tagName === "ol") markKoreanItems(block);
      if (dir) block.properties = { ...block.properties, dir };
    }
    isolateInlineCode(tree);
  };
}

const IN_PROGRESS_MARKER = "[~]";

function normalizeClassList(value: unknown): string[] {
  if (Array.isArray(value)) {
    return value.filter((item): item is string => typeof item === "string" && item.length > 0);
  }
  if (typeof value === "string" && value.trim().length > 0) {
    return value.trim().split(/\s+/);
  }
  return [];
}

function addClass(node: HastNode, className: string): void {
  const existing = normalizeClassList(node.properties?.className);
  if (existing.includes(className)) return;
  node.properties = {
    ...node.properties,
    className: [...existing, className],
  };
}

function isHorizontalWhitespace(ch: string): boolean {
  return ch === " " || ch === "\t";
}

function consumeLeadingInProgressMarker(children: HastNode[] | undefined): boolean {
  if (!children || children.length === 0) return false;
  let firstIndex = 0;
  while (
    firstIndex < children.length &&
    children[firstIndex]?.type === "text" &&
    (children[firstIndex]?.value === "\n" || children[firstIndex]?.value === "")
  ) {
    firstIndex += 1;
  }
  const first = children[firstIndex];
  if (!first) return false;
  if (first.type === "element" && first.tagName === "p") {
    return consumeLeadingInProgressMarker(first.children);
  }
  if (first.type !== "text" || typeof first.value !== "string") return false;
  if (!first.value.startsWith(IN_PROGRESS_MARKER)) return false;

  const afterMarker = first.value.slice(IN_PROGRESS_MARKER.length);
  let remainder: string;
  if (afterMarker.length === 0) {
    remainder = "";
  } else if (isHorizontalWhitespace(afterMarker.charAt(0))) {
    // Preserve one leading space after the indicator so label text aligns identically with GFM checkboxes.
    remainder = ` ${afterMarker.slice(1)}`;
  } else if (afterMarker.charAt(0) === "\n") {
    remainder = afterMarker;
  } else {
    return false;
  }

  const indicatorNode: HastNode = {
    type: "element",
    tagName: "input",
    properties: {
      type: "checkbox",
      disabled: true,
      "data-task-state": "in-progress",
    },
    children: [],
  };

  if (remainder.length === 0) {
    children.splice(firstIndex, 1, indicatorNode);
  } else {
    first.value = remainder;
    children.splice(firstIndex, 0, indicatorNode);
  }
  return true;
}

/**
 * Upgrades `- [~] ...` / `1. [~] ...` list items into styled in-progress checklist items
 * matching GFM's `task-list-item` structure while leaving literal `[~]` outside list markers
 * or inside inline code untouched.
 */
export function rehypeInProgressTaskList() {
  return (tree: HastNode) => {
    const visit = (node: HastNode, parentList: HastNode | null): void => {
      if (node.type === "element" && (node.tagName === "ul" || node.tagName === "ol")) {
        node.children?.forEach((child) => visit(child, node));
        return;
      }
      if (node.type === "element" && node.tagName === "li") {
        if (consumeLeadingInProgressMarker(node.children)) {
          addClass(node, "task-list-item");
          node.properties = {
            ...node.properties,
            "data-task-state": "in-progress",
          };
          if (parentList) {
            addClass(parentList, "contains-task-list");
          }
        }
        node.children?.forEach((child) => visit(child, null));
        return;
      }
      node.children?.forEach((child) => visit(child, null));
    };
    visit(tree, null);
  };
}
