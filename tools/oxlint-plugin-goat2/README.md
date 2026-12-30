# @goat2/oxlint-plugin

GOAT 2's oxlint JS plugin: eight AST rules for performance, rendering and platform pitfalls that ordinary lint rules miss.
The root `.oxlintrc.json` loads it through `jsPlugins`, and its rules are named `goat2/<rule>`.

```sh
pnpm lint:oxlint                                # lint the repository with the root .oxlintrc.json
pnpm --filter @goat2/oxlint-plugin test         # rule tests (oxlint RuleTester) and a live CLI run
pnpm --filter @goat2/oxlint-plugin typecheck    # the plugin's JS checked against @oxlint/plugins types
```

The plugin is plain ES modules with JSDoc types, so oxlint loads it on any supported Node version without type
stripping. Every path check compares forward-slash paths relative to the lint's working directory, so the rules
behave the same on Windows and POSIX. Test files, test harnesses and fixtures are skipped unless a rule's
`checkTests` option is on.

## Rules

| Rule | Reports | Options |
|---|---|---|
| `store-selector-hygiene` | `use*Store()` with no selector, identity selectors (`s => s`), selectors returning a whole keyed map (`s => s.threadsById`), and selectors that build a new object, array, function or iterator on every call without `useShallow` or an equality function | `selectorlessHooks` (snapshot hooks from other files), `storeHookPattern`, `hotMapPattern` (default `ById$`), `atomHooks`, `apiHooks`, `shallowWrappers`, `ignoreHooks` |
| `ime-enter-guard` | `onKeyDown` / `onKeyPress` on a text `<input>`, `<textarea>`, contentEditable element or a listed wrapper component that acts on Enter (or keyCode 13) without reading `isComposing`, keyCode 229, a composing/composition ref or a guard helper (`isImeComposingEvent`); `<ImeInput>`, `<ImeTextarea>` and `<ComposerPromptEditor>` are exempt. The root config lists the web `Input`, `InputGroupInput` and `Textarea` wrappers | `components`, `exemptComponents`, `guardFunctions` |
| `no-quadratic-buffer-concat` | Accumulators re-copied on every pass of a loop or stream `data` listener: `acc = Buffer.concat([acc, chunk])`, `new Uint8Array(acc.length + chunk.length)`, `text += chunk` on a string declared outside the loop; accumulators the loop also drains (line splitters, bounded windows) are left alone | |
| `no-inline-schema-compile` | `Schema.Struct` / `z.object` / `new RegExp` built in a component or hook body (array callbacks and render props included) or in a per-frame handler (`onScroll`, pointer moves, `requestAnimationFrame`, animated-style worklets); a capitalized function counts as a component when it renders JSX or calls a hook | `schemaNamespaces`, `schemaBuilders`, `zodNamespaces`, `zodBuilders`, `regExp` |
| `no-raw-host-wire-bypass` | Under `apps/web/src/features/`: `new WebSocket(...)` and imports of the host command channel (`ws`, the Pen wire codec, Pen socket transports, the web host transport, the phone's Pen socket); type-only imports are fine | `paths`, `forbiddenImports` (regular expressions over the specifier, or `{ module, allowNames }`) |
| `no-unregistered-mcp-tool` | TypeScript bridges defining MCP tools by hand: `registerTool` with a literal name or inline schema, `server.tool("name", ...)`, `ListTools` / `CallTool` request handlers, literal `{ name, inputSchema }` descriptors; the catalog under `crates/goat2-host-mcp-catalog` and its codegen are exempt | `allow`, `registrationMethods` |
| `no-hermes-unsupported-apis` | In `packages/goat2-client`: Intl members Hermes lacks (`Intl.Segmenter`, `Intl.PluralRules`, ...), `structuredClone`, `URLPattern`, `WeakRef` / `FinalizationRegistry`, unless feature-tested or marked `hermes-safe: <reason>`; and `import()` inside a React component or hook | `paths`, `intl`, `globals`, `weakGlobals`, `dynamicImportInReact` |
| `no-ambiguous-react-keys` | Keys that can meet the same key on a sibling: two child slots of one element with one key; a fragment of slots where a local element has a bare id beside a value from elsewhere; an exported helper or hook returning an element with a bare id; `key={path \|\| "literal"}` in a list. A prefix (`queued-${id}`) settles each, also for two slots whose conditions never overlap. Not seen: spread props, `??` fallbacks, and private helpers called outside a list | |

Every rule also takes `checkTests` (default `false`).

## Baseline

Every rule is an `error` in the root `.oxlintrc.json`. Code that broke a rule before the plugin landed is listed per
rule in `overrides` at `warn`, so it stays visible in `pnpm lint:oxlint` without failing it. When a file is fixed,
delete its entry; never add one. An overrides entry replaces the rule's options, so a baseline entry repeats them
(`["warn", { ...the same options }]`). The entry relaxes the whole rule for that file, so a burn-down lane fixes the
file and deletes the entry rather than adding code to it. A deliberate exception in new code carries a reason:
`// oxlint-disable-next-line goat2/<rule> -- <why this one is safe>`.


