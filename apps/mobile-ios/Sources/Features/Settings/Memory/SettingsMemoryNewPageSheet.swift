import SwiftUI

/// Asks for the folder and name of a new memory page (web MemoryFileTree.tsx "New page in…").
struct SettingsMemoryNewPageSheet: View {
    struct Request: Equatable {
        var folder: SettingsMemoryNewPage.Folder
        var name: String
    }

    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    let exists: (String) -> Bool
    let onCreate: (Request) -> Void
    @State private var request = Request(folder: .projects, name: "")
    @FocusState private var isFocused: Bool

    private var path: String? { SettingsMemoryNewPage.path(folder: request.folder, name: request.name) }

    private var problem: String? {
        guard !request.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        guard let path else { return SettingsMemoryNewPageL10n.nameInvalid }
        return exists(path) ? SettingsMemoryNewPageL10n.pageExists : nil
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Picker(SettingsMemoryNewPageL10n.folder, selection: $request.folder) {
                        ForEach(SettingsMemoryNewPage.Folder.allCases) { Text(SettingsMemoryNewPageL10n.name($0)).tag($0) }
                    }
                    TextField(SettingsMemoryNewPageL10n.pageName, text: $request.name)
                        .submitLabel(.done)
                        .focused($isFocused)
                        .onAppear { isFocused = true }
                        .onSubmit(create)
                } footer: {
                    if let problem {
                        Text(problem).foregroundStyle(palette.danger.color)
                    } else if let path {
                        Text(path).monospaced()
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(SettingsMemoryNewPageL10n.newPage)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(SettingsMemoryNewPageL10n.cancel) { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button(SettingsMemoryNewPageL10n.create, action: create).disabled(path == nil || problem != nil)
                }
            }
        }
        .tint(palette.primary.color)
        #if os(iOS)
        .presentationDetents([.medium, .large])
        #endif
    }

    private func create() {
        guard path != nil, problem == nil else { return }
        onCreate(request)
        dismiss()
    }
}
