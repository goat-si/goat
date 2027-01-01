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

## Proof

On `60dc82321b`, based on goat2 `51cca23a12`:

- Typecheck of the web app and the client, the web build with the entry bundle, `check-discipline`, `check:ratchets`, `lint:oxlint`,
  `check:i18n`, `check:parity`, `check:frontend` and `check-web-flat` pass.
- 422 tests of `runtime/shared` in the client pass, and the unit tests of `src/browser`, `src/components/preview` and `src/i18n` in the web app.
- The browser tests of the address and of the remote browser passed on `9aca8ea627`. No file of the web app changed after it.
- An independent review passed. It compared about 140 inputs with the two older sets of rules. Two earlier versions failed it: in one the
  moved field had lost its styles, in the other two new tests failed.

NOT RUN: the full web suite, the packaged app, a real remote machine, Safari, Firefox, a screen reader.
