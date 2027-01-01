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
   Until the button was there: each GOAT on a computer has its own data folder, and `goat2` alone means the one of Nightly. So the host sends the whole
   command, with the program beside itself and its own folder, quoted for the shell of its computer. The key works for 90 days.
5. Next, a client token of a new kind for this one purpose. Alone it lists GOAT's tools. With the ID of a running Aside turn it
   has the rights of that thread. Today only a full-access token can act as an Aside thread.
6. The button. It replaces the command, and nothing sends the person to a terminal.
   - A press makes the key (5). Settings shows the name, the address and the header line, each with a copy button, in the order and with
     the words of Aside's public help (https://docs.aside.com/help/connectors-and-skills#add-a-custom-mcp-server). The key is shown
     masked and is in the answer to that press only. The person adds the entry, and GOAT looks every 3 s until it is there.
   - Only the window of this computer reaches the routes. The router for other machines does not have them, and no tool of an agent
     calls them. For an Aside of another machine the host refuses, and the text says where to do it.
   - Aside must be open. "Show Aside" brings the running app of macOS to the front. GOAT opens no closed Aside and no page in it.
   - Aside keeps its MCP servers for each of its accounts, so a key belongs to the account it was made for. All rules below count for
     one account. GOAT saves the number the CLI gives the account, such as u1, and no name or mail address. That number stays when somebody
     signs out or signs in with another login, and so do the settings below it, where the entry is. An API token names its
     own account and the CLI does not say which, so there the provider in GOAT stands for the account. When the CLI does not answer with the
     account, nothing is known and nothing is shown. The CLI refuses a word in place of the number, so Settings says that.
   - At most one unused key counts. It ends on Cancel, with the next press, or after 10 minutes. Leaving the page does not end it,
     as the person may be in Aside by then. Cancel, the time and the next press end only a key nobody signed in with. The host decides that
     and saves the first use under one lock. For a key in use the page says that Aside uses it.
   - The clipboard is emptied when the entry is seen, on Cancel or after 2 minutes, and only when it still holds the line with the key.
     A page can read it only with the focus, so it waits until the person is back in GOAT.
   - When Aside signs in with a key of an account that ended or was revoked, Settings says so until one works. A key that GOAT does not
     know changes nothing, and neither does an old one beside a newer key that is in use, such as from a second entry.
   - A full token made by hand names no account. When it acts for a running Aside turn, the host notes the provider of that turn, and
     the page of that provider, which knows its account, no longer says that a key was refused. Listing tools alone does not count. An old
     key that signs in later brings the message back until the next such call.
   - "default" and a blank account are no selection, in flags, environment, folders and skills. The CLI gets neither.
   - The first use of a key ends only the key of Aside it replaces, whatever id the file names.
   - Entries GOAT did not make are never changed.
   - When the person leaves the page, it forgets the key and the host keeps it. Back on the page, a key that Aside has not used yet is named
     first with the time it ends, and a new one is the second choice, as it ends the waiting one. The host never sends a key again.
   - After a revoke Aside still lists the entry, so Settings offers a new key at once. An entry may also have a key made by hand. So the text
     says that only if the entry still has the revoked key it needs a new one, and when GOAT has no key of its own for a listed entry,
     Details offers one without calling the entry broken. The page says "connected" after a press only once the new key was used.
   - Details lists the keys of the account, and those of an account that no other provider in Settings has, with
     their dates, and can revoke one after a question. Only this ends a key in use. Another machine gets no list.
   - 14 days before the key in use ends, Settings offers a new one. The old one works until Aside signs in with the new one, and is
     revoked then.
   - An entry that Aside has already is edited, not added again, so only the header line is shown for it.
   - A sign-in with a key that counts proves more than a look that found no entry, such as one with another name for this computer. For 10
     minutes after it Settings says only that Aside has used its key, with the keys and without the button. After that, or once
     the key is revoked, the button is back. The notice in a thread does not know about the sign-in.
   - A task that still runs in Aside may bring the old key. That is no sign of a wrong entry once a newer key is in use.
7. A look that comes too late is kept for up to 10 minutes and is told before the first text of the next turn. This replaces the last
   part of 4. At worst a person who has just added the entry reads one notice too many.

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
- The button on a throwaway host with a fake CLI and a real browser: the copied line signed in at the host's MCP address and listed
  goat_call, Settings changed to connected by itself, and the clipboard was empty. After the key was revoked the same line got 401, and
  Settings said so. After Cancel no key counted. The key was neither in the page nor in the log of the host.
- Two accounts of a fake CLI on a throwaway host, in a real browser with sign-ins at the host's MCP address: making, using and revoking a key
  of one changed neither the key nor the page of the other. Leaving the page and coming back named the waiting key, a new key for the
  other account left it alone, and its first use changed the page by itself.
- NOT RUN: a real Aside turn, Aside's own form, "Show Aside", Linux, Windows, web tests that need a Playwright browser.

## Known limits
- That a key was refused is known only until the host restarts, and again when Aside signs in the next time.
- A slow computer that needs more than 2 s for the first questions shows nothing until the next look.
- A session on another machine (`--host`) is not checked.
