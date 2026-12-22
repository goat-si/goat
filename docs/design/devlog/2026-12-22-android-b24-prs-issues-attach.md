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

- JDK 17.0.21.1, without the generated Rust bindings.
- Red first: Beta24PRsIssuesAttachTest uses only names Beta .23 also has. On the production code of e88ae92503, 24 of its first 25 tests
  failed, at least one for each of the seven findings. The one that passed guards undecodable photos.
- Full `testPreviewDebugUnitTest` with its Compose task on 4b305e7bf3: 0 failed. The result of the final commit is in the lane report.
- An earlier full run failed twice. One was a 600-line limit for the pull request detail folder, fixed by moving code. The other was
  `Beta21FeedForkApprovalsMediaGenTest`, hit by a preferences read that an earlier test had left running. It passed in the next run.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- Independent review (Claude Sonnet 5.6, high) of e88ae92503..4b305e7bf3: passed in round 1, no P0 or P1. The commit after it fixes three of
  its four P2 findings and eases the fourth. That commit was not reviewed.
- The new screens were rendered headless in Light and Dark and looked at.

NOT RUN: an emulator or a phone, a real HEIC file (Robolectric has no codec, so a PNG stands in), a live GitHub repository, the dev and
production variants, and the build with the Rust bindings.

## Open

- Images over 10 MB are still refused when they are pasted (`ThreadComposerPaste.kt`, `NewTaskDraftScreen.kt`, `BotPastedImages.kt`), dropped
  (`AdaptiveDragDropHandoff.kt`) or picked in a bot chat (`GoatBotComposerSupport.kt`). Those files belong to other lanes.
- A GIF or WebP over 10 MB is still refused by the photo picker, because a JPEG would keep only its first picture. From a share it goes out
  whole, as a file.
- A converted photo is deleted after 30 days even when a draft or a waiting message still uses it.
- Starting a workflow asks no second question after the form, unlike the web.
- An issue with more than 30 labels cannot have one taken off, because one write holds at most 30.
- A new issue still takes only a title and a description.
- The texts for a shared text that was too long, and the new pull request and issue texts, are English and Korean only.
- A shared file whose app streams it without any length cannot be measured first. One over 50 MB is accepted and then fails when it is sent.
