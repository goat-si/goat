# The address bar of the browser panel

## Decisions

- **Text that looks private is refused with a message and not searched for.** A password with a space in it (`user:pa ss@host`) did not read
  as an address and went to the search engine. So did files, scripts and page content with a space.
- **The rules look at shape, so that ordinary searches still work.** "JavaScript: The Good Parts", `site:` and `from:` with an email address, a
  time with an email address and `@types/node` are searched for.
- **`https:/host` and `https:host` open the host.** "https" was read as the name of the host before.
- **One set of rules.** The remote browser had a copy that kept `user:password@` in the address it sent to the host and remembered. The copy
  is deleted, and both browsers use `resolveAddressBarInput`.
- **The end of the host is always in sight.** `accounts.google.com.evil.example` belongs to `evil.example`, and a cut at the right hid just that.
  The toolbar of a remote browser gives up the path first and then the start of the host. The permission card shows the whole host.
- **No list of public suffixes in the page.** It has 66 KB, and with the end of the host in sight it is not needed.

## Known limits

- The address in the toolbar of a remote browser is the one the person opened last, as before. The host does not report where the page went
  after a link, a redirect or a step of the agent.
- Some searches are refused, because they look like a password, a script or a path: `re:Invent bob@example.com`,
  `error:cannot install react@19.3.0`, `JavaScript: Array.map() vs forEach()` and `file: .gitignore syntax`.
- Still searched for: a path without a drive or a scheme (`/etc/passwd`, `~/notes.txt`), HTML as text, `javascript: document.cookie`, and a
  password that stands after other words (`ssh user:pass@host`), after a space (`user: pa ss@host.com`) or, with a space in it, before a host
  without a dot.
- A user named like a search word, as in `author:pa ss@example.com`, is not recognised.
- In forced colors the field shows the start of a long host, as any input does.
- The address bar of a local tab in the desktop app still cuts a long host at the right.
- Google as the default for tabs in the person's own Chrome is not built. The setting cannot tell a choice of DuckDuckGo from the default.
