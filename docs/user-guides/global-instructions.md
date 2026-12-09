# Global Instructions and Memory

Global Instructions let you write standing rules that apply across **all bots and threads** in GOAT — for example, your preferred language, response style, or execution habits.

## Where to Edit Global Instructions

1. Open **Settings → General → Global Instructions** (`#global-instructions`).
2. Write or edit your standing rules and click **Save**.
3. You can also inspect or manage the underlying file (`MEMORY.md`) and full memory history in **Settings → Memory & Storage**.

## Budget, Scope, and Precedence

- **Injection budget**: GOAT automatically injects up to **2,500 characters** of `MEMORY.md` into every standard bot and thread session. Keep rules concise so nothing important is truncated.
- **Precedence order**: `System rules > Your current message > Per-bot instructions > Global instructions`.
- **Isolated threads & bots**: Any bot or thread that has shared memory excluded (isolated mode) does **not** receive `MEMORY.md` global instructions.
- **Per-bot instructions**: To customize a single bot without affecting others, open **Settings → Bots & Channels → [Bot] → Instructions**.

## Updating Global Instructions Through Chat

You can also ask GOAT Bot directly to save a global rule (for example, *"Apply this rule to all bots and threads"*). GOAT Bot updates `MEMORY.md` using `memory.remember` (`scope: "global"`) or `memory.edit` (`path: "MEMORY.md"`).
