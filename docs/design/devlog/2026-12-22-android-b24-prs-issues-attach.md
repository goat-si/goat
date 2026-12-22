# Android native Beta .24, lanes A3 and A6: pull requests, issues, attachments and shares

Branch `goat2_android_b24_p1_a3a6_prs_attach`, based on `pr/android-native-beta23` at e88ae92503, which contains 5fb707c076.
It closes the P1 findings of audit 2524 for these lanes. DV-01 was fixed in Beta .23 and its tests are unchanged and green.

## What changed

- **DV-05, issues.** The detail screen has Edit for the title, description, labels and assignees. Only changed fields are sent, so a save
  does not undo what somebody else changed. The computer sends only the start of a long description. In that case the description is
  locked, because saving the part would delete the rest. One tap on Close issue still closes as completed, and the menu beside it also
  closes as not planned. The detail screen now shows labels and assignees.
- **DV-06, checks, runs and deployments.** Re-run failed checks is under Checks. The Manage sheet lists workflow runs with their jobs and
  can cancel a running one. A deployment that waits for a review can be approved or rejected with a comment. When the list belongs to
  another head than the one on screen, it cannot be approved and says why.
- **DV-07.** Re-run all checks, joining and leaving the merge queue, dismissing a review with a reason, and starting a workflow with its inputs.
  Joining the queue is offered under the rules of the web: the queue is on, auto-merge is not allowed, and the pull request is not held
  by a draft state, a hold label or a HOLD line.
- **NQ-03, files.** A picture over 10 MB chosen through Files now goes out unchanged as a file. The SVG, BMP, TIFF and AVIF half of this
  finding was already fixed in Beta .23.
- **NQ-04, HEIC.** A HEIC or HEIF photo becomes an upright JPEG of at most 2,000 pixels on the long edge, the limit React Native uses. Photos from
  the pickers are converted when they are attached. Shares and every other way in are converted when they are sent. A photo the phone cannot
  decode goes out as a file, as before.
- **NQ-05, large photos.** A photo over 10 MB from the photo picker or the camera is resized the same way.
- **AP-11, shares.** A share with nothing left shows a message that names the files and the reason. A new task from a mixed share says what was
  left out. The messages are existing translated strings, so all nine languages have them.

## Decisions

- The nine new pull request actions are `PullRequestForgeAction`, apart from `PullRequestAction`. Each carries the head, run or review the
  computer requires (`pr_writes_authorization.rs`), so a call without it cannot be written.
- New texts on the pull request and issue screens are English and Korean, as the other texts of these screens are.
- Converted photos are stored with the outbox copies and are deleted after 30 days.

## Proofs

PROOFS

## Open

- A pasted image over 10 MB is still refused (`ThreadComposerPaste.kt`, `BotPastedImages.kt`), and so is a large photo in a bot chat
  (`GoatBotComposerSupport.kt`). Those files belong to other lanes.
- A new issue still takes only a title and a description.
- The texts for a shared text that was too long, and the new pull request and issue texts, are English and Korean only.
- A shared file whose app streams it without any length cannot be measured first. One over 50 MB is accepted and then fails when it is sent.
