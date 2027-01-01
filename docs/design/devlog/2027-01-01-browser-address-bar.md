# The address bar of the browser panel

## Decisions

- **Text that looks private is never searched for.** A password with a space in it (`user:pa ss@host`) did not read as an address and went to
  the search engine. So did files, scripts and page content with a space. They are refused now with a message.
- **One set of rules.** The remote browser had a copy that kept `user:password@` in the address it sent to the host and remembered. The copy
  is deleted, and both browsers use `resolveAddressBarInput`.
- **The end of the host is always in sight.** `accounts.google.com.evil.example` belongs to `evil.example`, and a cut at the right hid just that.
  The toolbar of a remote browser gives up the path first and then the start of the host. The permission card shows the whole host.
- **No list of public suffixes in the page.** It has 66 KB, and with the end of the host in sight it is not needed.

## Known limits

- The rules lean towards refusing. A search such as `10:30 bob@example.com` is refused, because it looks like a name and a password.
- A path without a scheme, such as `/etc/passwd` or `~/notes.txt`, is still a search.
- The address bar of a local tab in the desktop app still cuts a long host at the right.
- Google as the default for tabs in the person's own Chrome is not built. The setting cannot tell a choice of DuckDuckGo from the default.
