# Skills and commands of Aside, Grok, fx, Antigravity and other ACP agents

Base: `c425998967987f1f7fcec73af1519785ff117698`. Crates: `goat2-aside-acp`, `goat2-engine-acp`,
`goat2-host-engines`.

## Goal

The `/` and `$` menus show what each ACP agent really offers, a picked entry runs, and a workspace the
person marked as untrusted offers no skills of its own.

## Decisions

- **Aside skills** come from `aside skills list --json` (5 seconds, asked once per bridge). Without an
  answer the bridge reads the headers in `u/<account>/skills/builtin/`. Both leave out `disabled`,
  `siteSpecific` and `metadata.internal` entries and `aside-browser`, the CLI wrapper. No other rule hides
  a skill. No link, pipe or other file of Aside's folder is opened.
- **`/proactive`** is the Ultrabrowse effort of the session: `proactiveMode` over Remote Control, `--effort
  ultrabrowse` over the CLI. Alone it switches the mode and no turn runs. With a task it switches the mode
  on and runs the task. Off returns to the effort from before.
- **Remote Control options** count as applied once Aside accepts them. Before, switching an option there and
  back between two turns could leave Aside on the first change.
- **`skill:<name>`** commands are skills, and `$<name>` runs them. A command the agent tags as a skill under
  the plain name wins over the prefixed one.
- **Trust** is a predicate the host passes to the fx and Grok drivers, because `goat2-engine-acp` (layer 0)
  cannot depend on `goat2-host-kit` (layer 1). Without it a workspace counts as untrusted. Grok then runs
  `grok inspect` from the home folder, so it reads nothing in the workspace, and not at all when the home
  folder is untrusted too. fx skills that link into an untrusted workspace are left out.
- **Session lists in an untrusted workspace** keep only skills whose scope is `user`, `builtin` or
  `plugin`, for Grok, fx, Antigravity and registry agents. A skill without a scope can come from the
  workspace. Lists saved before a restart are filtered again when they are shown.
- **An empty skill list of a session** says nothing about skills, since many agents only list commands. The
  row then keeps the list of the workspace check, or the machine's.
- **Antigravity plugins** are linked into the isolated profile beside the skills. A plugin brings its own
  hooks and MCP servers, as in `agy` itself. Settings, credentials and other MCP servers stay out.

## Open

- The reply format of `aside skills list --json` was not seen. The bridge takes a list, or one under
  `skills`, and otherwise reads the folder.
- NOT RUN: real Aside, Grok, fx and OMP programs. The tests use fakes.
