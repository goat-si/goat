# Repository map (`repo.map`)

`repo.map` returns a ranked outline of a workspace: the files and the signatures other code uses most,
with line ranges, packed into a token budget. It is an on-demand MCP path, reached through
`goat_describe` / `goat_call` (or `goat_repo_map` where an engine lists GOAT tools by name). It is never
injected at thread start, so it costs the resident prompt only its one-line hint.

## When to call it

- Your first look at an unfamiliar repository, crate, package or module.
- Orientation in a thread's repository on another machine: `{ host, threadId }`.
- Before a chain of `ls`, `rg` or `workspace.search` calls that would only tell you where things are.
- After large changes, to see the new shape: a repeat call is cheap.

Zoom in rather than widening the budget:

- `focusFiles`: the files you are editing or reading (workspace-relative). They, and what they use,
  rank first.
- `focusIdents`: the symbols the task names (`RepoMapService`, `ThreadId`). Their definitions and the
  files using them rank first.
- `path`: one folder or file to map instead of the whole workspace.
- `budgetTokens`: keep the default 2048 (range 256-8192). Raise it only for a wide survey.

## When not to call it

- You already know the `file:line` to change.
- The change is a small edit inside one file you already have open.
- You need a function body or the exact code: read the file at the lines the map gave you
  (`workspace.read` or your own file tools). The map shows signatures, never bodies or values.

## Calls

```json
{ "path": "repo.map", "args": {} }
{ "path": "repo.map", "args": { "path": "crates/goat2-host-search", "focusIdents": ["RepoMapService"] } }
{ "path": "repo.map", "args": { "focusFiles": ["apps/web/src/host/client.ts"], "budgetTokens": 2048 } }
{ "path": "repo.map", "args": { "host": "lidge", "threadId": "<a thread on lidge>", "budgetTokens": 2048 } }
```

| Argument | Meaning |
|---|---|
| `path` | Folder or file to map, workspace-relative or absolute inside the workspace. Default: the whole workspace. |
| `budgetTokens` | Token budget of `map` (4 characters per token), 256-8192, default 2048. Never exceeded. |
| `focusFiles` | Up to 64 files being edited or read. Entries that name no mapped file come back in `unmatchedFocusFiles`. |
| `focusIdents` | Up to 64 symbol names the task mentions. |
| `excludeUnranked` | Leave out files no other file references (default `false`). |
| `maxFiles` | Most files shown, 1-1000. |
| `threadId` / `projectId` | Map a direct child's or your own project's workspace instead of your own, as `workspace.*`. |
| `host` | Run on another machine of the mesh. `threadId` is then required and `projectId` is refused. |

## Reading the answer

```text
crates/goat2-host-search/src/repo_map.rs:
  30-34 pub struct RepoMapService
  36-90 impl RepoMapService
    38-41 pub fn shared() -> &'static Self
    74-89 pub async fn map(&self, request: RepoMapRequest, deny: DenyFn, disk_dir: &Path) -> Result<RepoMap, RepoMapError>
crates/goat2-host-search/src/search/rules.rs:
  630-754 impl MessageMatcher
    669-694 pub fn matches(&self, text: &[char]) -> Option<MessageMatch>
```

(Shortened from `{ "path": "crates/goat2-host-search", "focusIdents": ["RepoMapService"], "budgetTokens": 256 }`.)
Each file shows as `path:`, then one line per symbol: `<line>[-<endLine>] <signature>`. Members are
indented under their `impl`, class, trait, interface or protocol, and the members of a focus type come with it. Files come in rank order and
symbols in line order. The other fields:

- `truncated`: more ranked symbols than the budget (or `maxFiles`) holds. Zoom in with focus or `path`.
- `scanTruncated`: the folder held more than 20,000 source files, so some were left out. Narrow `path`.
- `filesScanned`, `filesShown`, `symbolsShown`, `tokens`, `cache` (hits and misses), `elapsedMs`.

## What it reads, and what it never reads

- Parsed with tree-sitter: Rust, TypeScript, TSX and JavaScript (TSX grammar), Swift, Kotlin, Go and
  Python. Markdown gives its headings. Java, C/C++, C#, Ruby, PHP, Scala, Dart, Lua, shell and a few
  others give a keyword outline (`class`, `struct`, `interface`, `def`, `func`, ...).
- Skipped: everything `.gitignore`, `.ignore` and git excludes list; hidden files; dependency,
  cache and build output folders (`node_modules`, `Pods`, `__pycache__`, `target`, `dist`,
  `build`, `coverage`, `out`, ...); lock, minified, generated and binary files; files over 1 MiB.
  A walk visits at most 200,000 entries, and a map ranks at most 400,000 definitions
  (`scanTruncated` beyond that).
- Refused: paths outside the workspace (also through a symlink; symlinks are never followed);
  `.git`, `.env*`, keys, certificates, keystores and credential files; anything GOAT's
  sensitive-path policy refuses; GOAT's own data folder.
- Files are read without following links. On Unix each read opens the root from `/` and every
  name below it with `O_NOFOLLOW`, and keeps the bytes only when the opened file is the one the walk
  saw (same device and inode). A folder or file swapped for a link after the walk is skipped and never
  cached. Windows checks each component before opening it by name, a residual race like the host's
  other Windows reads.
- Signatures stop at a body or value, and the values inside them become `…`. `const API_KEY = "..."`
  shows as `const API_KEY`, and `def fetch(token="...")` as `def fetch(token=…)`. That covers
  string literals and default arguments. Keyword-outline lines keep only their modifiers, keyword and
  name.

## How it works

The work is split across three layers:

- `crates/goat2-repo-map` (layer 0, no GOAT dependency) does the walk, extraction, ranking, packing
  and caching.
- `goat2-host-search` holds the process-wide `RepoMapService`. It runs each map on a blocking
  thread, at most two at once.
- `goat2-host-mcp-dispatch` resolves and checks the caller's workspace the same way
  `workspace.search` does, and adds the host's deny policy.

The steps:

1. **Walk** with the `ignore` crate in name order, applying the skips and refusals above. Past
   20,000 source files the map keeps the focus files first, then code, tests and Markdown, and within
   each takes the first file of every folder before any folder's second, so no folder is left out
   for sorting last.
2. **Extract** definitions and references per file. A definition carries a kind, line range,
   signature and parent container. A function body is searched for references but not for
   definitions, so closures and local helpers stay out. Member accesses (`x.name`) are kept apart
   from plain references. Go's `pkg.Name` counts as a plain reference.
3. **Rank** with PageRank over files, where a file that uses a name votes for the other files
   defining what the name can mean there:
   - only definitions of the same language family: Rust; TypeScript, TSX and JavaScript; Swift;
     Kotlin; Go; Python. Keyword-outline languages reference nothing, so nothing links to them;
   - never `null`, `true` or `false`, which are literals even where a grammar reads them as names.
     Java resolves with Kotlin, and Objective-C and C headers with Swift;
   - for a plain reference, top-level and module definitions, plus the members (of an impl, class,
     trait, protocol, ...) of the containers the file names or declares; a companion's members
     belong to the class around it;
   - for a member access (`x.name`, `.name`), whose receiver is unknown, every definition.

   A vote is weighted by:
   - `sqrt(uses)` split over the definers it can mean, with member accesses at a tenth;
   - the rarity of what is meant, `ln(files / files linking to it)`;
   - x10 for a focus identifier and x10 for a long compound name;
   - x0.1 for `_private` names, standard library names (`Copy`, `setTimeout`) and names defined in
     more than five files;
   - x50 from a focus file.

   Names defined in more than 50 files (`new`, `default`) link nothing. Both counts include every
   language, so a common word stays common in a language that rarely declares it. The teleport
   vector favours focus files and files that define, or are named after, a focus identifier. Each
   file's rank is then spread over the definitions it uses, and its best definition ranks with the
   whole file, so a file used through many definitions still shows. Test files rank at a tenth. Each thing a
   name can mean (its top-level definitions, one container's member, or any of them for `x.name`) is
   a symbol, and a voter weighs all files defining a symbol equally, so each iteration runs over
   symbols: the cost is uses plus definitions, not their product.
4. **Pack** by binary search over the ranked order. The rendering only grows as items are added,
   so the largest prefix whose estimate (characters / 4, rounded up) fits the budget is taken.

**Caching.** Tags are cached per file by `(mtime, size)`. The memory cache is an LRU of 50,000
files. The disk copy lives under `<data dir>/cache/repo-map/`: one private file per workspace root,
at most 32 MiB each compressed and 32 files in all. A scoped or truncated walk updates the saved entries it saw and keeps the rest. A restarted
host reads a warm tree without parsing it again.

Measured on the GOAT 2 repository (2026-12-12, release build, about 17,700 source files): about
3.5 s cold and 0.35 s warm. A 200-file synthetic repository maps warm in well under 150 ms in a
debug build; the crate's test pins that bound.

## Remote (Pen 2)

With `host`, the calling machine checks the arguments and sends `PeerRpcBody::SurfaceRead` to a peer
that advertises `remote_dispatch.repo_map/1`. A peer without it answers `remote_outdated` and nothing
is sent. On the owning machine:

- the thread's launcher, or any full peer, may map that thread's workspace;
- a worker member reaches only the threads it launched (`not_authorized`);
- the answer is redacted with that machine's secrets before it leaves.

## Checks

```sh
cargo test -p goat2-repo-map -p goat2-host-search -p goat2-host-mcp-catalog -p goat2-host-mcp-dispatch
cargo run --release -p goat2-repo-map --example repo_map -- <folder> [budget] [focus-ident...]
```
