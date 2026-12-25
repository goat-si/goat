package si.goat.mobile.features.richcontent

import androidx.core.content.FileProvider

/**
 * Serves the files [RichContentSharing] hands to other apps. Android keeps one provider per class name, so a second plain
 * [FileProvider] in the manifest replaced the first and the receiving app could not read the file.
 */
class RichContentFileProvider : FileProvider()
