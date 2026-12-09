# Reporting a Problem and Sharing Redacted Diagnostics

You do **not** need a GitHub account or developer tools to report an issue in GOAT.

## How to Open Report a Problem

- Click your **account avatar** at the bottom-left of the sidebar and choose **Report a problem**.
- Or open **Help & docs** from the same menu and click **Report a problem**.
- Or open **Settings → General** (Related links) or **Settings → Security & System → About**.

## What You Can Include

1. **Category & description**: Pick what kind of issue happened (`Something broke`, `Confusing`, `Missing feature`, `Wrong docs`, or `Other`) and describe it in plain words.
2. **System diagnostics (on by default)**: App/host version, OS, host health summary, and recent redacted host warnings/errors.
3. **Current thread outline (on by default when a chat is open)**: Structural summary only (turn counts and tool outcomes — no message text).
4. **Redacted chat transcript (off by default)**: Optional recent messages from the active conversation with private data stripped automatically.

## Privacy and Automatic Redaction

Before you copy or download anything, GOAT builds the bundle on your local host and runs a multi-pass scrubber that removes:
- API keys, bearer tokens, passwords, JWTs, PEM blocks, and secret fields (across both values and JSON keys)
- Local home folder paths, usernames, hostnames, data directories, and workspace roots
- Email addresses and URL query/fragment parameters

You can expand **Inspect exact bundle** inside the dialog to review every single line in Markdown or JSON before clicking **Copy report (Markdown)**, **Download .md**, or **Download .json**. Nothing is uploaded automatically.
