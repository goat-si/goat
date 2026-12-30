#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for the records of project_sections_ffi.rs where the Rust core is not linked, which is only "swift test" on a Mac. The
// app never compiles this part. The rule has no stand-in, because the thread list needs the core.

struct FfiSectionRepositoryOrigin: Sendable, Equatable, Hashable {
    var canonicalKey: String
    var displayName: String?
}

struct FfiSectionRepository: Sendable, Equatable, Hashable {
    var canonicalKey: String
    var displayName: String?
    var name: String?
    var rootPath: String?
    var origin: FfiSectionRepositoryOrigin?
}
#endif
