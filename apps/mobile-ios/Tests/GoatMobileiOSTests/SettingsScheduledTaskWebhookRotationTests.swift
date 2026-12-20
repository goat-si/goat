import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Red-first behavior tests for R16-14 (read-only webhook routine, signing-secret rotation gated on
/// `signatureConfigured`, confirmation before call, one-time secret sheet with Copy keeping and Done discarding,
/// replay showing already-revealed note without secret).
/// RN truth: `SettingsScheduledTasksRouteScreen.tsx:597,802-814,910-921,1026-1199` and
/// `WebhookSecretOnceSheet.tsx:1-37` at 5f774cf45e.
@MainActor
@Suite("Scheduled task webhook secret rotation")
struct SettingsScheduledTaskWebhookRotationTests {
    private func webhookTask(signed: Bool) -> GoatScheduledTask {
        GoatScheduledTask(
            id: "hook-1",
            projectID: "p1",
            title: "PR webhook",
            prompt: "Summarize {{body}}",
            enabled: true,
            schedule: .webhook,
            webhook: GoatScheduledTaskWebhookDetails(
                path: nil,
                url: "https://host.example/webhooks/hook-1",
                signatureConfigured: signed,
                hasSecret: signed
            )
        )
    }

    private func makeModel(
        signed: Bool,
        mobileRoutineCrud: Bool? = true,
        canWrite: Bool = true,
        copier: @escaping @MainActor (String) -> Bool = { _ in true },
        rotate: @escaping @MainActor (String, String) async throws -> GoatScheduledTaskWebhookRotationResult
    ) -> SettingsScheduledTaskEditorModel {
        let task = webhookTask(signed: signed)
        let env = SettingsScheduledTaskEditorEnvironment(
            id: "studio",
            label: "Mac Studio",
            projects: [GoatScheduledTaskProject(id: "p1", title: "GOAT 2")],
            timeZone: "UTC"
        )
        return SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: "studio",
                environmentLabel: "Mac Studio",
                task: task,
                projects: env.projects,
                timeZone: "UTC",
                mobileRoutineCrud: mobileRoutineCrud,
                canWrite: canWrite,
                availableEnvironments: [env]
            ),
            createTask: { _, _ in fatalError("Unexpected create") },
            updateTask: { _, _ in fatalError("Unexpected update") },
            rotateWebhookSecret: rotate,
            copyText: copier
        )
    }

    @Test func existingWebhookIsReadOnlyWithSaveDisabledAndRotateOnlyWhenSigned() {
        let signedModel = makeModel(signed: true) { _, _ in
            GoatScheduledTaskWebhookRotationResult(task: webhookTask(signed: true), webhookSecretOnce: nil, secretAlreadyRevealed: true)
        }
        #expect(signedModel.isWebhookReadOnly)
        #expect(signedModel.availableScheduleModes == [.webhook])
        #expect(!signedModel.canSubmit, "Save changes must be disabled on GOAT 2 webhook routine")
        #expect(signedModel.webhookScheduleReadOnlyNote == GoatL10n.string(.scheduledTasksWebhookScheduleReadOnly))
        #expect(signedModel.showsRotateSigningSecret)
        #expect(signedModel.canRotateSigningSecret)

        let unsignedModel = makeModel(signed: false) { _, _ in
            GoatScheduledTaskWebhookRotationResult(task: webhookTask(signed: false), webhookSecretOnce: nil, secretAlreadyRevealed: true)
        }
        #expect(unsignedModel.isWebhookReadOnly)
        #expect(!unsignedModel.canSubmit)
        #expect(!unsignedModel.showsRotateSigningSecret, "Unsigned webhook must never show Rotate signing secret")
        #expect(!unsignedModel.canRotateSigningSecret)
    }

    @Test func rotateRequiresConfirmShowsSecretOnceCopiesWithoutClosingAndDiscardsOnDone() async {
        var rotateCalls: [(String, String)] = []
        var copiedValues: [String] = []
        let minted = "whsec_ephemeral_once_value"
        let model = makeModel(
            signed: true,
            copier: { copiedValues.append($0); return true },
            rotate: { envID, taskID in
                rotateCalls.append((envID, taskID))
                return GoatScheduledTaskWebhookRotationResult(
                    task: self.webhookTask(signed: true),
                    webhookSecretOnce: minted,
                    secretAlreadyRevealed: false
                )
            }
        )

        model.requestRotateSigningSecret()
        #expect(model.showRotateSecretConfirmation)
        #expect(model.rotateConfirmationTitle == GoatL10n.string(.scheduledTasksRotateSigningSecretTitle))
        #expect(model.rotateConfirmationMessage == GoatL10n.string(.scheduledTasksRotateSigningSecretDetail))
        #expect(rotateCalls.isEmpty, "Rotation must not run before user confirms")

        await model.confirmRotateSigningSecret()
        #expect(!model.showRotateSecretConfirmation)
        #expect(rotateCalls.count == 1)
        #expect(rotateCalls[0].0 == "studio")
        #expect(rotateCalls[0].1 == "hook-1")
        #expect(model.webhookSecretOnce == minted)
        #expect(!model.secretAlreadyRevealed)

        // Copy keeps the secret visible in the sheet.
        model.copyWebhookSecret()
        #expect(copiedValues == [minted])
        #expect(model.webhookSecretOnce == minted)

        // Done discards the ephemeral secret immediately.
        model.dismissWebhookSecret()
        #expect(model.webhookSecretOnce == nil)
    }

    @Test func replayShowsAlreadyRevealedNoteWithoutSecretOrSheet() async {
        let model = makeModel(signed: true) { _, _ in
            GoatScheduledTaskWebhookRotationResult(
                task: self.webhookTask(signed: true),
                webhookSecretOnce: nil,
                secretAlreadyRevealed: true
            )
        }

        model.requestRotateSigningSecret()
        await model.confirmRotateSigningSecret()
        #expect(model.webhookSecretOnce == nil)
        #expect(model.secretAlreadyRevealed)
        #expect(model.secretAlreadyRevealedNote == GoatL10n.string(.scheduledTasksRotateSigningSecretAlreadyRevealed))
    }

    @Test func rotateFailureShowsLocalizedErrorAlert() async {
        struct RotationError: LocalizedError { var errorDescription: String? { "host refused" } }
        let model = makeModel(signed: true) { _, _ in throw RotationError() }

        model.requestRotateSigningSecret()
        await model.confirmRotateSigningSecret()
        #expect(model.webhookSecretOnce == nil)
        #expect(!model.secretAlreadyRevealed)
        #expect(model.alertError?.title == GoatL10n.string(.scheduledTasksRotateSigningSecretFailed))
        #expect(model.alertError?.message == "host refused")
    }

    @Test func rotationCompletingAfterLeaveDropsSecretAndStoresNothing() async {
        @MainActor final class Gate {
            var continuation: CheckedContinuation<GoatScheduledTaskWebhookRotationResult, any Error>?
        }
        let gate = Gate()
        let model = makeModel(signed: true) { _, _ in
            try await withCheckedThrowingContinuation { continuation in
                gate.continuation = continuation
            }
        }

        model.requestRotateSigningSecret()
        let task = Task { await model.confirmRotateSigningSecret() }
        while gate.continuation == nil { await Task.yield() }
        #expect(model.isRotatingSecret)

        // User leaves the editor before the host replies.
        model.handleDisappear()
        #expect(!model.isRotatingSecret)
        #expect(model.webhookSecretOnce == nil)

        // Late host reply arrives after leave; the secret must be dropped and never stored.
        gate.continuation?.resume(returning: GoatScheduledTaskWebhookRotationResult(
            task: webhookTask(signed: true),
            webhookSecretOnce: "whsec_late_after_leave",
            secretAlreadyRevealed: false
        ))
        await task.value

        #expect(model.webhookSecretOnce == nil)
        #expect(!model.secretAlreadyRevealed)
        #expect(!model.isRotatingSecret)
        #expect(model.alertError == nil)
    }

    @Test func startRotateSigningSecretCancelsAndDropsSecretOnDisappear() async {
        @MainActor final class Gate {
            var continuation: CheckedContinuation<GoatScheduledTaskWebhookRotationResult, any Error>?
        }
        let gate = Gate()
        let model = makeModel(signed: true) { _, _ in
            try await withCheckedThrowingContinuation { continuation in
                gate.continuation = continuation
            }
        }

        model.startRotateSigningSecret()
        while gate.continuation == nil { await Task.yield() }
        model.handleDisappear()

        gate.continuation?.resume(returning: GoatScheduledTaskWebhookRotationResult(
            task: webhookTask(signed: true),
            webhookSecretOnce: "whsec_cancelled_on_leave",
            secretAlreadyRevealed: false
        ))
        await Task.yield()
        await Task.yield()

        #expect(model.webhookSecretOnce == nil)
        #expect(!model.secretAlreadyRevealed)
        #expect(!model.isRotatingSecret)
    }

    @Test func rotateFailureSanitizesRawErrorsAndTechnicalDumpsWhileKeepingCleanHostMessage() async {
        struct RawUnlocalizedError: Error {}
        struct DumpError: LocalizedError {
            let text: String
            var errorDescription: String? { text }
        }
        let fallback = GoatL10n.string(.scheduledTasksRotateSigningSecretFailed)

        // Non-LocalizedError raw Swift error must never leak NSError/Swift domain text.
        let rawModel = makeModel(signed: true) { _, _ in throw RawUnlocalizedError() }
        await rawModel.confirmRotateSigningSecret()
        #expect(rawModel.alertError?.title == fallback)
        #expect(rawModel.alertError?.message == fallback)

        // NSError domain dump must fall back to the localized copy.
        let nsModel = makeModel(signed: true) { _, _ in
            throw NSError(
                domain: "NSURLErrorDomain",
                code: -1009,
                userInfo: [NSLocalizedDescriptionKey: "The operation couldn’t be completed. (NSURLErrorDomain error -1009.)"]
            )
        }
        await nsModel.confirmRotateSigningSecret()
        #expect(nsModel.alertError?.title == fallback)
        #expect(nsModel.alertError?.message == fallback)

        // Internal bridge error must never leak UniFFI/GoatMobileKit jargon.
        let bridgeModel = makeModel(signed: true) { _, _ in
            throw GoatCoreError.coreBindingNotAttached(operation: "rotateScheduledTaskWebhookSecret")
        }
        await bridgeModel.confirmRotateSigningSecret()
        #expect(bridgeModel.alertError?.title == fallback)
        #expect(bridgeModel.alertError?.message == fallback)

        // Technical stack/network dumps and secret-bearing text must fall back cleanly.
        for bad in [
            "TypeError: Failed to fetch\n  at rotate (client.js:10:2)",
            "Failed rotating whsec_never_leak_this_value",
        ] {
            let dumpModel = makeModel(signed: true) { _, _ in throw DumpError(text: bad) }
            await dumpModel.confirmRotateSigningSecret()
            #expect(dumpModel.alertError?.title == fallback)
            #expect(dumpModel.alertError?.message == fallback)
        }

        // Clean actionable host refusal sentence is preserved.
        let hostModel = makeModel(signed: true) { _, _ in
            throw GoatCoreError.rpcFailure(message: "Webhook signing is not enabled for this routine.")
        }
        await hostModel.confirmRotateSigningSecret()
        #expect(hostModel.alertError?.title == fallback)
        #expect(hostModel.alertError?.message == "Webhook signing is not enabled for this routine.")
    }
}
