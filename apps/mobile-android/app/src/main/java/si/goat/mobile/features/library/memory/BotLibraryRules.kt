package si.goat.mobile.features.library.memory

import si.goat.mobile.features.bots.BotLibraryFile

internal enum class BotLibraryFilter { ALL, MEDIA, FILES }
private val media = Regex("\\.(png|jpe?g|gif|webp|heic|heif|avif|svg|bmp|tiff?|mp4|mov|m4v|webm|mkv|avi|mp3|m4a|wav|aac|flac|ogg|opus)$", RegexOption.IGNORE_CASE)

/** RN features/goat-bot/mobileBotLibraryView.ts:18-34. */
internal fun filterBotLibraryFiles(files: List<BotLibraryFile>, filter: BotLibraryFilter, query: String): List<BotLibraryFile> =
    files.filter { file ->
        val isMedia = media.containsMatchIn(file.relativePath)
        (filter == BotLibraryFilter.ALL || isMedia == (filter == BotLibraryFilter.MEDIA)) &&
            file.relativePath.contains(query.trim(), ignoreCase = true)
    }
