# Playbook: Large Native Accessibility Trees

Use this playbook when `app.observe()` hits `tree_limit`, returns `truncated: true`, includes `read:cut`, or targets a dense native window (IDEs, spreadsheets, file managers, long chat histories, Electron workspaces).

## 1. Progressive slicing (cheapest first)
1. **Shallow map**: call `await app.observe({ depth: 2 })` or `await app.observe({ depth: 3 })`. Omitted subtrees show `(+K)` child counts while keeping toolbar and top-level structure visible.
2. **Same-read subtree drill-down**: call `await app.observe({ within: n })` to expand `[n]`'s subtree from the **same** read without sending a fresh driver walk; element numbers stay valid until a replacing read or input.
3. **Pagination**: when `omitted` lists remaining items, call `await app.observe({ after: n })` to page through the same read while keeping earlier `obs.ref(n)` handles valid.
4. **Controls only**: use `await app.observe({ interactiveOnly: true })` to skip static layout noise.
5. **Targeted query**: use `await app.observe({ query: { role, name, text, id } })` to search up to 4,096 elements and return matches with their ancestor chain.

## 2. Readback honesty on partial trees
- Always inspect `complete`, `truncated`, `omitted`, `incompleteSearch`, and read evidence (`read:cut`, `read:filtered`, `read:incomplete_search`, `read:degraded`).
- **Absence rule**: a miss in a truncated, filtered, or incomplete read NEVER proves an element is absent. Narrow the query, drill into the relevant container with `within`, or take `await app.screenshot()` when accessibility data is missing or degraded.

## 3. Stable addressing
- Prefer `{ id }` (language-independent accessibility identifier) or `obs.ref(n)` handles across awaits rather than raw numbers when list rows shift dynamically.
- Request `await app.observe({ diff: false })` only when you need fresh complete numbering after heavy DOM/tree churn.
- Verify each step with `await app.observe({ mode: "diff", deltaOnly: true })`: it returns only the `added`, `changed` and `removed` nodes of a large window. Every read after input walks the window again, so it saves tokens there, not time. Repeated with no input in between, `basis: "notifications"` with `unchanged: true` skips the walk, for at most 1,000 ms after a tree read, and says only that the app reported no change.
- If it returns `resetReason`, the read could not be compared or most rows changed, and `text` holds the ordinary read.
