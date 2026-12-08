// GitHub's documented GraphQL primary rate-limit cost, computed from a query's text (RL-C1 scenario).
// https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api
// "Calculating a rate limit score": add up the requests needed to fulfil each connection, assuming
// every one reaches its first/last limit (a nested connection needs one request per parent node),
// divide by 100, round to the nearest whole number; the minimum is 1. The real answer is GitHub's
// rateLimit.cost; this reproduces the formula for a fake transport.
import { Kind, parse, type FragmentDefinitionNode, type SelectionSetNode, type ValueNode } from "graphql";

export interface GraphQlCost { readonly cost: number; readonly requests: number; readonly operation: string }

export function gitHubQueryCost(query: string, variables: Record<string, unknown> = {}): GraphQlCost {
  const document = parse(query);
  const fragments = new Map<string, FragmentDefinitionNode>();
  for (const definition of document.definitions) if (definition.kind === Kind.FRAGMENT_DEFINITION) fragments.set(definition.name.value, definition);
  const operation = document.definitions.find((definition) => definition.kind === Kind.OPERATION_DEFINITION);
  if (operation === undefined || operation.kind !== Kind.OPERATION_DEFINITION) throw new Error("no operation");
  const value = (node: ValueNode): unknown =>
    node.kind === Kind.VARIABLE ? variables[node.name.value]
      : node.kind === Kind.INT ? Number(node.value)
        : node.kind === Kind.BOOLEAN ? node.value : undefined;
  let requests = 0;
  const walk = (set: SelectionSetNode | undefined, multiplier: number): void => {
    for (const selection of set?.selections ?? []) {
      const skipped = (selection.directives ?? []).some((directive) => {
        const condition = directive.arguments?.find((argument) => argument.name.value === "if");
        const flag = condition === undefined ? undefined : value(condition.value);
        return (directive.name.value === "include" && flag === false) || (directive.name.value === "skip" && flag === true);
      });
      if (skipped) continue;
      if (selection.kind === Kind.INLINE_FRAGMENT) { walk(selection.selectionSet, multiplier); continue; }
      if (selection.kind === Kind.FRAGMENT_SPREAD) { walk(fragments.get(selection.name.value)?.selectionSet, multiplier); continue; }
      if (selection.name.value === "rateLimit") continue;
      const limitArgument = selection.arguments?.find((argument) => argument.name.value === "first" || argument.name.value === "last");
      const limit = limitArgument === undefined ? undefined : Number(value(limitArgument.value));
      const children = selection.selectionSet?.selections ?? [];
      // A connection selected for its counts alone still needs one request to resolve.
      const connection = limit !== undefined || children.some((child) => child.kind === Kind.FIELD && ["nodes", "edges", "totalCount", "filteredCount", "pageInfo"].includes(child.name.value));
      if (connection) {
        requests += multiplier;
        walk(selection.selectionSet, multiplier * (limit !== undefined && Number.isFinite(limit) && limit > 0 ? limit : 1));
      } else walk(selection.selectionSet, multiplier);
    }
  };
  walk(operation.selectionSet, 1);
  return { cost: Math.max(1, Math.round(requests / 100)), requests, operation: operation.name?.value ?? "anonymous" };
}

