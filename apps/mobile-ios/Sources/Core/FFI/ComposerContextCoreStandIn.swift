#if !canImport(GoatClientCore)
import Foundation

// Stands in for `composer_subagent_ffi/context_wire.rs` where the Rust core is not linked, which is only `swift test` on a Mac. The app
// never compiles this part. It has the generated names and no rule of the codec: text without a reference goes through, and
// anything else is an error. A test that needs the rules calls `requireSharedCore()`.

enum FfiComposerSendPath { case sendInput, startThread, createSideChat, goatBotSend, rewindBranch }
enum FfiComposerContextRecordKind { case tab, app, window, thread, bot }
enum FfiComposerContextError: Error { case InternalError }

struct FfiWireMachineRef: Equatable { var nodeId, name: String }
struct FfiUtf16Range { var start, end: UInt32 }
struct FfiComposerContextLink { var record: FfiComposerContextRecordInput? }
struct FfiPreparedComposerMessage { var text, contextRecordsJson: String }

struct FfiComposerContextRecordInput: Equatable {
    var kind: FfiComposerContextRecordKind
    var mentionId, primaryId: String
    var secondaryId, label, secondaryLabel, url, browserInstanceId, machineNodeId, machineName: String?
    var alwaysAttach: Bool
    var botId, botName: String?
}

struct FfiComposerSendSerializeOptions {
    var structuredRecords, keepThreadLinks: Bool
    var targetEnvironmentId: String?
}

func composerPrepareMessageForSend(
    sendPath: FfiComposerSendPath, text: String, records: [FfiComposerContextRecordInput], options: FfiComposerSendSerializeOptions
) throws -> FfiPreparedComposerMessage {
    let schemes = ["goat-context:", "goat-thread:", "t3-context:", "t3-thread:", "capability:", "thread:", "app:"]
    guard records.isEmpty, !schemes.contains(where: { text.contains("](\($0)") }) else { throw FfiComposerContextError.InternalError }
    return FfiPreparedComposerMessage(text: text, contextRecordsJson: "[]")
}

func composerDecodeContextRecords(json: String) throws -> [FfiComposerContextRecordInput] { throw FfiComposerContextError.InternalError }
func composerContextLinks(text: String) -> [FfiComposerContextLink] { [] }
func composerClosedCodeRanges(text: String) -> [FfiUtf16Range] { [] }
func composerContextPlainText(text: String) -> String { text }
func composerAppContextId(appId: String) -> String? { nil }
func composerRemoteMachineRef(nodeId: String, name: String?, targetEnvironmentId: String?) -> FfiWireMachineRef? { nil }

// What the menus insert, without the escapes.
func composerContextMentionId(prefix: String, seed: String) -> String { "\(prefix)_\(seed.hashValue.magnitude)" }
func composerSerializeTabLink(title: String, mentionId: String) -> String? { "[\(title)](goat-context://v1/tab/\(mentionId))" }
func composerSerializeAppLink(name: String, appId: String) -> String? { "[\(name)](goat-context://v1/app/\(appId))" }
func composerFormatContextReference(record: FfiComposerContextRecordInput) -> String? {
    "[@\(record.secondaryLabel ?? "") · \(record.label ?? "")](app:\(record.secondaryId ?? ""):\(record.primaryId))"
}
#endif
