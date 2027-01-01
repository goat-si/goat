# GOAT's tools in Aside: noticing, and later connecting

## Goal
A person learns that their Aside agent has no GOAT tools, and can connect them with one button that only a person can press.

## Baseline & Audit Evidence
Baseline `31e4a6814f`, CLI 2.26.1224.1830 on macOS.

- Aside takes no MCP servers for one session, so GOAT gives its bridge none (`BuiltinMcpTransport::None`). The agent has GOAT's
  tools only when Aside itself has an entry for GOAT's MCP server. Without it nothing said so.
- `aside repl` can read the entries with `aside.settings.get('mcp')`: address, on or off, and the tools Aside last listed. Seen: 145 ms.
- The CLI has no command that adds an entry. Opening the MCP settings from `aside repl` brought Aside's own settings window to the
  front, and the CLI could neither fill nor close it. So a person has to add the entry.
- Tools of a new entry were seen from the next message on, not in the running turn.

## Decisions
1. Notice (this change). GOAT compares the address of its own MCP server with the entries. The name does not count, and
   `localhost` is `127.0.0.1`. States: listed, no entry for this GOAT, off, no tools listed, another GOAT on this computer, wrong
   address (`[::1]`, where the host does not listen, or a slash at the end, which it answers with 404). An entry with another
   host name, such as a tunnel or `0.0.0.0`, is no entry for this GOAT. Anything else is unknown, shows nothing and is not kept.
   The host has two MCP addresses. Its own agents get one on a random port, and programs outside GOAT use the one on the main port.
   Aside is such a program, so the thread and Settings both compare with the second one.
2. The script compares inside Aside and prints one word. No name, address or sign-in of a server leaves Aside, because an
   address may hold a secret too.
3. It runs only with a current CLI, for the Aside of this machine and while the app runs. It gives up after 2 s. In a thread it runs
   beside the turn and is dropped with it. A found entry counts for 10 minutes.
4. A thread says it once, also after a failed turn and a restart. A notice ends the answer before it and takes its mark as the
   final answer, so it comes only before the first text or tool of a turn. Nothing waits for the look. One that takes longer is
   dropped, and the next turn looks again, because an old result could be wrong by then.
   Settings > Providers > Aside shows a problem above the account, and "GOAT's tools are listed" in Details. It does not say
   "connected", as a list does not prove that the key may act in a thread. No button is shown before it works.
   The key is a local client token with full access from `goat2 auth client create`. A token of Remote MCP Connect is for the
   gateway and does not work at this address.
   Each GOAT on a computer has its own data folder, and `goat2` alone means the one of Nightly. So the host sends the whole
   command, with the program beside itself and its own folder, quoted for the shell of its computer. The key works for 90 days.
5. Next, a client token of a new kind for this one purpose. Alone it lists GOAT's tools. With the ID of a running Aside turn it
   has the rights of that thread. Today only a full-access token can act as an Aside thread.
6. Then the button. GOAT opens Aside's settings, shows the values to copy, and the person adds the entry. It is not reachable for an agent.
   A token that is never used is revoked. Entries GOAT did not make are never changed.

## Verification
- The script in Node with 16 lists of made-up entries, among them two for one address, a slash at the end, other ports and hosts.
  No test in the repository runs it, since the fake CLI is a shell script.
- The script as it is in the code, read-only against a real Aside with two local HTTP entries: only GOAT's was recognised.
- With a fake CLI: the place of the notice with a fast and a slow look, a failed first turn, and a restart of the bridge.
- A throwaway host with a fake CLI and the address the host itself gives the bridge: Settings and the thread agreed for a missing
  entry, one that is off, one without tools, one of another GOAT, one with `[::1]`, a correct one, and a correct one after
  a restart of the host. The first version gave the bridge the random address, and a correct entry would have been called missing.
  `asides_tool_list_does_not_depend_on_a_running_turn` now fails when that happens.
- A throwaway host with a fake CLI: the notice came once in two turns, the route and the settings row said missing. The first run
  showed no notice, because the engine drops one without a severity. The bridge test now asks for it.
- Tests and clippy with `--all-targets` of the changed crates on macOS, web tests of the providers, typecheck, translations.
- NOT RUN: a real Aside turn, Linux, Windows, web tests that need a Playwright browser.

## Known limits
- A key that GOAT refuses is not told apart yet. Aside keeps its last list of tools, so such an entry can still count as connected.
- A slow computer that needs more than 2 s for the first questions shows nothing until the next look.
- A session on another machine (`--host`) is not checked.
