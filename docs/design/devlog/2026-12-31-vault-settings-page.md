# The Vault page in Settings

The page shows the groups of the Vault beside its entries, and a person can change the name, description, kind, agent rule and
other sites of an entry. Its value is never part of that form.

- **It stays inside the 720 px column.** The settings pages have one column (DESIGN.md 6.2). The groups take 148 px of it, and in a
  narrow window they stand above the entries.
- **The form sends only what changed.** A kind or rule from a newer host stays as it is.
- **The form offers only what the host accepts.** A plain value and an API key can become each other, only an API key has other
  sites, and a card is never used without asking. Only a single value has a Rotate button: the host refuses it for a login, a card
  and a code generator.
- **"Once in each thread" is not offered.** The host asks for every request under that rule. Where it is set already the page
  says "Ask first".
- **No editing on another machine.** `update_secret_metadata` has no machine field, so the page says to open GOAT there.
- **The texts say when GOAT asks.** Values are encrypted before they are saved. In a full access run that a person started GOAT asks
  only when the rule of the secret says so. The Vault fence plays no part in that, so its card no longer says it does. For another machine the page does not claim encryption, because that host can be older.
- **No site is shown as "None".** The `*` read as any site, but `secret.fetch` refuses an entry without one.
- **Close keeps what was typed besides the value, and Cancel forgets it**, as before.

## Activity and sign-in codes

- **A code takes a click each time.** The host writes every call into the activity, so the page never asks for the next code by
  itself. The code is never in component state. It is dropped when it ends, when the window loses the focus, also while the answer is
  on its way, when the page closes, and before the guard would hide it by itself. When the desktop app fails to set up the
  protection from screen capture, the code is not shown. Linux has no such protection, and the code is shown there.
- **One button shows and copies**, so the focus stays on it. For half a second after it changes a click does nothing, because a double
  click would copy the code too.
- **Both go through `command`.** On the page of another machine that client refuses them. The named methods of the client would read the
  Vault of the connected host instead. The page does not offer them there.
- **An activity line can be a use the site refused**, because the host writes it down before the value leaves. The page says so.
- **A line has the name from the list on the page.** The host keeps only the id. An entry that was deleted, or added in another window
  since the list was loaded, has no name there.

## Generated values

- **A generated value can be copied until somebody changes it.** The value fields refuse to copy, and nothing shows a value after it was
  saved. Without this button a password made here could not be entered on the site it is for.
- **The value stands in the input only**, never in component state. The button that copies goes with the first change by the person.
- **Every value the generator can return is equally likely.** A random byte that would favour some characters is drawn again, and so is
  a whole value without one character of each kind. I, l, O, 0 and 1 are left out, because they look alike.
- **A form that clears its value says so with an input event**, so that the button and the hint go away with the value.
- **One menu for length and kind**, so that the row does not need a switch beside it.

## Known limits

- The page does not say whether the Vault is locked, because no client can read that yet.
- Logins, cards and 2FA codes are shown but cannot be added here. That needs `create_vault_item`.
- A browser that is not on this computer sees Edit, Show code and Activity, and the host refuses them with a message in English.
- GOAT's media and voice features read their key without writing it down, so the activity does not list that. The page says so.
- The list of other sites is replaced as a whole, so an older open form can bring back a site that was removed elsewhere.
- A saved value cannot be shown and an earlier password cannot be brought back, because no host can ask for the confirmation yet.
- The time left of a code follows the clock of this device. When it differs from the host's, the code goes too early or too late.
- A rule cannot be taken back to "no rule", because the command has no way to say so.

## Proof

For the groups and the edit form, on `caf5c6ab08`, with goat2 `0bcbb62fd1` merged in:

- `vitest run --project unit --project unit-compiled` in `apps/web`: 12,262 passed, 3 skipped, 2 failed. `FinalScreenshotCard.test.tsx` and
  `ProofTimelineCard.test.tsx` fail in the same way on plain goat2 `0bcbb62fd1` on that machine.
- `check-discipline`, `check:ratchets`, `lint:oxlint`, `check:i18n` and the browser tests of `src/settings/secrets` pass.
- An independent review compared the texts, the form and the Rotate button with the host code and passed.
- `typecheck`, the web build, the entry bundle, `check:frontend` and `check:parity` passed on earlier commits of the branch. Only tests
  changed after them.

For the activity and the codes, on `0ee57ff3a7`:

- The same full run: 12,265 passed, 3 skipped, 3 failed. Two are the ones above. The third, in `keybindingsHost.test.tsx`, ran into its
  time limit of 5 seconds while every core was busy, and passes 6 of 6 times alone, here and on `9aa4fda9f6`.
- `check-discipline`, `lint:oxlint`, `typecheck` and the React Compiler check pass.
- `check:ratchets`, `check:i18n`, the web build with the entry bundle, and the browser tests of `src/settings/secrets` passed on
  `0fb28ddc6c`, and `check:parity` on `d828a6a69e`. Later commits changed only the keys of the button in `SecretCode.tsx`, its clock, three
  obsolete entries of `scripts/surface-parity.json` and this file.
- An independent review ran the races of a code (focus, a hidden page, a refused or late guard, quick clicks, leaving the page)
  against the sources of `e4176ae23d` and `0ee57ff3a7`.

On `db9e3f88c2`, with goat2 `24641117d7` merged in, the ratchets, the other gates above, the web build with the entry bundle and the
1,217 tests of `src/settings` pass. NOT RUN there: the full web suite.

For the generator, on `cf20893539`, stacked on `db9e3f88c2`:

- The 1,292 unit tests of `src/settings` and `src/i18n`, the browser tests of `src/settings/secrets`, `typecheck`, the web build with the entry
  bundle, `check-discipline`, `check:ratchets`, `lint:oxlint`, `check:i18n`, `check:parity`, `check:frontend` and the React Compiler check pass.
- The full web run is from `9660d9a83d`: 12,347 passed, 3 skipped, 2 failed, the two named above. Later commits changed only the
  announcement of a repeated copy, one Russian label, two unused imports, the test of the generator and this file.
- The tests fail when the clearing, the button that keeps the focus, the check for a late copy or the repeated announcement is taken out.
- An independent review of `9660d9a83d` passed. NOT RUN: the clipboard and the focus in a real browser window.

NOT RUN: the packaged app, a live host, a screen reader.
