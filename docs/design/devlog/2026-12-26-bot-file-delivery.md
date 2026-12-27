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
fold them. A plan that closes after a held answer stands before that answer in the log.

## Security review of 2026-12-27

An independent review of the merge with goat2 at 9965b10b3dd found three ways around the limits of the home folder. All are closed:

- The secret scan read the path, and the copy opened it again, so a file swapped in between was sent unscanned. The bytes of the
  open file are now scanned too, and they must be the ones its digest was taken from (outbound_upload_guard.rs,
  "check_admitted_files").
- A hard link gave a private file a second name in an open folder. A file with more than one name is refused in the home folder
  (agent_files.rs, "open_checked").
- Only the mode of the thread was read, which the person can change while a run is active. The run must have started with full
  access and its thread must still have it (agent_attachments.rs, "reply_reaches_home"). For a file from the home folder the
  question is asked again right before it joins the reply, with nothing waiting in between.

Hard links in a workspace are still sent, as before this work. The rule for a workspace belongs to every attachment, build tools
and package managers make such links there, and whoever can make one can read the file and copy it.

"thread.send_attachments" and "origin.report" still scan by path only. They do not reach the home folder.

NOT RUN: the hard-link count on Windows (GetFileInformationByHandleEx), which was written without a Windows build.
