# Moving from Codex

GOAT 2 can bring in the projects and conversations of the Codex apps on a computer. Your Codex files are only read. GOAT 2
does not change, move, lock or delete them, so you can keep using Codex next to GOAT 2.

## Import

1. Open **Settings > Projects & Git**. To import from another linked computer, choose it at the top of the page.
2. Choose **Import from Codex**. The list shows the conversations that are not in GOAT 2 yet, by project.
3. Pick what you want. Archived conversations appear after you turn on **Show archived**.
4. Choose **Import**. You can stop at any time, and what was already imported stays.

You can run the import again later. Conversations that are already here are skipped.

Subagent sessions, `codex exec` runs and sessions that other apps started through Codex are left out. The dialog says how
many there are.

## What happens to a conversation

- **Active conversations** continue in the same Codex session when you send the next message. From then on both apps write
  to that session, so use one of them at a time.
- **Archived conversations** come in archived. When you restore one and send a message, it continues in a new session that
  receives the conversation so far, up to a size limit. The archived original in Codex stays as it is.
- **Conversations without a project** stay without one. You can file them later.
- Turns you took back in Codex stay out. If you had added messages to a turn while it ran, the whole turn stays out.
- Turns you add in Codex after the import do not appear in GOAT 2.
- If you archive or delete a conversation in Codex after importing it, GOAT 2 can no longer continue that session. Unarchive
  it in Codex to go on. After a delete, start a new thread.

A conversation that is running in Codex is not imported. Import it again when its turn has ended. The same goes for one whose
folder is on a drive that does not respond: it is left out until you import again with the drive connected.

## File a thread under a project

Open a thread's menu and choose **Move > Move to project…**, or **Move to project…** in the details panel of an open thread. Pick a project, or **No project** to take the thread out of its
project. Its side chats go along, the conversation stays, and the working folder changes to the project's folder.

A thread cannot move while it is running or while it works in a worktree. Stop it, or switch it to the project folder first.
A Codex thread keeps its session. Another agent starts a new session with the recent history, so a fork made with another
agent stays in its folder: the history it began with would be lost.

## Links between threads

- **Copy thread link** in a thread's menu copies a link you can paste into a message in any thread.
- A link from the Codex app (`codex://threads/...`) works too when that conversation is in GOAT 2.

Pasting either one adds the thread to your message, so the agent can look it up. It can read only the threads it is already
allowed to read.
