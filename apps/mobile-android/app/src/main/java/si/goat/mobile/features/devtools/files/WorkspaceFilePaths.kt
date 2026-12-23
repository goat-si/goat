package si.goat.mobile.features.devtools.files

/** The paths a file can be opened with: relative to the workspace, or a file of the computer named in full. */
internal object WorkspaceFilePaths {
    private val DRIVE = Regex("^[A-Za-z]:[\\\\/]")

    /** A path from the root, from the home folder or from a drive, which the computer reads in place (file_io.rs resolve_read_target). */
    fun isAbsolute(path: String): Boolean = path.startsWith("/") || path.startsWith("~/") || DRIVE.containsMatchIn(path)

    /** [path] as the browser opens it: a full path inside [cwd] becomes the path in the workspace, any other stays whole. */
    fun inWorkspace(path: String, cwd: String): String {
        val clean = path.trim()
        if (!isAbsolute(clean) || !isAbsolute(cwd)) return clean
        val windows = DRIVE.containsMatchIn(cwd)
        val root = (if (windows) cwd.replace('\\', '/') else cwd).trimEnd('/') + "/"
        val full = if (windows) clean.replace('\\', '/') else clean
        return if (full.length > root.length && full.startsWith(root, ignoreCase = windows)) full.substring(root.length) else clean
    }

    /** The reason [path] cannot be opened, or null. A full path follows the same rules, apart from where it starts. */
    fun problem(path: String): String? {
        if (!isAbsolute(path)) return WorkspacePathValidator.validateRelativePath(path, allowEmpty = false)
        val refused = path.any(Char::isISOControl) || path.split('/', '\\').any { it == ".." }
        return if (refused) "Invalid path '$path': traversal rejected." else null
    }
}
