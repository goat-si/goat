# N18-301 Android live thread models

Android base c2a7bce15f31, stacked after live roster 2983d66eaa9 and attachment integration 120dbc33378. The preview still explicitly selects its fixture. The live surface uses the catalog label, the reported model or “Choose model” in that order, following apps/mobile/src/components/ComposerModelControl.tsx at origin/dev bd37d35b333b:40 and RN 262794c8b540:114.

## Plan and audit

- Track engine.modelSelection per scoped thread from cards, read_page and thread.created, thread.changed and provider.switched events. Ignore older model records. Enrich the selection as the provider catalog arrives.
- Preserve instance identity and decline unknown or ambiguous picker choices. Only publish an explicit change after the host accepts it.
- Persist a required change_thread payload with the queued message, serializing configuration and delivery per computer. Send only the inner send_input params after acknowledgment. Keep the original submission ID across retries. Reject missing RPC request identifiers.
- Check unknown, late catalog, older frame, ambiguous provider and a refused queued model followed by retry. A06 owns any further picker changes.

## Proof

LiveThreadModelTest was red before implementation on both assertions, showing the fabricated Claude model and zero model changes on reconnect. The two tests passed after the change. The combined :app:testPreviewDebugUnitTest run selected LiveThreadModelTest, LiveBotRosterTest, LiveMessageDeliveryTest, LiveAttachmentUploadTest, M3IntAndroid*Test, ThreadViewModelAndParserTest, OptionAModelPickerTest and QuestionAttachmentsLogicTest. It passed 86 tests in 13 suites without failures, errors or skips. Gradle ran serially with CI=true --no-daemon -Pandroid.builder.sdkDownload=false -Pkotlin.daemon.jvmargs=-Xmx6g and the installed JDK 17.

NOT RUN: live device, native Pen, full gate, CI and independent pre-merge review. On the integrated head open two hosts with colliding thread IDs, verify each reported model, change one, disconnect, queue and reconnect. Verify the receiving host sees the requested provider and effort before the message. Reject a model change and confirm no send occurs.
