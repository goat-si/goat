// Edits to a shortcut's "when" condition as a tree. Runs of the same operator are edited as one flat group.
import type { KeybindingWhenNode } from "@goat2/contracts";
import { DEFAULT_WHEN_VARIABLE } from "../../components/settings/KeybindingsSettings.logic";

export type BooleanOperator = "and" | "or";

export function flattenWhenChildren(
  node: KeybindingWhenNode,
  operator: BooleanOperator,
): KeybindingWhenNode[] {
  if (node.type !== operator) return [node];
  return [
    ...flattenWhenChildren(node.left, operator),
    ...flattenWhenChildren(node.right, operator),
  ];
}

export function buildWhenExpressionGroup(
  children: readonly KeybindingWhenNode[],
  operator: BooleanOperator,
): KeybindingWhenNode | undefined {
  const first = children[0];
  if (!first) return undefined;
  return children.slice(1).reduce<KeybindingWhenNode>(
    (left, right) => ({
      type: operator,
      left,
      right,
    }),
    first,
  );
}

export function conditionParts(node: KeybindingWhenNode): { identifier: string; negated: boolean } | null {
  if (node.type === "identifier") return { identifier: node.name, negated: false };
  if (node.type === "not" && node.node.type === "identifier") {
    return { identifier: node.node.name, negated: true };
  }
  return null;
}

export function setConditionIdentifier(node: KeybindingWhenNode, identifier: string): KeybindingWhenNode {
  const parts = conditionParts(node);
  if (!parts) return node;
  const next: KeybindingWhenNode = { type: "identifier", name: identifier };
  return parts.negated ? { type: "not", node: next } : next;
}

export function setConditionNegated(node: KeybindingWhenNode, negated: boolean): KeybindingWhenNode {
  const parts = conditionParts(node);
  if (!parts) return negated ? { type: "not", node } : node;
  const identifier: KeybindingWhenNode = { type: "identifier", name: parts.identifier };
  return negated ? { type: "not", node: identifier } : identifier;
}

export function defaultWhenCondition(): KeybindingWhenNode {
  return { type: "identifier", name: DEFAULT_WHEN_VARIABLE };
}

export function defaultWhenGroup(operator: BooleanOperator): KeybindingWhenNode {
  return {
    type: operator,
    left: defaultWhenCondition(),
    right: { type: "not", node: defaultWhenCondition() },
  };
}

export function replaceWhenChild(
  children: readonly KeybindingWhenNode[],
  operator: BooleanOperator,
  target: KeybindingWhenNode,
  next: KeybindingWhenNode,
): KeybindingWhenNode | undefined {
  const index = children.indexOf(target);
  return buildWhenExpressionGroup(
    children.map((child, i) => (i === index ? next : child)),
    operator,
  );
}

/** Removing the last child leaves the default condition. */
export function removeWhenChild(
  children: readonly KeybindingWhenNode[],
  operator: BooleanOperator,
  target: KeybindingWhenNode,
): KeybindingWhenNode {
  const index = children.indexOf(target);
  return (
    buildWhenExpressionGroup(
      children.filter((_, i) => i !== index),
      operator,
    ) ?? defaultWhenCondition()
  );
}
