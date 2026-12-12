// @ts-check
import rule from "../src/rules/no-inline-schema-compile.js";
import { code, ruleTester } from "./helpers.js";

const component = "apps/web/src/threads/ThreadFilter.tsx";
const hookFile = "apps/web/src/threads/useThreadFilter.ts";
const effect = "import { Schema } from \"effect\";";
const zod = "import { z } from \"zod\";";
const perRender = (/** @type {string} */ what, /** @type {string} */ where) => ({ messageId: "perRender", data: { what, where } });
const perFrame = (/** @type {string} */ what, /** @type {string} */ where) => ({ messageId: "perFrame", data: { what, where } });

ruleTester().run("no-inline-schema-compile", rule, {
  valid: [
    { filename: component, code: code(effect, "const Filter = Schema.Struct({ query: Schema.String });", "export function ThreadFilter() { return null; }") },
    { filename: component, code: code("const WORD = new RegExp(\"\\\\w+\", \"u\");", "export function ThreadFilter() { return WORD.source; }") },
    { filename: component, code: "export function ThreadFilter({ q }) { const re = useMemo(() => new RegExp(q, \"i\"), [q]); return re.source; }" },
    { filename: component, code: "export function ThreadFilter({ q }) { return <button onClick={() => find(new RegExp(q))} />; }" },
    { filename: component, code: "export function ThreadFilter({ q }) { useEffect(() => { watch(new RegExp(q)); }, [q]); return null; }" },
    { filename: component, code: "function escapeQuery(q) { return new RegExp(q); }" },
    { filename: component, code: "export function ThreadFilter({ q }) { return /thread/u.test(q); }" },
    {
      name: "a local variable that only shares the Schema name",
      filename: component,
      code: "export function ThreadFilter() { const Schema = makeBuilder(); return Schema.Struct({}); }",
    },
    { name: "a capitalized helper in a .ts file is not a component", filename: "apps/web/src/threads/filters.ts", code: "export function BuildFilter(q) { return new RegExp(q); }" },
    {
      name: "a capitalized helper that renders nothing and calls no hook is not a component",
      filename: component,
      code: "export function EscapeRegex(text) { return new RegExp(text.replace(/[.*+?^$\\{}()|[\\]\\\\]/g, \"\\\\$&\")); }",
    },
    { filename: component, code: "export function ThreadFilter() { const RegExp = SafePattern; return new RegExp(\"x\"); }" },
    { filename: "apps/web/src/threads/ThreadFilter.test.tsx", code: "export function Probe({ q }) { return new RegExp(q).source; }" },
  ],
  invalid: [
    {
      filename: component,
      code: "export function ThreadFilter({ q }) { const re = new RegExp(q, \"i\"); return <p>{re.source}</p>; }",
      errors: [perRender("new RegExp(…)", "the render body of `ThreadFilter`")],
    },
    {
      filename: component,
      code: "export function ThreadFilter({ q }) { const items = useItems(); return items.filter((item) => RegExp(q).test(item)); }",
      errors: [perRender("RegExp(…)", "the render body of `ThreadFilter`")],
    },
    {
      filename: hookFile,
      code: code(effect, "export function useThreadFilter(q) { return Schema.Struct({ q: Schema.Literal(q) }); }"),
      errors: [perRender("Schema.Struct(…)", "the body of hook `useThreadFilter`")],
    },
    {
      filename: component,
      code: code(zod, "export const ThreadFilter = memo(({ q }) => { const shape = z.object({ q: z.string() }); return shape ? null : q; });"),
      errors: [perRender("z.object(…)", "the render body of `ThreadFilter`")],
    },
    {
      name: "an array callback inside a render",
      filename: component,
      code: "export function ThreadList({ items }) { return items.map((item) => <Row key={item} pattern={new RegExp(item)} />); }",
      errors: [perRender("new RegExp(…)", "the render body of `ThreadList`")],
    },
    {
      name: "a render prop",
      filename: component,
      code: "export function ThreadList() { return <List renderItem={({ item }) => <Text>{new RegExp(item).source}</Text>} />; }",
      errors: [perRender("new RegExp(…)", "the render body of `ThreadList`")],
    },
    {
      filename: component,
      code: "export function Feed({ q }) { return <div onScroll={() => mark(new RegExp(q))} />; }",
      errors: [perFrame("new RegExp(…)", "the `onScroll` handler")],
    },
    {
      filename: "apps/web/src/threads/frameLoop.ts",
      code: code(effect, "function loop() { requestAnimationFrame(() => decode(Schema.Struct({}))); }"),
      errors: [perFrame("Schema.Struct(…)", "the `requestAnimationFrame` callback")],
    },
    {
      filename: "apps/web/src/threads/pointer.ts",
      code: "function track(el, q) { el.addEventListener(\"pointermove\", () => mark(new RegExp(q))); }",
      errors: [perFrame("new RegExp(…)", "the \"pointermove\" listener")],
    },
    {
      filename: "apps/mobile/src/features/threads/Header.tsx",
      code: "function animate(q) { return useAnimatedStyle(() => ({ opacity: new RegExp(q).test(\"a\") ? 1 : 0 })); }",
      errors: [perFrame("new RegExp(…)", "the `useAnimatedStyle` callback")],
    },
  ],
});
