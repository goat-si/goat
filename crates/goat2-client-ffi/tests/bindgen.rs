//! Swift and Kotlin bindings generate from the built library, deterministically, with the names the mobile module
//! expects (`uniffi.toml`) and the full engine surface. `cargo test` builds this crate's cdylib next to the test
//! executables (target/<profile>/deps), so no nested cargo build runs here.

use camino::{Utf8Path, Utf8PathBuf};
use std::collections::BTreeMap;
use uniffi::{GenerateOptions, TargetLanguage};

fn cdylib() -> Utf8PathBuf {
    let exe = std::env::current_exe().expect("test executable path");
    let deps = exe.parent().expect("deps folder");
    let name = if cfg!(target_os = "macos") {
        "libgoat2_client_ffi.dylib"
    } else if cfg!(windows) {
        "goat2_client_ffi.dll"
    } else {
        "libgoat2_client_ffi.so"
    };
    let path = deps.join(name);
    assert!(
        path.is_file(),
        "cargo test should have built {} (crate-type cdylib)",
        path.display()
    );
    Utf8PathBuf::from_path_buf(path).expect("UTF-8 target path")
}

fn generate(out: &Utf8Path) -> BTreeMap<String, String> {
    uniffi::generate(GenerateOptions {
        languages: vec![TargetLanguage::Swift, TargetLanguage::Kotlin],
        source: cdylib(),
        out_dir: out.to_owned(),
        // Formatting shells out to swiftformat/ktlint and differs by machine.
        format: false,
        crate_filter: Some("goat2_client_ffi".to_owned()),
        metadata_no_deps: true,
        features: Vec::new(),
        all_features: false,
        no_default_features: false,
        target: None,
        config_override: None,
    })
    .expect("bindings generate");
    let mut files = BTreeMap::new();
    let mut stack = vec![out.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in dir.read_dir_utf8().expect("read out dir") {
            let entry = entry.expect("dir entry");
            let path = entry.path().to_owned();
            if path.is_dir() {
                stack.push(path);
            } else {
                let relative = path.strip_prefix(out).expect("under out").to_string();
                files.insert(
                    relative,
                    std::fs::read_to_string(&path).expect("UTF-8 binding"),
                );
            }
        }
    }
    files
}

fn temp() -> (tempfile::TempDir, Utf8PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = Utf8PathBuf::from_path_buf(dir.path().to_owned()).expect("UTF-8 temp path");
    (dir, path)
}

#[test]
fn swift_and_kotlin_bindings_generate_deterministically() {
    let (_a, first_dir) = temp();
    let (_b, second_dir) = temp();
    let first = generate(&first_dir);
    let second = generate(&second_dir);
    assert_eq!(first, second, "two generations are byte-identical");

    let names: Vec<&str> = first.keys().map(String::as_str).collect();
    for expected in [
        "GoatClientCore.swift",
        "GoatClientCoreFFI.h",
        "GoatClientCoreFFI.modulemap",
        "expo/modules/goatpenrs/core/goat_client_core.kt",
    ] {
        assert!(
            names.contains(&expected),
            "{expected} missing from {names:?}"
        );
    }

    let swift = &first["GoatClientCore.swift"];
    for symbol in [
        "open class ClientCoreEngine: ClientCoreEngineProtocol, @unchecked Sendable",
        "public protocol ChangeListener: AnyObject, Sendable",
        "func ingestBatch(scope: StreamScope, frames: [IngestFrame]) throws  -> IngestReport",
        "func drainChanges(byteBudget: UInt64) throws  -> ChangeBatch",
        "func snapshotWindow(",
        "func subscribe(listener: ChangeListener) throws  -> UInt64",
        "func subscribeActivity(listener: ActivityListener) throws  -> UInt64",
        "func unsubscribe(id: UInt64) throws  -> Bool",
        "func takeTransportActivity() throws  -> TransportActivity?",
        "func onChangesAvailable(signal: ChangeSignal) throws",
        "func onTransportActivity(activity: TransportActivity) throws",
        "case textAppended(scope: StreamScope, item: ItemKey, lane: StreamLane, kind: StreamKind, offset: UInt64, text: String, base: UInt64, rev: UInt64",
        "public enum StreamKind",
        "func clientWsZstdOffer(",
        "func decodeClientWsZstd(",
        "public func verifySecretOffer(check: SecretOfferCheck)throws  -> VerifiedSecretOffer",
        // Borrowed memory: no copy of the value on the way to Rust.
        "FfiConverterByRefBytes.lower(plain)",
        "public func machinePinIsValid(",
        "public func startMachineCheck(",
        "open class PreparedSecretEnvelope",
        "case other(name: String",
        "public struct ThreadKey",
        "extension ChangeBatch: Sendable {}",
        // P12-9: the socket ingress and the card indexes, sync calls only.
        "func classifyAndIngestRaw(rawUtf8: String) throws  -> RawIngestDecision",
        "func routeSubscription(subId: String, scope: StreamScope) throws  -> Bool",
        "func unrouteSubscription(subId: String) throws  -> Bool",
        "public enum RawIngestAction",
        "public struct ResyncRequest",
        "open class CardIndexes: CardIndexesProtocol, @unchecked Sendable",
        "func recordCards(cards: [ChildCard]) throws  -> IndexNotifications",
        "func drainNotifications() throws  -> IndexNotifications",
        "public func childListKey(parentThreadId: String) -> String",
        // Stage 2: Rust SSOT feed reducer and typed RowBatch projector, sync calls only.
        "open class FeedReducerHandle: FeedReducerHandleProtocol, @unchecked Sendable",
        "func applyBatch(batch: FfiRowBatch) throws  -> FfiFeedApplyOutcome",
        "func applyBatchInput(batch: FfiRowBatchInput) throws  -> FfiFeedApplyOutcome",
        "func applyBatchJson(rawJson: String) throws  -> FfiFeedApplyOutcome",
        "open class RowProjectorHandle: RowProjectorHandleProtocol, @unchecked Sendable",
        "func drainIntoStore(store: FeedReducerHandle, byteBudget: UInt64) throws  -> FfiDrainOutcome",
        "public func rowBatchLimits() -> FfiRowBatchLimits",
        "public func feedIsHttpUrl(url: String) -> Bool",
        "public enum FfiTextLaneDelta",
        "public struct FfiFeedViewCommands",
        // Stage 4: mobile Rust Pen transport inside the single FFI library, sync calls only.
        "open class PenTransportManager: PenTransportManagerProtocol, @unchecked Sendable",
        "public protocol PenSocketListener: AnyObject, Sendable",
        "func openSocket(options: PenOpenOptions, listener: PenSocketListener) throws",
        "func sendText(socketId: String, text: String) throws",
        "func offerSchemaBinary(socketId: String, reqId: String) throws",
        "func sendSchemaBinary(socketId: String, text: String) throws",
        "func closeSocket(socketId: String, code: UInt16, reason: String) throws  -> Bool",
        "public func penNewIdentity(",
        "-> PenIdentityKeys",
        // Unified Rust shell store & indexed CardIndexes paged query/summary.
        "public struct FfiCacheKvEntry",
        "public struct FfiShellCardRecord",
        "public struct FfiCardQueryFilter",
        "public struct FfiCardQueryCursor",
        "public struct FfiShellCardsPage",
        "public struct FfiLauncherCardSummary",
        "public struct FfiProjectRootSummary",
        "public struct FfiShellSummary",
        "func queryCards(filter: FfiCardQueryFilter, cursor: FfiCardQueryCursor?, limit: UInt32) throws  -> FfiShellCardsPage",
        "func getShellCards(keys: [FfiCacheShellCardKey]) throws  -> [FfiShellCardRecord]",
        "func shellSummary() throws  -> FfiShellSummary",
        "func syncShellDelta(",
        // M1-INT: Unified Megazord coordinator, all 10 M1 domains, consolidated DTOs, sync calls only.
        "open class NativeClientHandle: NativeClientHandleProtocol, @unchecked Sendable",
        "public protocol NativeClientWakeListener: AnyObject, Sendable",
        "public struct FfiBoundaryMetrics",
        "public enum FfiNativeClientChange",
        "public struct FfiNativeQuiesceReport",
        "public func canonicalHostWsMethod(",
        "public func defaultNativeClientConfig(",
        "open class SupervisorHandle: SupervisorHandleProtocol, @unchecked Sendable",
        "open class HostRpcClientHandle: HostRpcClientHandleProtocol, @unchecked Sendable",
        "open class CloudAuthManagerHandle: CloudAuthManagerHandleProtocol, @unchecked Sendable",
        "open class CacheShellHandle: CacheShellHandleProtocol, @unchecked Sendable",
        "open class WorkspaceHandle: WorkspaceHandleProtocol, @unchecked Sendable",
        "open class ThreadSessionHandle: ThreadSessionHandleProtocol, @unchecked Sendable",
        "open class ComposerOutboxHandle: ComposerOutboxHandleProtocol, @unchecked Sendable",
        "public enum FfiOutboxWaitReason",
        "public struct FfiOutboxUploadedAttachment",
        "openPersistent(storePath: String)",
        "func recordAttachmentUploadFailure(",
        "func recordAttachmentUploadSucceeded(",
        "func setOutboxWaitReason(",
        "func rebaseOutboxAttachments(",
        "open class StreamingMarkdownSession: StreamingMarkdownSessionProtocol, @unchecked Sendable",
        "open class DiffReadStoreHandle: DiffReadStoreHandleProtocol, @unchecked Sendable",
        "open class FilesStoreHandle: FilesStoreHandleProtocol, @unchecked Sendable",
        "open class TerminalStoreHandle: TerminalStoreHandleProtocol, @unchecked Sendable",
        "open class PrStoreHandle: PrStoreHandleProtocol, @unchecked Sendable",
        "open class GitWriteStoreHandle: GitWriteStoreHandleProtocol, @unchecked Sendable",
        "open class NotesStoreHandle: NotesStoreHandleProtocol, @unchecked Sendable",
        "open class MemoryStoreHandle: MemoryStoreHandleProtocol, @unchecked Sendable",
        "open class MediaStudioStoreHandle: MediaStudioStoreHandleProtocol, @unchecked Sendable",
        "open class LiveViewStoreHandle: LiveViewStoreHandleProtocol, @unchecked Sendable",
        "open class DeepLinkRouterHandle: DeepLinkRouterHandleProtocol, @unchecked Sendable",
        "open class PreferencesStoreHandle: PreferencesStoreHandleProtocol, @unchecked Sendable",
        "open class DiagnosticsCollectorHandle: DiagnosticsCollectorHandleProtocol, @unchecked Sendable",
        "open class NotificationCoordinatorHandle: NotificationCoordinatorHandleProtocol, @unchecked Sendable",
        "public enum FfiClientSurface",
        "public struct FfiRpcRequestSpec",
        // Wave-2 domain handles + ABI-diet wire/rich facade.
        "open class ArtifactStoreHandle: ArtifactStoreHandleProtocol, @unchecked Sendable",
        "open class SettingsSuiteStoreHandle: SettingsSuiteStoreHandleProtocol, @unchecked Sendable",
        "open class UsageAndQueueOpsHandle: UsageAndQueueOpsHandleProtocol, @unchecked Sendable",
        "open class LiveVoiceSessionHandle: LiveVoiceSessionHandleProtocol, @unchecked Sendable",
        "open class ConversationFindHandle: ConversationFindHandleProtocol, @unchecked Sendable",
        "open class BotSessionStoreHandle: BotSessionStoreHandleProtocol, @unchecked Sendable",
        // The 3D bot face: outlines cross as bytes, never as one object per number.
        "open class BotFaceEngine: BotFaceEngineProtocol, @unchecked Sendable",
        "public convenience init(rig: String, seed: String, sizePx: Double, state: FfiBotFaceState)",
        "func step(dtMs: Double)  -> FfiBotFaceStep",
        "public func botFaceRest(rig: String, state: FfiBotFaceState) -> FfiBotFaceFrame",
        "public var points: Data",
        "public func botFaceAdvanceState(previous: FfiBotFaceTrack?, input: FfiBotFaceInput, nowMs: Int64) -> FfiBotFaceTrack",
        "public func wireSortPriorityThreadsJson(inputJson: String) -> String",
        "public func wireClassifyRpcErrorJson(inputJson: String) -> String",
        "public func wireRedactDiagnosticsText(text: String) -> String",
        "public func wireRedactDiagnosticsJson(jsonStr: String) -> String",
        "public func wireParseHostScopedIdJson(raw: String) -> String",
        "public func wireFormatRelativeTimeJson(iso: String, nowMs: Int64) -> String",
        "public func richExtractSegmentsJson(markdown: String) -> String",
        "public func richRouteFenceJson(info: String?, isClosed: Bool, mathEnabled: Bool, genuiBudgeted: Bool) -> String",
        "public func richValidateGenuiCardJson(raw: String, streaming: Bool) -> String",
        "public func richBuildLiveHtmlDocumentJson(fragment: String, optionsJson: String) -> String",
        "public func richBuildLiveHtmlScriptJson(fragment: String, optionsJson: String) -> String",
        "public func readAppLink(rawUrl: String)",
        "public func parsedMarkPieces(text: String) -> [FfiInlineMarkPiece]?",
        "public func richNavigationDecisionJson(inputJson: String) -> String",
        "public func richParseChartJson(raw: String, streaming: Bool) -> String",
        // Wave 19-R R-19A: Remote command gates & canonical routed RPC envelope builder.
        "public struct FfiRemoteCommandGateFlags",
        "public struct FfiRemoteCommandBlock",
        "public struct FfiRoutedRpcEnvelope",
        "enum FfiRoutedRpcError: Swift.Error",
        "public func buildRoutedRpcEnvelope(",
        "public func buildRoutedRpcEnvelopeWithGates(",
        "public func wireBuildRoutedRpcEnvelope(",
        "public func wireBuildRoutedRpcEnvelopeWithGates(",
        "public func wireCheckRemoteCommandGate(",
        "public func wireParseRemoteGateFlagsJson(",
        "public func wireMethodSupportsRemoteMachine(",
        "public func wireClassifyClientFrameMachineSupport(",
    ] {
        assert!(swift.contains(symbol), "Swift bindings lack {symbol:?}");
    }
    assert!(
        !swift.contains("public enum FfiSupervisorSurface"),
        "FfiSupervisorSurface must be consolidated into canonical FfiClientSurface"
    );
    assert!(
        !swift.contains("public struct FfiParityRpcRequest"),
        "FfiParityRpcRequest must be consolidated into canonical FfiRpcRequestSpec"
    );
    assert!(
        !swift.contains(" async "),
        "the FFI exports sync calls only: an async export would need a Rust executor on the phone"
    );

    let kotlin = &first["expo/modules/goatpenrs/core/goat_client_core.kt"];
    for symbol in [
        "package expo.modules.goatpenrs.core",
        "open class ClientCoreEngine: Disposable, AutoCloseable, ClientCoreEngineInterface",
        "interface ChangeListener",
        "@Throws(ListenerException::class)override fun `onChangesAvailable`(`signal`: ChangeSignal)",
        "fun `ingestBatch`(`scope`: StreamScope, `frames`: List<IngestFrame>): IngestReport",
        "fun `drainChanges`(`byteBudget`: kotlin.ULong): ChangeBatch",
        "fun `subscribe`(`listener`: ChangeListener): kotlin.ULong",
        "fun `subscribeActivity`(`listener`: ActivityListener): kotlin.ULong",
        "interface ActivityListener",
        "sealed class Change",
        "fun `clientWsZstdOffer`(",
        "fun `decodeClientWsZstd`(",
        "sealed class StreamKind",
        "data class ThreadKey",
        "sealed class ClientCoreException",
        "\"goat2_client_ffi\"",
        "fun `classifyAndIngestRaw`(`rawUtf8`: kotlin.String): RawIngestDecision",
        "fun `routeSubscription`(`subId`: kotlin.String, `scope`: StreamScope): kotlin.Boolean",
        "enum class RawIngestAction",
        "data class RawIngestDecision",
        "open class CardIndexes: Disposable, AutoCloseable, CardIndexesInterface",
        "fun `recordCards`(`cards`: List<ChildCard>): IndexNotifications",
        // Stage 2: Rust SSOT feed reducer and typed RowBatch projector, sync calls only.
        "open class FeedReducerHandle: Disposable, AutoCloseable, FeedReducerHandleInterface",
        "fun `applyBatch`(`batch`: FfiRowBatch): FfiFeedApplyOutcome",
        "fun `applyBatchInput`(`batch`: FfiRowBatchInput): FfiFeedApplyOutcome",
        "fun `applyBatchJson`(`rawJson`: kotlin.String): FfiFeedApplyOutcome",
        "open class RowProjectorHandle: Disposable, AutoCloseable, RowProjectorHandleInterface",
        "fun `drainIntoStore`(`store`: FeedReducerHandle, `byteBudget`: kotlin.ULong): FfiDrainOutcome",
        "fun `rowBatchLimits`(): FfiRowBatchLimits",
        "fun `feedIsHttpUrl`(`url`: kotlin.String): kotlin.Boolean",
        "sealed class FfiTextLaneDelta",
        "data class FfiFeedViewCommands",
        // Stage 4: mobile Rust Pen transport inside the single FFI library, sync calls only.
        "open class PenTransportManager: Disposable, AutoCloseable, PenTransportManagerInterface",
        "interface PenSocketListener",
        "fun `openSocket`(`options`: PenOpenOptions, `listener`: PenSocketListener)",
        "fun `sendText`(`socketId`: kotlin.String, `text`: kotlin.String)",
        "fun `offerSchemaBinary`(`socketId`: kotlin.String, `reqId`: kotlin.String)",
        "fun `sendSchemaBinary`(`socketId`: kotlin.String, `text`: kotlin.String)",
        "fun `closeSocket`(`socketId`: kotlin.String, `code`: kotlin.UShort, `reason`: kotlin.String): kotlin.Boolean",
        // Unified Rust shell store & indexed CardIndexes paged query/summary.
        "data class FfiCacheKvEntry",
        "data class FfiShellCardRecord",
        "data class FfiCardQueryFilter",
        "data class FfiCardQueryCursor",
        "data class FfiShellCardsPage",
        "data class FfiLauncherCardSummary",
        "data class FfiProjectRootSummary",
        "data class FfiShellSummary",
        "fun `queryCards`(`filter`: FfiCardQueryFilter, `cursor`: FfiCardQueryCursor?, `limit`: kotlin.UInt): FfiShellCardsPage",
        "fun `getShellCards`(`keys`: List<FfiCacheShellCardKey>): List<FfiShellCardRecord>",
        "fun `shellSummary`(): FfiShellSummary",
        "fun `syncShellDelta`(",
        // M1-INT: Unified Megazord coordinator, all 10 M1 domains, consolidated DTOs, sync calls only.
        "open class NativeClientHandle: Disposable, AutoCloseable, NativeClientHandleInterface",
        "interface NativeClientWakeListener",
        "data class FfiBoundaryMetrics",
        "sealed class FfiNativeClientChange",
        "data class FfiNativeQuiesceReport",
        "fun `canonicalHostWsMethod`(",
        "fun `defaultNativeClientConfig`(",
        "open class SupervisorHandle: Disposable, AutoCloseable, SupervisorHandleInterface",
        "open class HostRpcClientHandle: Disposable, AutoCloseable, HostRpcClientHandleInterface",
        "open class CloudAuthManagerHandle: Disposable, AutoCloseable, CloudAuthManagerHandleInterface",
        "open class CacheShellHandle: Disposable, AutoCloseable, CacheShellHandleInterface",
        "open class WorkspaceHandle: Disposable, AutoCloseable, WorkspaceHandleInterface",
        "open class ThreadSessionHandle: Disposable, AutoCloseable, ThreadSessionHandleInterface",
        "open class ComposerOutboxHandle: Disposable, AutoCloseable, ComposerOutboxHandleInterface",
        "sealed class FfiOutboxWaitReason",
        "data class FfiOutboxUploadedAttachment",
        "fun `openPersistent`(`storePath`: kotlin.String)",
        "fun `recordAttachmentUploadFailure`(",
        "fun `recordAttachmentUploadSucceeded`(",
        "fun `setOutboxWaitReason`(",
        "fun `rebaseOutboxAttachments`(",
        "open class StreamingMarkdownSession: Disposable, AutoCloseable, StreamingMarkdownSessionInterface",
        "open class DiffReadStoreHandle: Disposable, AutoCloseable, DiffReadStoreHandleInterface",
        "open class FilesStoreHandle: Disposable, AutoCloseable, FilesStoreHandleInterface",
        "open class TerminalStoreHandle: Disposable, AutoCloseable, TerminalStoreHandleInterface",
        "open class PrStoreHandle: Disposable, AutoCloseable, PrStoreHandleInterface",
        "open class GitWriteStoreHandle: Disposable, AutoCloseable, GitWriteStoreHandleInterface",
        "open class NotesStoreHandle: Disposable, AutoCloseable, NotesStoreHandleInterface",
        "open class MemoryStoreHandle: Disposable, AutoCloseable, MemoryStoreHandleInterface",
        "open class MediaStudioStoreHandle: Disposable, AutoCloseable, MediaStudioStoreHandleInterface",
        "open class LiveViewStoreHandle: Disposable, AutoCloseable, LiveViewStoreHandleInterface",
        "open class DeepLinkRouterHandle: Disposable, AutoCloseable, DeepLinkRouterHandleInterface",
        "open class PreferencesStoreHandle: Disposable, AutoCloseable, PreferencesStoreHandleInterface",
        "open class DiagnosticsCollectorHandle: Disposable, AutoCloseable, DiagnosticsCollectorHandleInterface",
        "open class NotificationCoordinatorHandle: Disposable, AutoCloseable, NotificationCoordinatorHandleInterface",
        "sealed class FfiClientSurface",
        "data class FfiRpcRequestSpec",
        // Wave-2 domain handles + ABI-diet wire/rich facade.
        "open class ArtifactStoreHandle: Disposable, AutoCloseable, ArtifactStoreHandleInterface",
        "open class SettingsSuiteStoreHandle: Disposable, AutoCloseable, SettingsSuiteStoreHandleInterface",
        "open class UsageAndQueueOpsHandle: Disposable, AutoCloseable, UsageAndQueueOpsHandleInterface",
        "open class LiveVoiceSessionHandle: Disposable, AutoCloseable, LiveVoiceSessionHandleInterface",
        "open class ConversationFindHandle: Disposable, AutoCloseable, ConversationFindHandleInterface",
        "open class BotSessionStoreHandle: Disposable, AutoCloseable, BotSessionStoreHandleInterface",
        "open class BotFaceEngine: Disposable, AutoCloseable, BotFaceEngineInterface",
        "constructor(`rig`: kotlin.String, `seed`: kotlin.String, `sizePx`: kotlin.Double, `state`: FfiBotFaceState)",
        "fun `step`(`dtMs`: kotlin.Double): FfiBotFaceStep",
        "fun `botFaceRest`(`rig`: kotlin.String, `state`: FfiBotFaceState): FfiBotFaceFrame",
        "var `points`: kotlin.ByteArray",
        "fun `botFaceAdvanceState`(`previous`: FfiBotFaceTrack?, `input`: FfiBotFaceInput, `nowMs`: kotlin.Long): FfiBotFaceTrack",
        "fun `wireSortPriorityThreadsJson`(`inputJson`: kotlin.String): kotlin.String",
        "fun `wireClassifyRpcErrorJson`(`inputJson`: kotlin.String): kotlin.String",
        "fun `wireRedactDiagnosticsText`(`text`: kotlin.String): kotlin.String",
        "fun `wireRedactDiagnosticsJson`(`jsonStr`: kotlin.String): kotlin.String",
        "fun `wireParseHostScopedIdJson`(`raw`: kotlin.String): kotlin.String",
        "fun `wireFormatRelativeTimeJson`(`iso`: kotlin.String, `nowMs`: kotlin.Long): kotlin.String",
        "fun `richExtractSegmentsJson`(`markdown`: kotlin.String): kotlin.String",
        "fun `richRouteFenceJson`(`info`: kotlin.String?, `isClosed`: kotlin.Boolean, `mathEnabled`: kotlin.Boolean, `genuiBudgeted`: kotlin.Boolean): kotlin.String",
        "fun `richValidateGenuiCardJson`(`raw`: kotlin.String, `streaming`: kotlin.Boolean): kotlin.String",
        "fun `richBuildLiveHtmlDocumentJson`(`fragment`: kotlin.String, `optionsJson`: kotlin.String): kotlin.String",
        "fun `richBuildLiveHtmlScriptJson`(`fragment`: kotlin.String, `optionsJson`: kotlin.String): kotlin.String",
        "fun `readAppLink`(`rawUrl`: kotlin.String): FfiAppLink",
        "fun `parsedMarkPieces`(`text`: kotlin.String): List<FfiInlineMarkPiece>?",
        "fun `richNavigationDecisionJson`(`inputJson`: kotlin.String): kotlin.String",
        "fun `richParseChartJson`(`raw`: kotlin.String, `streaming`: kotlin.Boolean): kotlin.String",
        // Wave 19-R R-19A: Remote command gates & canonical routed RPC envelope builder.
        "data class FfiRemoteCommandGateFlags",
        "data class FfiRemoteCommandBlock",
        "data class FfiRoutedRpcEnvelope",
        "sealed class FfiRoutedRpcException",
        "fun `buildRoutedRpcEnvelope`(",
        "fun `buildRoutedRpcEnvelopeWithGates`(",
        "fun `wireBuildRoutedRpcEnvelope`(",
        "fun `wireBuildRoutedRpcEnvelopeWithGates`(",
        "fun `wireCheckRemoteCommandGate`(",
        "fun `wireParseRemoteGateFlagsJson`(",
        "fun `wireMethodSupportsRemoteMachine`(",
        "fun `wireClassifyClientFrameMachineSupport`(",
    ] {
        assert!(kotlin.contains(symbol), "Kotlin bindings lack {symbol:?}");
    }
    assert!(
        !kotlin.contains("sealed class FfiSupervisorSurface"),
        "FfiSupervisorSurface must be consolidated into canonical FfiClientSurface"
    );
    assert!(
        !kotlin.contains("data class FfiParityRpcRequest"),
        "FfiParityRpcRequest must be consolidated into canonical FfiRpcRequestSpec"
    );
    assert!(
        !kotlin.contains("suspend fun"),
        "the FFI exports sync calls only"
    );
    // minSdk 24: java_8_compatible must keep Reference.reachabilityFence (API 28) out of the bindings. UniFFI
    // ignores unknown config keys, so a typo would otherwise only show up as a crash on Android 7-8.
    assert!(
        !kotlin.contains("Reference.reachabilityFence("),
        "Kotlin bindings call reachabilityFence; is java_8_compatible set in uniffi.toml?"
    );
}

/// The wire of the connection methods an installed app was built against, and of the additive ones.
#[test]
fn link_recovery_is_additive_in_swift_and_kotlin() {
    let (_dir, out) = temp();
    let files = generate(&out);
    let all = |end: &str| {
        files
            .iter()
            .filter(|(name, _)| name.ends_with(end))
            .map(|(_, text)| text.as_str())
            .collect::<String>()
    };
    let (swift, kotlin) = (all(".swift"), all(".kt"));
    for signature in [
        // As before.
        "func setLifecyclePhase(phase: FfiSupervisorLifecyclePhase, nowMs: UInt64) throws",
        "func onNetworkPathChanged(nowMs: UInt64) throws",
        "func onBackgroundQuiesce(nowMs: UInt64) throws",
        "func onSocketActivity(environmentId: String, socketId: String, nowMs: UInt64) throws  -> FfiSupervisorSocketEventDisposition",
        "func onSocketReconnected(environmentId: String, newSocketGeneration: UInt64, nowMs: UInt64) throws  -> [FfiOutboxEntry]",
        "func offerTransportCapabilities(socketId: String, reqId: String, includeZstd: Bool, includeSchemaBinary: Bool, includeTerminalBinary: Bool) throws",
        "public func penRetireTunnels() -> UInt32",
        // New.
        "func setForegroundKeepaliveEnabled(enabled: Bool, nowMs: UInt64) throws",
        "func setParallelReplacementEnabled(enabled: Bool, nowMs: UInt64) throws",
        "func onForegroundWake(nowMs: UInt64) throws  -> FfiLinkRecoveryReport",
        "func onNetworkPathChange(nowMs: UInt64) throws  -> FfiLinkRecoveryReport",
        "func onInboundProgress(environmentId: String, socketId: String, idleMs: UInt64, uplinkBusy: Bool, nowMs: UInt64) throws  -> FfiSupervisorSocketEventDisposition",
        "func onKeepalivePong(environmentId: String, socketId: String, nowMs: UInt64) throws  -> FfiSupervisorSocketEventDisposition",
        "func setHostSyncing(environmentId: String, syncing: Bool, nowMs: UInt64) throws",
        "func reportLinkObservation(environmentId: String, socketId: String, observation: FfiLinkObservation, nowMs: UInt64) throws  -> FfiLinkHealth",
        "func linkHealth(environmentId: String, nowMs: UInt64) throws  -> FfiLinkHealth",
        "func allLinkHealth(nowMs: UInt64) throws  -> [FfiLinkHealth]",
        "func nextDeadlineMs(nowMs: UInt64) throws  -> UInt64?",
        "func socketLinkHealth(socketId: String)  -> FfiPenSocketLinkHealth?",
        "func offerTransportCapabilitiesWithPing(socketId: String, reqId: String, includeZstd: Bool, includeSchemaBinary: Bool, includeTerminalBinary: Bool, includeClientPing: Bool) throws",
        "func isClientPingGranted(socketId: String)  -> Bool",
        "func sendClientPing(socketId: String) throws  -> UInt32",
        "public func penRetireStaleTunnels() -> FfiStaleTunnelReport",
    ] {
        assert!(
            swift.contains(signature),
            "Swift bindings lack {signature:?}"
        );
    }
    for signature in [
        "fun `setLifecyclePhase`(`phase`: FfiSupervisorLifecyclePhase, `nowMs`: kotlin.ULong)",
        "fun `onNetworkPathChanged`(`nowMs`: kotlin.ULong)",
        "fun `onSocketActivity`(`environmentId`: kotlin.String, `socketId`: kotlin.String, `nowMs`: kotlin.ULong): FfiSupervisorSocketEventDisposition",
        "fun `penRetireTunnels`(): kotlin.UInt",
        "fun `onForegroundWake`(`nowMs`: kotlin.ULong): FfiLinkRecoveryReport",
        "fun `onNetworkPathChange`(`nowMs`: kotlin.ULong): FfiLinkRecoveryReport",
        "fun `onInboundProgress`(`environmentId`: kotlin.String, `socketId`: kotlin.String, `idleMs`: kotlin.ULong, `uplinkBusy`: kotlin.Boolean, `nowMs`: kotlin.ULong): FfiSupervisorSocketEventDisposition",
        "fun `linkHealth`(`environmentId`: kotlin.String, `nowMs`: kotlin.ULong): FfiLinkHealth",
        "fun `nextDeadlineMs`(`nowMs`: kotlin.ULong): kotlin.ULong?",
        "fun `sendClientPing`(`socketId`: kotlin.String): kotlin.UInt",
        "fun `penRetireStaleTunnels`(): FfiStaleTunnelReport",
    ] {
        assert!(
            kotlin.contains(signature),
            "Kotlin bindings lack {signature:?}"
        );
    }
    // The refund of the outbox is the native client's own work.
    assert!(!swift.contains("onSocketSwapped") && !kotlin.contains("onSocketSwapped"));
}
