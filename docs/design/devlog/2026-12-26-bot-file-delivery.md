# Files a bot delivers (2026-12-26)

Owner report: a .docx or .hwp the bot made did not show under its message, and the phone could not open or save it.

## What was wrong

1. A reply could not carry a file. Assistant messages have an "attachments" field, but nothing on the host filled it.
   "thread.send_attachments" adds files to an input, so the bot could only write a path, which opens nothing on a phone.
2. The iPhone and Android bot chats dropped the files of a bot message. The coding threads read them.
3. Android never found an app for a document. The manifest did not declare that GOAT opens documents, so Android 11 and
   later hid Word and Hancom Office, and .docx and .hwp were sent with a generic type no app takes.
4. The desktop row had no size, no failed or gone state, and no way to the saved file.

## Decisions

- "attachment.deliver" copies files into the thread and attaches them to the run's final message. The host holds the
  latest possible answer until the run ends, so words and files are one message: clients fold everything before a run's
  last message, and a separate files message would have folded the answer away.
- When the final words are hidden (a closing "Sent.", NO_REPLY), the files still show.
- Clients fetch by attachment id from the thread. A path in the text gives no access.
- A full-access thread may also deliver from the person's home folder. Hidden names, ~/Library (except iCloud Drive),
  AppData and GOAT's data folders are outside. Links, secret names, other threads' files and files whose contents hold
  keys are refused. Other threads keep the narrower roots.

## Limits

50 MB per file, 10 MB per image, 8 files per call, 32 per reply. Files waiting for a reply are lost if the host stops
before the run ends, and so is an answer held for them that finished in that moment. A person's next message, or work
after the answer, sends the held answer without its files, and the files follow as a message of their own at the end of
the run. A folded turn then keeps the words too (replay_fold.rs, turnFolds.ts). On a phone, a coding thread may still
fold them. The secret scan and the copy open the file separately, so a file changed in between is not scanned again.
