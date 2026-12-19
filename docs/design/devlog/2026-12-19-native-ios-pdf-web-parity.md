# Native iOS PDF and web preview parity

## Goal and baseline

Parity rows O1-6651-05, -06 and -11, based on `b7a67265f1a0c9361442963a2c40d27ab77acae3`.
On `origin/goat2`, `apps/mobile/src/components/PdfPreview.tsx:33-64,71-104` gates PDF
navigation and specifies loading and failure copy without a retry button;
`apps/mobile/src/features/files/WorkspaceFileWebPreview.tsx:135-151` retains the web view;
`apps/mobile/src/features/files/ThreadFilesRouteScreen.tsx:826-840` opens the PDF viewer.

## Evidence and open work

- Before O1-6651-06, `swift test --filter FilePdfPreviewTests.testPDFViewInstallsLinkDelegate`
  ran one test and failed because the PDF view had no delegate.
- After installing the delegate, `swift test --filter FilePdfPreviewTests` ran three tests with
  zero failures. A concurrency warning observed in that run was subsequently addressed;
  `swift build --build-tests -Xswiftc -warnings-as-errors` then passed.
- NOT RUN: a separate red-first test for PDF loading and failure copy.
- Before O1-6651-11, `swift test --filter FileWebPreviewTests.testLinkedPDFKeepsWebViewMounted`
  ran one test and failed because the original web view was unmounted. After the change, the
  same test ran once with zero failures.
- Before O1-6651-05, simulator `FileFullScreenPDFTests.testFullScreenPDFUsesQuickLook` ran once
  and failed because the presentation contained no `QLPreviewController`. The updated test also
  verifies the title, staged file and removal on dismissal; the lifecycle assertions were unreachable
  in the baseline because the controller was absent.
- Simulator `xcodebuild test` for `FileFullScreenPDFTests`, `FilePdfPreviewTests` and
  `FileWebPreviewTests` ran nine tests with zero failures. This includes remote staging and HTTP
  error checks through a mocked URL protocol.
- `swift test --filter File`: 124 tests, zero failures, three snapshot tests skipped because their
  output directory was not configured. `swift build --build-tests -Xswiftc -warnings-as-errors`
  completed successfully.
- NOT RUN: simulator recheck after comment-only test annotation changes: the simulator lock was
  acquired by another task. The nine-test simulator run above predates those comment-only changes.
