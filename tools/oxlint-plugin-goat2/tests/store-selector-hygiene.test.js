// @ts-check
import rule from "../src/rules/store-selector-hygiene.js";
import { code, ruleTester } from "./helpers.js";

const file = "apps/web/src/threads/ThreadRow.tsx";

ruleTester().run("store-selector-hygiene", rule, {
  valid: [
    { filename: file, code: "const id = useThreadStore((s) => s.activeId);" },
    { filename: file, code: "const thread = useThreadStore((s) => s.threadsById[id]);" },
    { filename: file, code: "const thread = useThreadStore((s) => s.threadsById && s.threadsById[id]);" },
    { filename: file, code: "const count = useThreadStore((s) => s.items.length);" },
    { filename: file, code: "const short = useThreadStore((s) => s.title.slice(0, 40));" },
    { filename: file, code: "const pair = useThreadStore(useShallow((s) => ({ a: s.a, b: s.b })));" },
    { filename: file, code: "const pair = useThreadStore((s) => [s.a, s.b], shallow);" },
    { filename: file, code: "const pair = useStoreWithEqualityFn(threadStoreApi, (s) => [s.a, s.b], shallow);" },
    { filename: file, code: code("const selectActive = (s) => s.activeId;", "const id = useThreadStore(selectActive);") },
    { filename: file, code: "const count = useAtomValue(countAtom);" },
    { filename: file, code: "const value = useSyncExternalStore(subscribe, getSnapshot);" },
    { filename: file, code: "const state = useThreadStore.getState();" },
    {
      name: "a store-named snapshot hook defined here without parameters",
      filename: file,
      code: code(
        "function useSnapshotStore() {",
        "  return useSyncExternalStore(subscribe, getSnapshot);",
        "}",
        "export function Row() {",
        "  const snapshot = useSnapshotStore();",
        "  return snapshot.ready;",
        "}",
      ),
    },
    {
      name: "snapshot hooks from other files listed in selectorlessHooks",
      filename: file,
      code: "const auth = useHostedAuthStore();",
      options: [{ selectorlessHooks: ["useHostedAuthStore"] }],
    },
    { name: "test files are skipped", filename: "apps/web/src/threads/ThreadRow.test.tsx", code: "const all = useThreadStore();" },
  ],
  invalid: [
    {
      filename: file,
      code: "const all = useThreadStore();",
      errors: [{ messageId: "missingSelector", data: { hook: "useThreadStore" } }],
    },
    {
      name: "a store created in this file",
      filename: file,
      code: code(
        "const useLocalStore = create(() => ({ open: false }));",
        "export function Panel() {",
        "  const state = useLocalStore();",
        "  return state.open;",
        "}",
      ),
      errors: [{ messageId: "missingSelector", data: { hook: "useLocalStore" } }],
    },
    {
      filename: file,
      code: "const all = useStore(threadStoreApi);",
      errors: [{ messageId: "missingSelector", data: { hook: "useStore" } }],
    },
    {
      filename: file,
      code: "const all = useThreadStore((s) => s);",
      errors: [{ messageId: "identitySelector", data: { hook: "useThreadStore" } }],
    },
    {
      filename: file,
      code: "const all = useThreadStore(function (state) { return state; });",
      errors: [{ messageId: "identitySelector", data: { hook: "useThreadStore" } }],
    },
    {
      filename: file,
      code: "const settings = useAtomValue(settingsAtom, (value) => value);",
      errors: [{ messageId: "identitySelector", data: { hook: "useAtomValue" } }],
    },
    {
      filename: file,
      code: "const map = useThreadStore((s) => s.threadsById);",
      errors: [{ messageId: "wholeHotMap", data: { hook: "useThreadStore", map: "threadsById" } }],
    },
    {
      filename: file,
      code: "const cards = useBoardStore(({ cardsById }) => cardsById);",
      errors: [{ messageId: "wholeHotMap", data: { hook: "useBoardStore", map: "cardsById" } }],
    },
    {
      filename: file,
      code: "const items = useTimelineStore((s) => s.timeline.itemsById);",
      errors: [{ messageId: "wholeHotMap", data: { hook: "useTimelineStore", map: "itemsById" } }],
    },
    {
      name: "useShallow does not make a whole map cheap",
      filename: file,
      code: "const map = useThreadStore(useShallow((s) => s.threadsById));",
      errors: [{ messageId: "wholeHotMap", data: { hook: "useThreadStore", map: "threadsById" } }],
    },
    {
      filename: file,
      code: "const map = useThreadStore((s) => s.threadsByKey);",
      options: [{ hotMapPattern: "ByKey$" }],
      errors: [{ messageId: "wholeHotMap", data: { hook: "useThreadStore", map: "threadsByKey" } }],
    },
    {
      filename: file,
      code: "const pair = useThreadStore((s) => ({ a: s.a, b: s.b }));",
      errors: [{ messageId: "freshAllocation", data: { hook: "useThreadStore", what: "object" } }],
    },
    {
      filename: file,
      code: "const pair = useThreadStore((s) => [s.a, s.b]);",
      errors: [{ messageId: "freshAllocation", data: { hook: "useThreadStore", what: "array" } }],
    },
    {
      filename: file,
      code: "const open = useThreadStore((s) => s.threads.filter((t) => t.open));",
      errors: [{ messageId: "freshAllocation", data: { hook: "useThreadStore", what: "array" } }],
    },
    {
      filename: file,
      code: "const copy = useThreadStore((s) => s.items.slice());",
      errors: [{ messageId: "freshAllocation", data: { hook: "useThreadStore", what: "array" } }],
    },
    {
      filename: file,
      code: "const map = useThreadStore((s) => s[\"threadsById\"]);",
      errors: [{ messageId: "wholeHotMap", data: { hook: "useThreadStore", map: "threadsById" } }],
    },
    {
      name: "a fallback literal is a new array whenever the field is missing",
      filename: file,
      code: "const items = useThreadStore((s) => s.items ?? []);",
      errors: [{ messageId: "freshAllocation", data: { hook: "useThreadStore", what: "array" } }],
    },
    {
      filename: file,
      code: "const ids = useThreadStore((s) => Object.keys(s.threadsById));",
      errors: [{ messageId: "freshAllocation", data: { hook: "useThreadStore", what: "array" } }],
    },
    {
      filename: file,
      code: "const index = useThreadStore((s) => new Map(s.pairs));",
      errors: [{ messageId: "freshAllocation", data: { hook: "useThreadStore", what: "instance" } }],
    },
    {
      filename: file,
      code: "const reset = useThreadStore((s) => () => s.reset());",
      errors: [{ messageId: "freshAllocation", data: { hook: "useThreadStore", what: "function" } }],
    },
    {
      name: "a selector declared elsewhere in the file",
      filename: file,
      code: code("const pick = (s) => ({ a: s.a });", "const picked = useThreadStore(pick);"),
      errors: [{ messageId: "freshAllocation", data: { hook: "useThreadStore", what: "object" } }],
    },
    {
      name: "every return of a block selector",
      filename: file,
      code: code("const view = useThreadStore((s) => {", "  if (!s.ready) return EMPTY;", "  return { a: s.a };", "});"),
      errors: [{ messageId: "freshAllocation", data: { hook: "useThreadStore", what: "object" } }],
    },
    {
      name: "checkTests turns the rule on in test files",
      filename: "apps/web/src/threads/ThreadRow.test.tsx",
      code: "const all = useThreadStore();",
      options: [{ checkTests: true }],
      errors: [{ messageId: "missingSelector", data: { hook: "useThreadStore" } }],
    },
  ],
});
