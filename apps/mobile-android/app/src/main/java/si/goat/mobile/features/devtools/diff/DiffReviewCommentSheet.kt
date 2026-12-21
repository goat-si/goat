package si.goat.mobile.features.devtools.diff

import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.util.UUID
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSheetGrabber
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.sheet
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind

/** Selected diff line context for [ReviewAddCommentModalSheet]. */
data class DiffLineCommentTarget(
    val filePath: String,
    val line: DiffLineItem,
) {
    val unifiedLineNumber: Int? get() = line.newLine ?: line.oldLine
    val selectionLabel: String
        get() = unifiedLineNumber?.let { "LINE $it" } ?: "FILE COMMENT"
}

/** Pasted image attached to a review comment (mirrors iOS `ThreadReviewCommentImageAttachment`). */
data class ReviewCommentImageAttachment(
    val id: String = "rc-img-${UUID.randomUUID()}",
    val filename: String,
    val mimeType: String,
    val bytes: ByteArray,
    val uriString: String? = null,
) {
    val sizeLabel: String
        get() = when {
            bytes.size >= 1_048_576 -> String.format("%.1f MB", bytes.size / 1_048_576.0)
            bytes.size >= 1_024 -> String.format("%.1f KB", bytes.size / 1_024.0)
            else -> "${bytes.size} B"
        }

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is ReviewCommentImageAttachment) return false
        return id == other.id && filename == other.filename && mimeType == other.mimeType &&
            uriString == other.uriString && bytes.contentEquals(other.bytes)
    }

    override fun hashCode(): Int {
        var result = id.hashCode()
        result = 31 * result + filename.hashCode()
        result = 31 * result + mimeType.hashCode()
        result = 31 * result + bytes.contentHashCode()
        result = 31 * result + (uriString?.hashCode() ?: 0)
        return result
    }
}

data class ReviewCommentPasteResult(
    val attachments: List<ReviewCommentImageAttachment>,
    val errorMessage: String? = null,
)

/**
 * Pure image-format validation and clipboard paste normalization for review comments (S2-P2-3,
 * 1:1 parity with iOS `ThreadReviewCommentViewModel.swift`).
 */
object ReviewCommentPasteLogic {
    const val MAX_ATTACHMENTS = 100
    const val MAX_IMAGE_BYTES = 10 * 1024 * 1024

    fun detectImageFormat(bytes: ByteArray): Pair<String, String>? {
        if (bytes.size >= 4 &&
            bytes[0] == 0x89.toByte() && bytes[1] == 0x50.toByte() &&
            bytes[2] == 0x4E.toByte() && bytes[3] == 0x47.toByte()
        ) {
            return "image/png" to "png"
        }
        if (bytes.size >= 3 &&
            bytes[0] == 0xFF.toByte() && bytes[1] == 0xD8.toByte() && bytes[2] == 0xFF.toByte()
        ) {
            return "image/jpeg" to "jpg"
        }
        if (bytes.size >= 4 &&
            bytes[0] == 0x47.toByte() && bytes[1] == 0x49.toByte() &&
            bytes[2] == 0x46.toByte() && bytes[3] == 0x38.toByte()
        ) {
            return "image/gif" to "gif"
        }
        if (bytes.size >= 12 &&
            bytes[0] == 0x52.toByte() && bytes[1] == 0x49.toByte() &&
            bytes[2] == 0x46.toByte() && bytes[3] == 0x46.toByte() &&
            bytes[8] == 0x57.toByte() && bytes[9] == 0x45.toByte() &&
            bytes[10] == 0x42.toByte() && bytes[11] == 0x50.toByte()
        ) {
            return "image/webp" to "webp"
        }
        return null
    }

    fun pasteImages(
        existing: List<ReviewCommentImageAttachment>,
        payloads: List<ByteArray>,
        uriFactory: ((filename: String, bytes: ByteArray) -> String?)? = null,
    ): ReviewCommentPasteResult {
        if (payloads.isEmpty()) {
            return ReviewCommentPasteResult(existing, "No image on clipboard.")
        }
        val next = existing.toMutableList()
        var error: String? = null
        var addedAny = false
        var skippedUnsupported = false
        for (raw in payloads) {
            if (raw.isEmpty()) continue
            val detected = detectImageFormat(raw)
            if (detected == null) {
                skippedUnsupported = true
                continue
            }
            val (mimeType, ext) = detected
            val filename = "pasted-image-${next.size + 1}.$ext"
            if (raw.size > MAX_IMAGE_BYTES) {
                error = "$filename exceeds the 10 MB image limit."
                continue
            }
            if (next.size >= MAX_ATTACHMENTS) {
                error = "You can attach up to $MAX_ATTACHMENTS files per comment."
                break
            }
            val uri = if (uriFactory != null) {
                uriFactory.invoke(filename, raw) ?: run {
                    error = "Could not save pasted image."
                    continue
                }
            } else {
                null
            }
            next.add(
                ReviewCommentImageAttachment(
                    filename = filename,
                    mimeType = mimeType,
                    bytes = raw,
                    uriString = uri,
                ),
            )
            addedAny = true
        }
        if (!addedAny && error == null) {
            error = if (skippedUnsupported) "Unsupported image format." else "Could not paste image."
        }
        return ReviewCommentPasteResult(next, error)
    }

    internal fun readBoundedBytes(stream: InputStream, maxBytes: Int = MAX_IMAGE_BYTES + 1): ByteArray {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(16 * 1024)
        var remaining = maxBytes
        while (remaining > 0) {
            val read = stream.read(buf, 0, minOf(buf.size, remaining))
            if (read <= 0) break
            out.write(buf, 0, read)
            remaining -= read
        }
        return out.toByteArray()
    }

    fun readClipboardImagePayloads(context: Context): List<ByteArray> {
        val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return emptyList()
        val clip = manager.primaryClip ?: return emptyList()
        val resolver = context.contentResolver
        val out = mutableListOf<ByteArray>()
        for (i in 0 until clip.itemCount) {
            val uri: Uri = clip.getItemAt(i)?.uri ?: continue
            val mime = resolver.getType(uri).orEmpty()
            if (mime.isNotEmpty() && !mime.startsWith("image/", ignoreCase = true)) continue
            val bytes = runCatching {
                resolver.openInputStream(uri)?.use { readBoundedBytes(it, MAX_IMAGE_BYTES + 1) }
            }.getOrNull() ?: continue
            if (bytes.isNotEmpty()) out.add(bytes)
        }
        return out
    }

    fun persistTempImage(context: Context, filename: String, bytes: ByteArray): String? = runCatching {
        val dir = File(context.cacheDir, "review-pasted").apply { mkdirs() }
        val file = File(dir, "${UUID.randomUUID()}-$filename")
        file.writeBytes(bytes)
        Uri.fromFile(file).toString()
    }.getOrNull()
}

/**
 * RN `ReviewCommentComposerSheet` (`ThreadReviewComment--default.png`) 1:1 sheet body, usable
 * inside [ReviewAddCommentModalSheet] or hosted directly by the `ThreadReviewComment` route.
 */
@Composable
fun ReviewAddCommentSheetBody(
    target: DiffLineCommentTarget?,
    commentText: String,
    onCommentTextChange: (String) -> Unit,
    onDismiss: () -> Unit,
    onSubmit: () -> Unit,
    modifier: Modifier = Modifier,
    showGrabber: Boolean = false,
    filePathFallback: String? = null,
    scopeTitleFallback: String? = null,
    allowGeneralComment: Boolean = false,
    attachments: List<ReviewCommentImageAttachment> = emptyList(),
    attachmentError: String? = null,
    onPasteImageFromClipboard: (() -> Unit)? = null,
    onRemoveAttachment: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val closeLabel = stringResource(R.string.fleet_close)
    val addCommentLabel = stringResource(R.string.review_inline_add_comment)
    val commentLabel = stringResource(R.string.review_inline_comment)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.sheet)
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 20.dp)
            .padding(bottom = 28.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (showGrabber) GoatSheetGrabber()
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = GoatLayout.MinTouchTarget),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier
                    .size(GoatLayout.MinTouchTarget)
                    .clip(CircleShape)
                    .clickable(role = Role.Button, onClick = onDismiss)
                    .semantics { contentDescription = closeLabel },
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    modifier = Modifier.size(40.dp).clip(CircleShape).background(colors.groupedCard),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Rounded.Close, contentDescription = null, tint = colors.icon, modifier = Modifier.size(18.dp))
                }
            }
            Text(
                text = addCommentLabel,
                style = GoatType.HeaderTitle,
                color = colors.foreground,
                textAlign = TextAlign.Center,
                modifier = Modifier.weight(1f).semantics { heading() },
            )
            Spacer(modifier = Modifier.size(GoatLayout.MinTouchTarget))
        }

        if (target == null && !allowGeneralComment) {
            Surface(
                shape = RoundedCornerShape(22.dp),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 20.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = stringResource(R.string.review_inline_no_selection),
                        style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
                    Text(
                        text = stringResource(R.string.review_inline_select_line_first),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
        } else {
            Column(modifier = Modifier.padding(horizontal = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    text = target?.selectionLabel
                        ?: if (!filePathFallback.isNullOrBlank()) "FILE COMMENT" else "REVIEW COMMENT",
                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Bold),
                    color = colors.foregroundMuted,
                )
                Text(
                    text = target?.filePath
                        ?: filePathFallback?.takeIf { it.isNotBlank() }
                        ?: scopeTitleFallback?.takeIf { it.isNotBlank() }
                        ?: "Review",
                    style = GoatTokens.MonoStyle,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (target != null) {
                val (lineBg, lineFg, prefix) = when (target.line.kind) {
                    DiffLineKind.ADDITION -> Triple(colors.diffAddSurface, colors.diffAddForeground, "+")
                    DiffLineKind.DELETION -> Triple(colors.diffRemoveSurface, colors.diffRemoveForeground, "-")
                    else -> Triple(colors.card, colors.foreground, " ")
                }
                Surface(
                    shape = RoundedCornerShape(22.dp),
                    color = lineBg,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = target.unifiedLineNumber?.toString().orEmpty(),
                            style = GoatTokens.MonoStyle,
                            color = colors.foregroundMuted,
                            textAlign = TextAlign.End,
                            modifier = Modifier.width(34.dp),
                        )
                        Text(
                            text = "$prefix${target.line.content}",
                            style = GoatTokens.MonoStyle,
                            color = lineFg,
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = commentLabel,
                        style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foreground,
                    )
                    if (onPasteImageFromClipboard != null) {
                        OutlinedButton(
                            onClick = onPasteImageFromClipboard,
                            shape = CircleShape,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.ContentPaste,
                                contentDescription = null,
                                tint = colors.icon,
                                modifier = Modifier.size(16.dp),
                            )
                            Spacer(modifier = Modifier.width(6.dp))
                            Text(
                                text = "Paste image",
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.foreground,
                            )
                        }
                    }
                }
                OutlinedTextField(
                    value = commentText,
                    onValueChange = onCommentTextChange,
                    placeholder = {
                        Text("Leave a comment...", style = MaterialTheme.typography.bodyLarge, color = colors.foregroundTertiary)
                    },
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
                    shape = RoundedCornerShape(20.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        focusedContainerColor = colors.card,
                        unfocusedContainerColor = colors.card,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 128.dp),
                )
                if (attachments.isNotEmpty()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        for (att in attachments) {
                            Surface(
                                shape = RoundedCornerShape(14.dp),
                                color = colors.card,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            ) {
                                Row(
                                    modifier = Modifier.padding(start = 10.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    Icon(
                                        imageVector = Icons.Rounded.Image,
                                        contentDescription = null,
                                        tint = colors.icon,
                                        modifier = Modifier.size(16.dp),
                                    )
                                    Column {
                                        Text(
                                            text = att.filename,
                                            style = MaterialTheme.typography.labelMedium,
                                            color = colors.foreground,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        Text(
                                            text = att.sizeLabel,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = colors.foregroundMuted,
                                        )
                                    }
                                    if (onRemoveAttachment != null) {
                                        IconButton(
                                            onClick = { onRemoveAttachment(att.id) },
                                            modifier = Modifier.size(GoatTokens.MinTouchTarget),
                                        ) {
                                            Icon(
                                                imageVector = Icons.Rounded.Close,
                                                contentDescription = "Remove ${att.filename}",
                                                tint = colors.foregroundMuted,
                                                modifier = Modifier.size(16.dp),
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if (!attachmentError.isNullOrBlank()) {
                    Text(
                        text = attachmentError,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.danger,
                        modifier = Modifier.padding(horizontal = 4.dp),
                    )
                }
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                Button(
                    onClick = onSubmit,
                    enabled = commentText.trim().isNotEmpty() || attachments.isNotEmpty(),
                    shape = CircleShape,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                        disabledContainerColor = colors.secondarySurface,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = commentLabel },
                ) {
                    Text(commentLabel, style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

/** Modal bottom sheet wrapper around [ReviewAddCommentSheetBody] for inline presentation from [DiffViewerScreen]. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ReviewAddCommentModalSheet(
    target: DiffLineCommentTarget?,
    commentText: String,
    onCommentTextChange: (String) -> Unit,
    onDismiss: () -> Unit,
    onSubmit: () -> Unit,
    filePathFallback: String? = null,
    scopeTitleFallback: String? = null,
    allowGeneralComment: Boolean = true,
    attachments: List<ReviewCommentImageAttachment> = emptyList(),
    attachmentError: String? = null,
    onPasteImageFromClipboard: (() -> Unit)? = null,
    onRemoveAttachment: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.sheet,
        contentColor = colors.foreground,
        tonalElevation = 0.dp,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        dragHandle = { GoatSheetGrabber() },
    ) {
        ReviewAddCommentSheetBody(
            target = target,
            commentText = commentText,
            onCommentTextChange = onCommentTextChange,
            onDismiss = onDismiss,
            onSubmit = onSubmit,
            showGrabber = false,
            filePathFallback = filePathFallback,
            scopeTitleFallback = scopeTitleFallback,
            allowGeneralComment = allowGeneralComment,
            attachments = attachments,
            attachmentError = attachmentError,
            onPasteImageFromClipboard = onPasteImageFromClipboard,
            onRemoveAttachment = onRemoveAttachment,
        )
    }
}
