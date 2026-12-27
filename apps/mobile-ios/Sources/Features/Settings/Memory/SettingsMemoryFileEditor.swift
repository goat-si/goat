import SwiftUI

/// The host's file limits (`crates/goat2-contracts/src/limits.rs:328-336`, web `memoryViewModel.ts:181-234`).
enum SettingsMemoryFileLimits {
    static let l1Files: Set<String> = ["MEMORY.md", "USER.md", "TAXONOMY.md"]
    static let l1Bytes = 8 * 1024
    static let pageBytes = 64 * 1024
    static let shrinkGateBytes = 4 * 1024
    static let shrinkGatePercent = 50

    /// `MemoryStore::file_cap_for` (`crates/goat2-memory/src/store_search.rs`): a bot's MEMORY.md has the L1 limit too.
    static func capBytes(path: String, kind: String) -> Int {
        kind == "l1" || kind == "bot" || l1Files.contains(path) ? l1Bytes : pageBytes
    }

    static func needsShrinkConfirmation(from old: String, to new: String) -> Bool {
        let (before, after) = (old.utf8.count, new.utf8.count)
        guard before > shrinkGateBytes, after < before else { return false }
        return (before - after) * 100 / before > shrinkGatePercent
    }

    /// Journal days, a bot's included, and external folders are read-only (web `MemoryFileView.tsx:459`).
    static func isEditable(_ file: SettingsMemoryV2FileItem) -> Bool {
        file.kind != "episodic" && file.kind != "external" && file.group != .episodic && file.group != .external
            && !file.path.hasPrefix("episodic/") && !file.path.hasPrefix("external/")
    }
}

public struct SettingsMemoryFileText: Equatable, Sendable {
    public var kind: String
    public var content: String
    /// Empty when the file does not exist, which makes the next save create it.
    public var revision: String
}

public enum SettingsMemoryFileSaveOutcome: Equatable, Sendable {
    case saved
    /// Someone changed or removed the file after it was opened.
    case conflict(SettingsMemoryFileText)
    case shrinkRefused
}

@Observable @MainActor
public final class SettingsMemoryFileEditorModel: Identifiable {
    public typealias Load = @MainActor (String) async throws -> SettingsMemoryFileText
    public typealias Save = @MainActor (_ path: String, _ content: String, _ baseRevision: String, _ allowShrink: Bool) async throws -> SettingsMemoryFileSaveOutcome

    public let path: String
    public var draft = ""
    public private(set) var base: SettingsMemoryFileText?
    public private(set) var conflict: SettingsMemoryFileText?
    public private(set) var isSaving = false
    public private(set) var isFinished = false
    public private(set) var errorMessage: String?
    public var confirmsShrink = false
    public var confirmsDiscard = false
    /// The first text of a page that is not saved yet.
    @ObservationIgnored private let template: String?
    @ObservationIgnored private let loadText: Load
    @ObservationIgnored private let saveText: Save

    public init(path: String, template: String? = nil, load: @escaping Load, save: @escaping Save) {
        self.path = path
        self.template = template
        loadText = load
        saveText = save
    }

    public var bytes: Int { draft.utf8.count }
    public var capBytes: Int { SettingsMemoryFileLimits.capBytes(path: path, kind: base?.kind ?? "") }
    public var isOverCap: Bool { bytes > capBytes }
    public var isDirty: Bool { base.map { $0.content != draft } ?? false }
    /// The person changed something. A new page's own template can be closed without asking.
    public var hasEdits: Bool { isDirty && draft != template }
    public var canSave: Bool { isDirty && !isSaving && !isOverCap && conflict == nil }
    public var conflictIsRemoval: Bool { conflict?.revision.isEmpty == true }

    public func load() async {
        guard base == nil else { return }
        errorMessage = nil
        do {
            let text = try await loadText(path)
            guard base == nil else { return }
            base = text
            draft = template ?? text.content
        } catch is CancellationError {
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func save(allowShrink: Bool = false) async {
        guard canSave, let base else { return }
        if !allowShrink, SettingsMemoryFileLimits.needsShrinkConfirmation(from: base.content, to: draft) {
            confirmsShrink = true
            return
        }
        isSaving = true
        errorMessage = nil
        defer { isSaving = false }
        do {
            switch try await saveText(path, draft, base.revision, allowShrink) {
            case .saved: isFinished = true
            case .conflict(let theirs): conflict = theirs
            case .shrinkRefused: confirmsShrink = true
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func loadTheirs() {
        guard let conflict else { return }
        base = conflict
        draft = conflict.content
        self.conflict = nil
    }

    /// Saves this draft over the version the person was just told about. A still newer one conflicts again.
    public func keepMine() async {
        guard let conflict, !isSaving, !isOverCap else { return }
        base = conflict
        self.conflict = nil
        if isDirty { await save() } else { isFinished = true }
    }

    public func requestClose() {
        guard !isSaving else { return }
        if hasEdits { confirmsDiscard = true } else { isFinished = true }
    }

    public func discard() { isFinished = true }
}

struct SettingsMemoryFileEditorSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsMemoryFileEditorModel
    let onFinish: () -> Void

    private func pair(_ en: GoatL10nSourceText, _ ko: String) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let conflict = model.conflict { conflictNotice(conflict) }
            if model.isOverCap {
                note(pair("Too long by \(SettingsMemoryV2Helpers.formatBytes(model.bytes - model.capBytes)).",
                          "\(SettingsMemoryV2Helpers.formatBytes(model.bytes - model.capBytes)) 초과했습니다."), color: palette.danger.color)
            }
            if let error = model.errorMessage { note(error, color: palette.danger.color) }
            if model.base == nil {
                if model.errorMessage == nil {
                    ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    GoatCardActionButton(pair("Try again", "다시 시도")) { Task { await model.load() } }
                    Spacer()
                }
            } else {
                TextEditor(text: $model.draft)
                    .font(.system(.footnote, design: .monospaced))
                    .foregroundStyle(palette.foreground.color)
                    .scrollContentBackground(.hidden)
                    .autocorrectionDisabled()
                    #if os(iOS)
                    .textInputAutocapitalization(.never)
                    #endif
                    .disabled(model.isSaving)
                    .padding(8)
                    .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .accessibilityLabel(pair("Memory file text", "메모리 파일 내용"))
                note("\(SettingsMemoryV2Helpers.formatBytes(model.bytes)) / \(SettingsMemoryV2Helpers.formatBytes(model.capBytes))",
                     color: palette.foregroundMuted.color)
                    .monospacedDigit()
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(model.path)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button(pair("Cancel", "취소")) { model.requestClose() }.disabled(model.isSaving)
            }
            ToolbarItem(placement: .confirmationAction) {
                Button(model.isSaving ? pair("Saving…", "저장 중…") : pair("Save", "저장")) { Task { await model.save() } }
                    .disabled(!model.canSave)
            }
        }
        .interactiveDismissDisabled(model.hasEdits || model.isSaving)
        .task { await model.load() }
        .onChange(of: model.isFinished) { _, finished in if finished { onFinish() } }
        .alert(pair("Save a much shorter file?", "훨씬 짧은 파일로 저장할까요?"), isPresented: $model.confirmsShrink) {
            Button(pair("Keep editing", "계속 편집"), role: .cancel) {}
            Button(pair("Save anyway", "그대로 저장"), role: .destructive) { Task { await model.save(allowShrink: true) } }
        } message: {
            Text(pair("This save removes more than half of the file.", "이 저장은 파일의 절반 이상을 지웁니다."))
        }
        .alert(pair("Discard changes?", "변경 사항을 버릴까요?"), isPresented: $model.confirmsDiscard) {
            Button(pair("Keep editing", "계속 편집"), role: .cancel) {}
            Button(pair("Discard changes", "변경 사항 버리기"), role: .destructive) { model.discard() }
        } message: {
            Text(pair("Your unsaved changes will be lost.", "저장하지 않은 변경 사항이 사라집니다."))
        }
    }

    private func conflictNotice(_ theirs: SettingsMemoryFileText) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            note(model.conflictIsRemoval
                ? pair("This file was removed while you were editing.", "편집하는 동안 이 파일이 삭제되었습니다.")
                : pair("This file changed while you were editing.", "편집하는 동안 이 파일이 변경되었습니다."),
                color: palette.foreground.color)
            if !model.conflictIsRemoval {
                DisclosureGroup(pair("Show the other version", "다른 버전 보기")) {
                    ScrollView {
                        Text(theirs.content)
                            .font(.system(.caption, design: .monospaced))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .textSelection(.enabled)
                    }
                    .frame(maxHeight: 180)
                }
                .font(.footnote)
            }
            HStack(spacing: 12) {
                if !model.conflictIsRemoval {
                    GoatCardActionButton(pair("Load theirs", "다른 버전 불러오기"), isDisabled: model.isSaving) { model.loadTheirs() }
                }
                GoatCardActionButton(pair("Keep mine", "내 버전 유지"), isDisabled: model.isSaving || model.isOverCap) {
                    Task { await model.keepMine() }
                }
            }
        }
    }

    private func note(_ text: String, color: Color) -> some View {
        Text(text).font(.footnote).foregroundStyle(color).fixedSize(horizontal: false, vertical: true)
    }
}

extension SettingsMemoryRouteViewModel {
    func readFileText(environmentID: String, path: String) async throws -> SettingsMemoryFileText {
        let doc = try await client.readMemoryFile(environmentID: environmentID, path: path, includeHistory: false)
        return SettingsMemoryFileText(kind: doc.kind, content: doc.content, revision: doc.revision)
    }

    func saveFileText(
        environmentID: String, path: String, content: String, baseRevision: String, allowShrink: Bool
    ) async throws -> SettingsMemoryFileSaveOutcome {
        do {
            if client is PreviewGoatCoreClient {
                _ = try await client.writeMemoryFile(environmentID: environmentID, path: path, content: content, baseRevision: baseRevision)
            } else {
                try await mobileLiveClient(client).writeMemoryFileText(
                    environmentID: environmentID, path: path, content: content, baseRevision: baseRevision, allowShrink: allowShrink
                )
            }
        } catch {
            let reason = (error as? LiveStructuredRPCError)?.reason ?? ""
            if reason == "memory_shrink_refused" { return .shrinkRefused }
            guard reason == "memory_conflict" || reason == "conflict"
                    || (client is PreviewGoatCoreClient && error.localizedDescription.localizedCaseInsensitiveContains("conflict"))
            else { throw error }
            let files = try await client.listMemoryFiles(environmentID: environmentID, includeConflicts: true)
            guard let entry = files.first(where: { $0.path == path }) else {
                return .conflict(SettingsMemoryFileText(kind: "", content: "", revision: ""))
            }
            var theirs = try await readFileText(environmentID: environmentID, path: path)
            theirs.kind = entry.kind
            return .conflict(theirs)
        }
        if let status = liveStatus {
            try? await refresh(environmentID: environmentID, status: status)
            await syncV2()
        }
        return .saved
    }
}

extension LiveGoatCoreClient {
    /// `memory_write_file` with the shrink confirmation. Keeps the host's reason, so a conflict is told from a refusal.
    func writeMemoryFileText(
        environmentID: String, path: String, content: String, baseRevision: String, allowShrink: Bool
    ) async throws {
        let session = try memorySession(environmentID, requiring: "memory:write")
        var params: [String: Any] = ["path": path, "content": content, "baseRevision": baseRevision]
        if allowShrink { params["allowShrink"] = true }
        let raw = try await performCanonicalRPCWithStructuredError(
            environmentID: environmentID, method: "memory_write_file",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString, expectedSocketID: session.socketID
        )
        try checkMemorySession(session)
        guard let value = LiveGoatCoreClientProjections.parseJSONObject(raw)?["memoryEdit"] else {
            throw GoatCoreError.rpcFailure(message: "Host did not return memoryEdit.")
        }
        let edit: GoatCoreMemoryEditResult = try Self.decodeMemory(value)
        guard edit.path == path else { throw GoatCoreError.rpcFailure(message: "Host returned a different memory file.") }
    }
}
