import type { Plugin } from "vite";

// packages/contracts declares itself side-effect free, which lets the bundler drop a module nothing reads. Inside a
// module it keeps, every `const X = Schema.Struct(...)` is still a call that may do something, so one used constant
// ships every schema beside it (#7115). This marks each top-level initializer that calls something as pure: the
// bundler then drops the ones nothing reads and keeps the others as written. Statements (the loops that fill the agent
// surface maps) stay, and with them what they read. src/lib/pureContracts.test.ts fails when a contracts module gains
// another top-level statement, or an initializer that assigns, or changes an object it did not make.
const CONTRACTS_SOURCE = /[/\\]packages[/\\]contracts[/\\]src[/\\].*\.ts$/;

interface Node {
  readonly type: string;
  readonly start: number;
  readonly end: number;
  readonly [key: string]: unknown;
}

const FUNCTIONS = new Set(["ArrowFunctionExpression", "FunctionExpression", "ClassExpression"]);
const CALLS = new Set(["CallExpression", "NewExpression", "TaggedTemplateExpression"]);

/** Whether evaluating the expression calls something; a function's body does not run when the function is made. */
function calls(value: unknown): boolean {
  if (Array.isArray(value)) return value.some(calls);
  if (typeof value !== "object" || value === null || typeof (value as Node).type !== "string") return false;
  const node = value as Node;
  if (CALLS.has(node.type)) return true;
  return !FUNCTIONS.has(node.type) && Object.values(node).some(calls);
}

/** The module with each calling `const` initializer wrapped as `/* @__PURE__ *\/ (() => (...))()`, on the same lines. */
export function markPureInitializers(code: string, program: { readonly body: ReadonlyArray<unknown> }): string {
  let out = "";
  let from = 0;
  for (const statement of program.body as ReadonlyArray<Node>) {
    const declaration = (statement.type === "ExportNamedDeclaration" ? statement.declaration : statement) as Node | null;
    if (declaration?.type !== "VariableDeclaration" || declaration.kind !== "const") continue;
    for (const { id, init } of declaration.declarations as ReadonlyArray<{ readonly id: Node; readonly init: Node | null }>) {
      if (id.type !== "Identifier" || init === null || !calls(init)) continue;
      out += `${code.slice(from, init.start)}/* @__PURE__ */ (() => (${code.slice(init.start, init.end)}))()`;
      from = init.end;
    }
  }
  return out + code.slice(from);
}

export function pureContractsPlugin(): Plugin {
  return {
    name: "goat2:pure-contracts",
    apply: "build",
    // After the TypeScript transform, so the code is plain JavaScript.
    enforce: "post",
    transform(code, id) {
      if (!CONTRACTS_SOURCE.test(id)) return;
      return { code: markPureInitializers(code, this.parse(code)), map: null };
    },
  };
}
