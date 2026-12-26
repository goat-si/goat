import Foundation
import Observation
import SwiftUI

/// Port of apps/mobile/src/features/settings/MemoryProjectPicker.tsx:1-106.
public struct SettingsMemoryProjectOption: Identifiable, Equatable, Sendable {
    public let id: String
    public let environmentID: String
    public let title: String

    public init(id: String, environmentID: String, title: String) {
        self.id = id
        self.environmentID = environmentID
        self.title = title
    }
}

@Observable @MainActor
public final class SettingsMemoryProjectPickerViewModel {
    public static let pageSize = 20

    public let environmentID: String
    public let excludeProjectID: String?
    public var projects: [SettingsMemoryProjectOption]
    public private(set) var isOpen: Bool = false
    public var query: String = ""
    public private(set) var page: Int = 0
    private let onSelect: (String) -> Void

    public init(
        environmentID: String,
        excludeProjectID: String? = nil,
        projects: [SettingsMemoryProjectOption],
        onSelect: @escaping (String) -> Void
    ) {
        self.environmentID = environmentID
        self.excludeProjectID = excludeProjectID
        self.projects = projects
        self.onSelect = onSelect
    }

    public var matches: [SettingsMemoryProjectOption] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return projects.filter { project in
            project.environmentID == environmentID &&
                project.id != excludeProjectID &&
                (needle.isEmpty || project.title.lowercased().contains(needle))
        }
    }

    public var totalPages: Int {
        guard !matches.isEmpty else { return 0 }
        return Int(ceil(Double(matches.count) / Double(Self.pageSize)))
    }

    public var currentPage: Int {
        min(page, max(0, totalPages - 1))
    }

    public var visibleProjects: [SettingsMemoryProjectOption] {
        let start = currentPage * Self.pageSize
        guard start < matches.count else { return [] }
        let end = min(matches.count, start + Self.pageSize)
        return Array(matches[start..<end])
    }

    public var canGoPrevious: Bool { currentPage > 0 }
    public var canGoNext: Bool { (currentPage + 1) * Self.pageSize < matches.count }

    public var pageLabel: String {
        matches.isEmpty ? GoatL10n.sourceText("No matching projects") : GoatL10n.sourceText("Page \(currentPage + 1) of \(totalPages)")
    }

    public func open() {
        query = ""
        page = 0
        isOpen = true
    }

    public func close() { isOpen = false }

    public func updateQuery(_ value: String) {
        query = value
        page = 0
    }

    public func previousPage() {
        guard canGoPrevious else { return }
        page = currentPage - 1
    }

    public func nextPage() {
        guard canGoNext else { return }
        page = currentPage + 1
    }

    public func select(_ projectID: String) {
        isOpen = false
        onSelect(projectID)
    }
}

public struct SettingsMemoryProjectPickerView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsMemoryProjectPickerViewModel
    let label: String
    let candidateLabel: (String) -> String
    var disabled: Bool = false

    public init(
        model: SettingsMemoryProjectPickerViewModel,
        label: String,
        candidateLabel: @escaping (String) -> String,
        disabled: Bool = false
    ) {
        self.model = model
        self.label = label
        self.candidateLabel = candidateLabel
        self.disabled = disabled
    }

    private func text(_ en: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(en, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    public var body: some View {
        if !model.isOpen {
            SettingsMemoryActionRow(label: label, symbol: "folder", disabled: disabled) {
                model.open()
            }
        } else {
            SettingsMemoryInlineCopy(label)
            TextField(text("Search projects"), text: Binding(get: { model.query }, set: { model.updateQuery($0) }))
                .textFieldStyle(.roundedBorder)
                .accessibilityLabel(text("Search projects"))
                .listRowBackground(palette.groupedCard.color)
            SettingsMemoryInlineCopy(model.pageLabel)
            ForEach(model.visibleProjects) { project in
                SettingsMemoryActionRow(label: candidateLabel(project.title), symbol: "folder", disabled: disabled) {
                    model.select(project.id)
                }
            }
            SettingsMemoryActionRow(label: text("Previous projects"), symbol: "chevron.left", disabled: !model.canGoPrevious) {
                model.previousPage()
            }
            SettingsMemoryActionRow(label: text("Next projects"), symbol: "chevron.right", disabled: !model.canGoNext) {
                model.nextPage()
            }
            SettingsMemoryActionRow(label: text("Close project chooser"), symbol: "xmark") {
                model.close()
            }
        }
    }
}
