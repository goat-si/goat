# GitHub CLI account choice per host

GOAT can list signed-in gh accounts and save a preferred login per GitHub host in `githubAccountChoices`. The source control Settings picker clears a host's choice by selecting the active gh account. When a login is chosen, GOAT asks gh for that user and verifies that the token identifies the same login. A missing or mismatched login fails closed and points to `gh auth login` or Settings. Each snapshot reads the token again; no token is included in status discovery.

Stored credentials remain first in the read resolver order. Environment tokens such as `GH_TOKEN` remain ahead of gh's stored logins for reads, so a configured account choice does not apply to a read using an environment token. GitHub CLI actions and publishing bind the selected gh account's verified token into that child only. GitLab routing remains unchanged. Status discovery requests JSON on newer gh and uses its text status on older versions.

Verification on Linux: the forge suite and Clippy passed at the backend checkpoint; contracts generated artifacts and suite passed; settings registry and persistence tests passed; web typecheck, ratchets, i18n and the account picker Chromium test passed. Final integration and host wiring evidence is reported with the branch handoff. Independent security review and a post-merge run on macOS remain for the landing lane.
