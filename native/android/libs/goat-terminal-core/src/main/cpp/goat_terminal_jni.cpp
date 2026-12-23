#include <jni.h>

#include <algorithm>
#include <cstdint>
#include <mutex>
#include <utility>
#include <vector>

#include <ghostty/vt.h>

namespace {

constexpr uint32_t kSnapshotMagic = 0x54563354;  // "T3VT" in little endian.
constexpr uint16_t kSnapshotVersion = 1;
// The pinned ABI measures max_scrollback in bytes despite its header saying lines.
// Match Ghostty's default scrollback-limit.
// Bytes of Ghostty pages (the header says lines, the library counts bytes, about 8 per cell). 2 MiB keeps a few
// thousand lines at phone widths and saves up to 8 MiB of native heap per open terminal against the old 10 MB.
constexpr size_t kMaxScrollbackBytes = 2 * 1024 * 1024;

enum CellFlag : uint16_t {
  kBold = 1 << 0,
  kItalic = 1 << 1,
  kFaint = 1 << 2,
  kInverse = 1 << 3,
  kInvisible = 1 << 4,
  kStrikethrough = 1 << 5,
  kOverline = 1 << 6,
  kUnderline = 1 << 7,
  kSelected = 1 << 8,
};

// TerminalModes in TerminalModes.kt.
enum ModeFlag : jint {
  kModeAlternateScreen = 1 << 0,
  kModeMouse = 1 << 1,
  kModeMouseUtf8 = 1 << 2,
  kModeMouseSgr = 1 << 3,
  kModeMouseUrxvt = 1 << 4,
  kModeMouseSgrPixels = 1 << 5,
  kModeAlternateScroll = 1 << 6,
  kModeCursorKeys = 1 << 7,
};

// How far a wrapped line is followed above and below the tapped row.
constexpr uint32_t kMaxWrappedRows = 200;

struct Session {
  GhosttyTerminal terminal = nullptr;
  GhosttyRenderState render_state = nullptr;
  GhosttyRenderStateRowIterator row_iterator = nullptr;
  GhosttyRenderStateRowCells row_cells = nullptr;
  std::vector<uint8_t> responses;
  std::mutex mutex;
};

class ByteWriter {
 public:
  explicit ByteWriter(size_t capacity) { bytes_.reserve(capacity); }

  void U8(uint8_t value) { bytes_.push_back(value); }

  void U16(uint16_t value) {
    U8(static_cast<uint8_t>(value));
    U8(static_cast<uint8_t>(value >> 8));
  }

  void U32(uint32_t value) {
    U16(static_cast<uint16_t>(value));
    U16(static_cast<uint16_t>(value >> 16));
  }

  void Bytes(const std::vector<uint8_t>& value) {
    bytes_.insert(bytes_.end(), value.begin(), value.end());
  }

  std::vector<uint8_t> Take() { return std::move(bytes_); }

 private:
  std::vector<uint8_t> bytes_;
};

Session* FromHandle(jlong handle) {
  return reinterpret_cast<Session*>(static_cast<intptr_t>(handle));
}

jbyteArray ToJavaBytes(JNIEnv* env, const std::vector<uint8_t>& bytes) {
  auto result = env->NewByteArray(static_cast<jsize>(bytes.size()));
  if (result != nullptr && !bytes.empty()) {
    env->SetByteArrayRegion(result, 0, static_cast<jsize>(bytes.size()),
                            reinterpret_cast<const jbyte*>(bytes.data()));
  }
  return result;
}

GhosttyColorRgb RgbFromArgb(jint color) {
  const auto value = static_cast<uint32_t>(color);
  return {
      .r = static_cast<uint8_t>(value >> 16),
      .g = static_cast<uint8_t>(value >> 8),
      .b = static_cast<uint8_t>(value),
  };
}

uint32_t ArgbFromRgb(GhosttyColorRgb color) {
  return 0xFF000000U | (static_cast<uint32_t>(color.r) << 16U) |
         (static_cast<uint32_t>(color.g) << 8U) | color.b;
}

GhosttyColorRgb Blend(GhosttyColorRgb foreground, GhosttyColorRgb background,
                      uint8_t foreground_weight) {
  const auto blend = [foreground_weight](uint8_t front, uint8_t back) {
    const uint16_t back_weight = 255 - foreground_weight;
    return static_cast<uint8_t>((front * foreground_weight + back * back_weight) / 255);
  };
  return {
      .r = blend(foreground.r, background.r),
      .g = blend(foreground.g, background.g),
      .b = blend(foreground.b, background.b),
  };
}

void AppendUtf8(std::vector<uint8_t>* output, uint32_t codepoint) {
  if (codepoint <= 0x7F) {
    output->push_back(static_cast<uint8_t>(codepoint));
  } else if (codepoint <= 0x7FF) {
    output->push_back(static_cast<uint8_t>(0xC0 | (codepoint >> 6)));
    output->push_back(static_cast<uint8_t>(0x80 | (codepoint & 0x3F)));
  } else if (codepoint <= 0xFFFF && !(codepoint >= 0xD800 && codepoint <= 0xDFFF)) {
    output->push_back(static_cast<uint8_t>(0xE0 | (codepoint >> 12)));
    output->push_back(static_cast<uint8_t>(0x80 | ((codepoint >> 6) & 0x3F)));
    output->push_back(static_cast<uint8_t>(0x80 | (codepoint & 0x3F)));
  } else if (codepoint <= 0x10FFFF) {
    output->push_back(static_cast<uint8_t>(0xF0 | (codepoint >> 18)));
    output->push_back(static_cast<uint8_t>(0x80 | ((codepoint >> 12) & 0x3F)));
    output->push_back(static_cast<uint8_t>(0x80 | ((codepoint >> 6) & 0x3F)));
    output->push_back(static_cast<uint8_t>(0x80 | (codepoint & 0x3F)));
  }
}

void OnWritePty(GhosttyTerminal, void* userdata, const uint8_t* data, size_t len) {
  auto* session = static_cast<Session*>(userdata);
  if (session == nullptr || data == nullptr || len == 0) return;
  session->responses.insert(session->responses.end(), data, data + len);
}

void ApplyTheme(Session* session, jint foreground, jint background, jint cursor,
                JNIEnv* env, jintArray palette_array) {
  auto foreground_rgb = RgbFromArgb(foreground);
  auto background_rgb = RgbFromArgb(background);
  auto cursor_rgb = RgbFromArgb(cursor);
  ghostty_terminal_set(session->terminal, GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND,
                       &foreground_rgb);
  ghostty_terminal_set(session->terminal, GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND,
                       &background_rgb);
  ghostty_terminal_set(session->terminal, GHOSTTY_TERMINAL_OPT_COLOR_CURSOR, &cursor_rgb);

  if (palette_array == nullptr) return;
  const auto palette_length = env->GetArrayLength(palette_array);
  if (palette_length <= 0) return;

  GhosttyColorRgb palette[256];
  if (ghostty_terminal_get(session->terminal,
                           GHOSTTY_TERMINAL_DATA_COLOR_PALETTE_DEFAULT,
                           palette) != GHOSTTY_SUCCESS) {
    return;
  }

  const auto copied_length = std::min<jsize>(palette_length, 256);
  std::vector<jint> colors(static_cast<size_t>(copied_length));
  env->GetIntArrayRegion(palette_array, 0, copied_length, colors.data());
  for (jsize index = 0; index < copied_length; ++index) {
    palette[index] = RgbFromArgb(colors[index]);
  }
  ghostty_terminal_set(session->terminal, GHOSTTY_TERMINAL_OPT_COLOR_PALETTE, palette);
}

void FreeSession(Session* session) {
  if (session == nullptr) return;
  ghostty_render_state_row_cells_free(session->row_cells);
  ghostty_render_state_row_iterator_free(session->row_iterator);
  ghostty_render_state_free(session->render_state);
  ghostty_terminal_free(session->terminal);
  delete session;
}

std::vector<uint8_t> DrainResponses(Session* session) {
  std::vector<uint8_t> responses;
  responses.swap(session->responses);
  return responses;
}

bool ViewportGridRef(Session* session, jint x, jint y, GhosttyGridRef* out) {
  *out = GhosttyGridRef{};
  out->size = sizeof(*out);
  GhosttyPoint point{};
  point.tag = GHOSTTY_POINT_TAG_VIEWPORT;
  point.value.coordinate.x = static_cast<uint16_t>(std::max<jint>(x, 0));
  point.value.coordinate.y = static_cast<uint32_t>(std::max<jint>(y, 0));
  return ghostty_terminal_grid_ref(session->terminal, point, out) == GHOSTTY_SUCCESS;
}

uint16_t StyleFlags(const GhosttyStyle& style, bool selected) {
  uint16_t flags = 0;
  if (style.bold) flags |= kBold;
  if (style.italic) flags |= kItalic;
  if (style.faint) flags |= kFaint;
  if (style.inverse) flags |= kInverse;
  if (style.invisible) flags |= kInvisible;
  if (style.strikethrough) flags |= kStrikethrough;
  if (style.overline) flags |= kOverline;
  if (style.underline != 0) flags |= kUnderline;
  if (selected) flags |= kSelected;
  return flags;
}

bool ScreenGridRef(Session* session, uint16_t x, uint32_t y, GhosttyGridRef* out) {
  *out = GhosttyGridRef{};
  out->size = sizeof(*out);
  GhosttyPoint point{};
  point.tag = GHOSTTY_POINT_TAG_SCREEN;
  point.value.coordinate.x = x;
  point.value.coordinate.y = y;
  return ghostty_terminal_grid_ref(session->terminal, point, out) == GHOSTTY_SUCCESS;
}

// Whether the line on screen row y continues on the next row.
bool RowWraps(Session* session, uint32_t y) {
  GhosttyGridRef ref;
  GhosttyRow row{};
  bool wraps = false;
  return ScreenGridRef(session, 0, y, &ref) && ghostty_grid_ref_row(&ref, &row) == GHOSTTY_SUCCESS &&
         ghostty_row_get(row, GHOSTTY_ROW_DATA_WRAP, &wraps) == GHOSTTY_SUCCESS && wraps;
}

// Appends the text of one cell. A cell nothing was printed to is a space, and the
// placeholders beside or before a wide glyph are nothing.
void AppendCellText(const GhosttyGridRef& ref, std::vector<uint8_t>* output) {
  GhosttyCell cell{};
  GhosttyCellWide wide = GHOSTTY_CELL_WIDE_NARROW;
  if (ghostty_grid_ref_cell(&ref, &cell) == GHOSTTY_SUCCESS) {
    ghostty_cell_get(cell, GHOSTTY_CELL_DATA_WIDE, &wide);
  }
  if (wide == GHOSTTY_CELL_WIDE_SPACER_TAIL || wide == GHOSTTY_CELL_WIDE_SPACER_HEAD) return;
  size_t length = 0;
  ghostty_grid_ref_graphemes(&ref, nullptr, 0, &length);
  std::vector<uint32_t> codepoints(length);
  if (length == 0 || ghostty_grid_ref_graphemes(&ref, codepoints.data(), codepoints.size(),
                                                &length) != GHOSTTY_SUCCESS) {
    output->push_back(' ');
    return;
  }
  for (size_t index = 0; index < length; ++index) AppendUtf8(output, codepoints[index]);
}

}  // namespace

extern "C" JNIEXPORT jlong JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeCreate(
    JNIEnv* env, jclass, jint cols, jint rows, jint cell_width, jint cell_height,
    jint foreground, jint background, jint cursor, jintArray palette) {
  auto* session = new Session();
  GhosttyTerminalOptions options = {
      .cols = static_cast<uint16_t>(std::clamp(cols, 1, 65535)),
      .rows = static_cast<uint16_t>(std::clamp(rows, 1, 65535)),
      .max_scrollback = kMaxScrollbackBytes,
  };
  if (ghostty_terminal_new(nullptr, &session->terminal, options) != GHOSTTY_SUCCESS ||
      ghostty_render_state_new(nullptr, &session->render_state) != GHOSTTY_SUCCESS ||
      ghostty_render_state_row_iterator_new(nullptr, &session->row_iterator) != GHOSTTY_SUCCESS ||
      ghostty_render_state_row_cells_new(nullptr, &session->row_cells) != GHOSTTY_SUCCESS) {
    FreeSession(session);
    return 0;
  }

  ghostty_terminal_set(session->terminal, GHOSTTY_TERMINAL_OPT_USERDATA, session);
  ghostty_terminal_set(session->terminal, GHOSTTY_TERMINAL_OPT_WRITE_PTY,
                       reinterpret_cast<const void*>(OnWritePty));
  ApplyTheme(session, foreground, background, cursor, env, palette);
  ghostty_terminal_resize(session->terminal, options.cols, options.rows,
                          static_cast<uint32_t>(std::max(cell_width, 1)),
                          static_cast<uint32_t>(std::max(cell_height, 1)));
  return static_cast<jlong>(reinterpret_cast<intptr_t>(session));
}

extern "C" JNIEXPORT void JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeDestroy(JNIEnv*, jclass, jlong handle) {
  FreeSession(FromHandle(handle));
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeFeed(JNIEnv* env, jclass, jlong handle,
                                                       jbyteArray data) {
  auto* session = FromHandle(handle);
  if (session == nullptr || data == nullptr) return env->NewByteArray(0);
  std::lock_guard<std::mutex> lock(session->mutex);
  const auto length = env->GetArrayLength(data);
  std::vector<uint8_t> bytes(static_cast<size_t>(length));
  if (length > 0) {
    env->GetByteArrayRegion(data, 0, length, reinterpret_cast<jbyte*>(bytes.data()));
    ghostty_terminal_vt_write(session->terminal, bytes.data(), bytes.size());
  }
  return ToJavaBytes(env, DrainResponses(session));
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeResize(
    JNIEnv* env, jclass, jlong handle, jint cols, jint rows, jint cell_width, jint cell_height) {
  auto* session = FromHandle(handle);
  if (session == nullptr) return env->NewByteArray(0);
  std::lock_guard<std::mutex> lock(session->mutex);
  ghostty_terminal_resize(session->terminal,
                          static_cast<uint16_t>(std::clamp(cols, 1, 65535)),
                          static_cast<uint16_t>(std::clamp(rows, 1, 65535)),
                          static_cast<uint32_t>(std::max(cell_width, 1)),
                          static_cast<uint32_t>(std::max(cell_height, 1)));
  return ToJavaBytes(env, DrainResponses(session));
}

extern "C" JNIEXPORT void JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeScroll(JNIEnv*, jclass, jlong handle,
                                                         jint rows) {
  auto* session = FromHandle(handle);
  if (session == nullptr || rows == 0) return;
  std::lock_guard<std::mutex> lock(session->mutex);
  GhosttyTerminalScrollViewport scroll = {
      .tag = GHOSTTY_SCROLL_VIEWPORT_DELTA,
      .value = {.delta = rows},
  };
  ghostty_terminal_scroll_viewport(session->terminal, scroll);
}

extern "C" JNIEXPORT void JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeSetTheme(
    JNIEnv* env, jclass, jlong handle, jint foreground, jint background, jint cursor,
    jintArray palette) {
  auto* session = FromHandle(handle);
  if (session == nullptr) return;
  std::lock_guard<std::mutex> lock(session->mutex);
  ApplyTheme(session, foreground, background, cursor, env, palette);
}

extern "C" JNIEXPORT jboolean JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeSelectWordAt(JNIEnv*, jclass,
                                                               jlong handle, jint x,
                                                               jint y) {
  auto* session = FromHandle(handle);
  if (session == nullptr) return JNI_FALSE;
  std::lock_guard<std::mutex> lock(session->mutex);
  GhosttyTerminalSelectWordOptions options{};
  options.size = sizeof(options);
  if (!ViewportGridRef(session, x, y, &options.ref)) return JNI_FALSE;
  GhosttySelection selection{};
  selection.size = sizeof(selection);
  if (ghostty_terminal_select_word(session->terminal, &options, &selection) !=
      GHOSTTY_SUCCESS) {
    return JNI_FALSE;
  }
  return ghostty_terminal_set(session->terminal, GHOSTTY_TERMINAL_OPT_SELECTION,
                              &selection) == GHOSTTY_SUCCESS
             ? JNI_TRUE
             : JNI_FALSE;
}

extern "C" JNIEXPORT void JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeExtendSelection(
    JNIEnv*, jclass, jlong handle, jint anchor_x, jint anchor_y, jint x, jint y) {
  auto* session = FromHandle(handle);
  if (session == nullptr) return;
  std::lock_guard<std::mutex> lock(session->mutex);
  GhosttySelection selection{};
  selection.size = sizeof(selection);
  if (!ViewportGridRef(session, anchor_x, anchor_y, &selection.start)) return;
  if (!ViewportGridRef(session, x, y, &selection.end)) return;
  ghostty_terminal_set(session->terminal, GHOSTTY_TERMINAL_OPT_SELECTION, &selection);
}

extern "C" JNIEXPORT jboolean JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeSelectAll(JNIEnv*, jclass,
                                                            jlong handle) {
  auto* session = FromHandle(handle);
  if (session == nullptr) return JNI_FALSE;
  std::lock_guard<std::mutex> lock(session->mutex);
  GhosttySelection selection{};
  selection.size = sizeof(selection);
  if (ghostty_terminal_select_all(session->terminal, &selection) != GHOSTTY_SUCCESS) {
    return JNI_FALSE;
  }
  return ghostty_terminal_set(session->terminal, GHOSTTY_TERMINAL_OPT_SELECTION,
                              &selection) == GHOSTTY_SUCCESS
             ? JNI_TRUE
             : JNI_FALSE;
}

extern "C" JNIEXPORT void JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeClearSelection(JNIEnv*, jclass,
                                                                 jlong handle) {
  auto* session = FromHandle(handle);
  if (session == nullptr) return;
  std::lock_guard<std::mutex> lock(session->mutex);
  ghostty_terminal_set(session->terminal, GHOSTTY_TERMINAL_OPT_SELECTION, nullptr);
}

// Returns the active selection as UTF-8 bytes (soft-wrapped lines unwrapped,
// trailing whitespace trimmed), or null when there is no selection.
extern "C" JNIEXPORT jbyteArray JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeGetSelectionText(JNIEnv* env, jclass,
                                                                   jlong handle) {
  auto* session = FromHandle(handle);
  if (session == nullptr) return nullptr;
  std::lock_guard<std::mutex> lock(session->mutex);
  GhosttyTerminalSelectionFormatOptions options{};
  options.size = sizeof(options);
  options.emit = GHOSTTY_FORMATTER_FORMAT_PLAIN;
  options.unwrap = true;
  options.trim = true;
  uint8_t* bytes = nullptr;
  size_t len = 0;
  if (ghostty_terminal_selection_format_alloc(session->terminal, nullptr, options,
                                              &bytes, &len) != GHOSTTY_SUCCESS ||
      bytes == nullptr) {
    return nullptr;
  }
  auto result = env->NewByteArray(static_cast<jsize>(len));
  if (result != nullptr && len > 0) {
    env->SetByteArrayRegion(result, 0, static_cast<jsize>(len),
                            reinterpret_cast<const jbyte*>(bytes));
  }
  ghostty_free(nullptr, bytes, len);
  return result;
}

extern "C" JNIEXPORT jint JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeModes(JNIEnv*, jclass, jlong handle) {
  auto* session = FromHandle(handle);
  if (session == nullptr) return 0;
  std::lock_guard<std::mutex> lock(session->mutex);
  jint flags = 0;
  GhosttyTerminalScreen screen = GHOSTTY_TERMINAL_SCREEN_PRIMARY;
  if (ghostty_terminal_get(session->terminal, GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN, &screen) ==
          GHOSTTY_SUCCESS &&
      screen == GHOSTTY_TERMINAL_SCREEN_ALTERNATE) {
    flags |= kModeAlternateScreen;
  }
  const std::pair<GhosttyMode, jint> modes[] = {
      {GHOSTTY_MODE_NORMAL_MOUSE, kModeMouse},
      {GHOSTTY_MODE_BUTTON_MOUSE, kModeMouse},
      {GHOSTTY_MODE_ANY_MOUSE, kModeMouse},
      {GHOSTTY_MODE_UTF8_MOUSE, kModeMouseUtf8},
      {GHOSTTY_MODE_SGR_MOUSE, kModeMouseSgr},
      {GHOSTTY_MODE_URXVT_MOUSE, kModeMouseUrxvt},
      {GHOSTTY_MODE_SGR_PIXELS_MOUSE, kModeMouseSgrPixels},
      {GHOSTTY_MODE_ALT_SCROLL, kModeAlternateScroll},
      {GHOSTTY_MODE_DECCKM, kModeCursorKeys},
  };
  for (const auto& [mode, flag] : modes) {
    bool on = false;
    if (ghostty_terminal_mode_get(session->terminal, mode, &on) == GHOSTTY_SUCCESS && on) {
      flags |= flag;
    }
  }
  return flags;
}

// The whole line at a viewport cell and the OSC 8 link of that cell. TerminalTap.decode
// reads it: the cell's offset in the line and the link's length in bytes, the link, the line.
extern "C" JNIEXPORT jbyteArray JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeTapTarget(JNIEnv* env, jclass, jlong handle,
                                                            jint x, jint y) {
  auto* session = FromHandle(handle);
  if (session == nullptr || x < 0 || y < 0) return nullptr;
  std::lock_guard<std::mutex> lock(session->mutex);
  uint16_t cols = 0;
  GhosttyGridRef tapped;
  GhosttyPointCoordinate at{};
  if (ghostty_terminal_get(session->terminal, GHOSTTY_TERMINAL_DATA_COLS, &cols) !=
          GHOSTTY_SUCCESS ||
      x >= cols || !ViewportGridRef(session, x, y, &tapped) ||
      ghostty_terminal_point_from_grid_ref(session->terminal, &tapped, GHOSTTY_POINT_TAG_SCREEN,
                                           &at) != GHOSTTY_SUCCESS) {
    return nullptr;
  }

  size_t link_length = 0;
  ghostty_grid_ref_hyperlink_uri(&tapped, nullptr, 0, &link_length);
  std::vector<uint8_t> link(link_length);
  if (link_length > 0 && ghostty_grid_ref_hyperlink_uri(&tapped, link.data(), link.size(),
                                                        &link_length) != GHOSTTY_SUCCESS) {
    link.clear();
  }

  uint32_t first = at.y;
  while (first > 0 && at.y - first < kMaxWrappedRows && RowWraps(session, first - 1)) --first;
  std::vector<uint8_t> line;
  size_t offset = 0;
  for (uint32_t row = first;; ++row) {
    for (uint16_t column = 0; column < cols; ++column) {
      GhosttyGridRef ref;
      if (!ScreenGridRef(session, column, row, &ref)) break;
      const size_t start = line.size();
      AppendCellText(ref, &line);
      if (row == at.y && column <= at.x && line.size() > start) offset = start;
    }
    if (!RowWraps(session, row) || (row > at.y && row - at.y >= kMaxWrappedRows)) break;
  }

  ByteWriter writer(8 + link.size() + line.size());
  writer.U32(static_cast<uint32_t>(offset));
  writer.U32(static_cast<uint32_t>(link.size()));
  writer.Bytes(link);
  writer.Bytes(line);
  return ToJavaBytes(env, writer.Take());
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_expo_modules_goatterminal_GhosttyBridge_nativeSnapshot(JNIEnv* env, jclass,
                                                           jlong handle) {
  auto* session = FromHandle(handle);
  if (session == nullptr) return env->NewByteArray(0);
  std::lock_guard<std::mutex> lock(session->mutex);

  if (ghostty_render_state_update(session->render_state, session->terminal) != GHOSTTY_SUCCESS) {
    return env->NewByteArray(0);
  }

  uint16_t cols = 0;
  uint16_t rows = 0;
  bool cursor_visible = false;
  bool cursor_in_viewport = false;
  bool cursor_blinking = false;
  uint16_t cursor_x = 0xFFFF;
  uint16_t cursor_y = 0xFFFF;
  GhosttyRenderStateCursorVisualStyle cursor_style =
      GHOSTTY_RENDER_STATE_CURSOR_VISUAL_STYLE_BLOCK;
  ghostty_render_state_get(session->render_state, GHOSTTY_RENDER_STATE_DATA_COLS, &cols);
  ghostty_render_state_get(session->render_state, GHOSTTY_RENDER_STATE_DATA_ROWS, &rows);
  ghostty_render_state_get(session->render_state, GHOSTTY_RENDER_STATE_DATA_CURSOR_VISIBLE,
                           &cursor_visible);
  ghostty_render_state_get(session->render_state,
                           GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_HAS_VALUE,
                           &cursor_in_viewport);
  ghostty_render_state_get(session->render_state, GHOSTTY_RENDER_STATE_DATA_CURSOR_BLINKING,
                           &cursor_blinking);
  ghostty_render_state_get(session->render_state,
                           GHOSTTY_RENDER_STATE_DATA_CURSOR_VISUAL_STYLE, &cursor_style);
  if (cursor_in_viewport) {
    ghostty_render_state_get(session->render_state,
                             GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_X, &cursor_x);
    ghostty_render_state_get(session->render_state,
                             GHOSTTY_RENDER_STATE_DATA_CURSOR_VIEWPORT_Y, &cursor_y);
  }

  GhosttyRenderStateColors colors{};
  colors.size = sizeof(colors);
  if (ghostty_render_state_colors_get(session->render_state, &colors) != GHOSTTY_SUCCESS) {
    return env->NewByteArray(0);
  }
  const auto cursor_color = colors.cursor_has_value ? colors.cursor : colors.foreground;

  ByteWriter writer(32 + static_cast<size_t>(cols) * rows * 14);
  writer.U32(kSnapshotMagic);
  writer.U16(kSnapshotVersion);
  writer.U16(cols);
  writer.U16(rows);
  writer.U16(cursor_x);
  writer.U16(cursor_y);
  writer.U8(cursor_visible && cursor_in_viewport ? 1 : 0);
  writer.U8(static_cast<uint8_t>(cursor_style));
  writer.U8(cursor_blinking ? 1 : 0);
  writer.U8(0);
  writer.U32(ArgbFromRgb(colors.foreground));
  writer.U32(ArgbFromRgb(colors.background));
  writer.U32(ArgbFromRgb(cursor_color));

  if (ghostty_render_state_get(session->render_state,
                               GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR,
                               &session->row_iterator) != GHOSTTY_SUCCESS) {
    return env->NewByteArray(0);
  }

  uint16_t written_rows = 0;
  while (written_rows < rows &&
         ghostty_render_state_row_iterator_next(session->row_iterator)) {
    if (ghostty_render_state_row_get(session->row_iterator,
                                     GHOSTTY_RENDER_STATE_ROW_DATA_CELLS,
                                     &session->row_cells) != GHOSTTY_SUCCESS) {
      break;
    }

    uint16_t written_cols = 0;
    while (written_cols < cols && ghostty_render_state_row_cells_next(session->row_cells)) {
      GhosttyStyle style{};
      style.size = sizeof(style);
      bool selected = false;
      GhosttyColorRgb foreground = colors.foreground;
      GhosttyColorRgb background = colors.background;
      ghostty_render_state_row_cells_get(session->row_cells,
                                         GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
                                         &style);
      ghostty_render_state_row_cells_get(session->row_cells,
                                         GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_SELECTED,
                                         &selected);
      ghostty_render_state_row_cells_get(session->row_cells,
                                         GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_FG_COLOR,
                                         &foreground);
      ghostty_render_state_row_cells_get(session->row_cells,
                                         GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_BG_COLOR,
                                         &background);
      if (style.inverse) std::swap(foreground, background);
      if (style.faint) foreground = Blend(foreground, background, 155);

      uint32_t grapheme_count = 0;
      ghostty_render_state_row_cells_get(
          session->row_cells, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_LEN,
          &grapheme_count);
      std::vector<uint8_t> utf8;
      if (grapheme_count > 0) {
        std::vector<uint32_t> codepoints(grapheme_count);
        if (ghostty_render_state_row_cells_get(
                session->row_cells, GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_BUF,
                codepoints.data()) == GHOSTTY_SUCCESS) {
          utf8.reserve(grapheme_count * 4);
          for (const auto codepoint : codepoints) AppendUtf8(&utf8, codepoint);
        }
      }

      const auto text_length = static_cast<uint16_t>(std::min<size_t>(utf8.size(), 65535));
      writer.U32(ArgbFromRgb(foreground));
      writer.U32(ArgbFromRgb(background));
      writer.U16(StyleFlags(style, selected));
      writer.U16(text_length);
      if (text_length != utf8.size()) utf8.resize(text_length);
      writer.Bytes(utf8);
      ++written_cols;
    }

    while (written_cols++ < cols) {
      writer.U32(ArgbFromRgb(colors.foreground));
      writer.U32(ArgbFromRgb(colors.background));
      writer.U16(0);
      writer.U16(0);
    }
    ++written_rows;
  }

  while (written_rows++ < rows) {
    for (uint16_t column = 0; column < cols; ++column) {
      writer.U32(ArgbFromRgb(colors.foreground));
      writer.U32(ArgbFromRgb(colors.background));
      writer.U16(0);
      writer.U16(0);
    }
  }

  return ToJavaBytes(env, writer.Take());
}
