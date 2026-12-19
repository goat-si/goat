# Android Inbox actions

RN reference: `apps/mobile/src/features/workspace/InboxTabScreen.tsx` at `origin/goat2`.
The existing queue model supplied no default approval choices. RN lines 95–110
use `accept`, `acceptForSession`, and `decline`, with the labels Allow once,
Allow session, and Decline. The preview used a different session decision.

The `InboxQueueRulesTest.approvalDefaultsMatchProviderDecisions` assertion failed
before the change and passed afterwards with `:app:testPreviewDebugUnitTest`.
The action cards, undo, question drafts, Focus, full flavor gate and screenshots
remain in progress.
