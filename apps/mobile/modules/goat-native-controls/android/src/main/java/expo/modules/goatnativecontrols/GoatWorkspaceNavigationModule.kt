package expo.modules.goatnativecontrols

import android.content.Context
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.Scrim
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.ViewCompositionStrategy
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.lerp
import androidx.compose.ui.unit.sp
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView

class GoatWorkspaceNavigationModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("GoatWorkspaceNavigation")
    View(GoatWorkspaceNavigationView::class) {
      Prop("tabs") { view: GoatWorkspaceNavigationView, value: List<String> -> view.tabs = value }
      Prop("selectedTab") { view: GoatWorkspaceNavigationView, value: String ->
        view.selectedTab = value
      }
      Prop("rail") { view: GoatWorkspaceNavigationView, value: Boolean -> view.rail = value }
      Prop("compactRail") { view: GoatWorkspaceNavigationView, value: Boolean ->
        view.compactRail = value
      }
      Prop("dark") { view: GoatWorkspaceNavigationView, value: Boolean -> view.dark = value }
      Prop("textScale") { view: GoatWorkspaceNavigationView, value: Float ->
        view.textScale = value
      }
      Prop("newEnabled") { view: GoatWorkspaceNavigationView, value: Boolean ->
        view.newEnabled = value
      }
      Prop("safeAreaTop") { view: GoatWorkspaceNavigationView, value: Float ->
        view.safeAreaTop = value
      }
      Prop("safeAreaBottom") { view: GoatWorkspaceNavigationView, value: Float ->
        view.safeAreaBottom = value
      }
      Prop("headerHeight") { view: GoatWorkspaceNavigationView, value: Float ->
        view.headerHeight = value
      }
      Prop("containerColor") { view: GoatWorkspaceNavigationView, value: Int ->
        view.containerColor = value
      }
      Prop("selectedColor") { view: GoatWorkspaceNavigationView, value: Int ->
        view.selectedColor = value
      }
      Prop("indicatorColor") { view: GoatWorkspaceNavigationView, value: Int ->
        view.indicatorColor = value
      }
      Prop("unselectedColor") { view: GoatWorkspaceNavigationView, value: Int ->
        view.unselectedColor = value
      }
      Prop("actionColor") { view: GoatWorkspaceNavigationView, value: Int ->
        view.actionColor = value
      }
      Prop("actionContentColor") { view: GoatWorkspaceNavigationView, value: Int ->
        view.actionContentColor = value
      }
      Prop("inboxBadgeCount") { view: GoatWorkspaceNavigationView, value: Int ->
        view.inboxBadgeCount = value
      }
      Events("onTabSelected", "onNewThread", "onOverlayChange")
    }
  }
}

/** One Material3 selection surface moves from below the list to its leading edge. */
class GoatWorkspaceNavigationView(
  context: Context,
  appContext: AppContext
) : ExpoView(context, appContext) {
  // Compose must remeasure native children when Yoga resizes the folded window.
  override val shouldUseAndroidLayout = true

  private val onTabSelected by EventDispatcher()
  private val onNewThread by EventDispatcher()
  private val onOverlayChange by EventDispatcher()
  var tabs by mutableStateOf(listOf("bots", "threads", "inbox", "library", "settings"))
  var selectedTab by mutableStateOf("bots")
  var rail by mutableStateOf(false)
  var compactRail by mutableStateOf(false)
  var dark by mutableStateOf(false)
  var textScale by mutableStateOf(1f)
  var newEnabled by mutableStateOf(false)
  var safeAreaTop by mutableStateOf(0f)
  var safeAreaBottom by mutableStateOf(0f)
  var headerHeight by mutableStateOf(56f)
  var containerColor by mutableStateOf(0)
  var selectedColor by mutableStateOf(0)
  var indicatorColor by mutableStateOf(0)
  var unselectedColor by mutableStateOf(0)
  var actionColor by mutableStateOf(0)
  var actionContentColor by mutableStateOf(0)
  var inboxBadgeCount by mutableStateOf(0)

  override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
    // Fabric measures the replacement bar before attaching it on a fold.
    // Compose needs an attached window to obtain its lifecycle recomposer.
    if (!isAttachedToWindow) {
      setMeasuredDimension(
        MeasureSpec.getSize(widthMeasureSpec),
        MeasureSpec.getSize(heightMeasureSpec)
      )
      return
    }
    super.onMeasure(widthMeasureSpec, heightMeasureSpec)
  }

  override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
    if (isAttachedToWindow) super.onLayout(changed, left, top, right, bottom)
  }

  override fun onAttachedToWindow() {
    super.onAttachedToWindow()
    requestLayout()
  }

  init {
    addView(
      ComposeView(context).apply {
        setViewCompositionStrategy(
          ViewCompositionStrategy.DisposeOnDetachedFromWindowOrReleasedFromPool
        )
        setContent {
          MaterialTheme(colorScheme = if (dark) darkColorScheme() else lightColorScheme()) {
            if (rail) {
              rail()
            } else {
              NavigationBar(
                modifier = Modifier.fillMaxSize(),
                containerColor = Color(containerColor),
                tonalElevation = androidx.compose.ui.unit.Dp(0f),
                windowInsets = WindowInsets(0),
              ) {
                tabs.forEach { tab ->
                  NavigationBarItem(
                    selected = selectedTab == tab,
                    onClick = { onTabSelected(mapOf("tab" to tab)) },
                    icon = { tabIcon(tab) },
                    label = {
                      // autoSize isn't in Text's element equality; re-key so new bounds apply.
                      key(textScale) {
                        Text(
                          tabTitle(tab),
                          maxLines = 1,
                          softWrap = false,
                          overflow = TextOverflow.Ellipsis,
                          autoSize = TextAutoSize.StepBased(
                            minFontSize = (8 * textScale).sp,
                            maxFontSize = (12 * textScale).sp,
                            stepSize = 0.5.sp,
                          ),
                        )
                      }
                    },
                    colors = NavigationBarItemDefaults.colors(
                      selectedIconColor = Color(selectedColor),
                      selectedTextColor = Color(selectedColor),
                      indicatorColor = Color(indicatorColor),
                      unselectedIconColor = Color(unselectedColor),
                      unselectedTextColor = Color(unselectedColor),
                    ),
                  )
                }
              }
            }
          }
        }
      },
      LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
    )
  }

  @Composable
  private fun rail() {
    // One rail surface widens in place over the list. Material's ModalWideNavigationRail
    // instead moves its destinations into a dialog window copy, which blanks them for a few
    // frames while the window attaches and lays them out at a different height.
    var expanded by remember { mutableStateOf(false) }
    // React Native sizes this view to the rail. While the rail is open it spans the workspace,
    // and it only widens once the host has made room, so the surface is never clipped.
    var roomy by remember { mutableStateOf(false) }
    val progress by animateFloatAsState(
      targetValue = if (expanded && roomy) 1f else 0f,
      animationSpec = MaterialTheme.motionScheme.defaultSpatialSpec(),
    )
    val overlay = expanded || progress != 0f
    LaunchedEffect(overlay) { onOverlayChange(mapOf("overlay" to overlay)) }
    // The activity handles Back before React Native, so an open rail closes first.
    val backDispatcher = (appContext.currentActivity as? ComponentActivity)?.onBackPressedDispatcher
    DisposableEffect(backDispatcher, expanded) {
      val callback = object : OnBackPressedCallback(expanded) {
        override fun handleOnBackPressed() {
          expanded = false
        }
      }
      backDispatcher?.addCallback(callback)
      onDispose { callback.remove() }
    }
    val railWidth = if (compactRail) COMPACT_RAIL_WIDTH else RAIL_WIDTH
    val expandedWidth = if (compactRail) COMPACT_EXPANDED_RAIL_WIDTH else EXPANDED_RAIL_WIDTH
    val railInset = if (compactRail) COMPACT_RAIL_INSET else RAIL_INSET
    val menuButtonSize = if (compactRail) COMPACT_ITEM_VISUAL_SIZE else ITEM_HEIGHT
    val menuIconSize = if (compactRail) COMPACT_ICON_SIZE else ICON_SIZE
    val primaryTabs = tabs.filter { it != "settings" }
    val settingsTab = tabs.firstOrNull { it == "settings" }
    val density = LocalDensity.current
    Box(
      Modifier.fillMaxSize().onSizeChanged {
        roomy = with(density) { it.width.toDp() } >= expandedWidth
      },
    ) {
      val fraction = progress.coerceIn(0f, 1f)
      if (fraction > 0f) {
        Scrim(
          contentDescription = "Close navigation rail",
          onClick = { expanded = false },
          alpha = { fraction },
        )
      }
      Column(
        Modifier
          .fillMaxHeight()
          .width(lerp(railWidth, expandedWidth, progress.coerceAtLeast(0f)))
          .shadow(RAIL_SHADOW * fraction, RAIL_EXPANDED_SHAPE, clip = false)
          .background(Color(containerColor), RAIL_EXPANDED_SHAPE)
          .padding(top = safeAreaTop.dp, bottom = safeAreaBottom.dp + 8.dp)
          .selectableGroup(),
      ) {
        // As tall as the list toolbar so the menu lines up with the toolbar's actions.
        Box(
          Modifier.height(headerHeight.dp).padding(start = railInset),
          contentAlignment = Alignment.CenterStart,
        ) {
          IconButton(
            onClick = { expanded = !expanded },
            modifier = Modifier
              .size(menuButtonSize)
              .semantics {
                contentDescription =
                  if (expanded) "Collapse navigation rail" else "Expand navigation rail"
              },
          ) {
            Icon(
              painterResource(R.drawable.goat_menu),
              contentDescription = null,
              modifier = Modifier.size(menuIconSize),
              tint = Color(unselectedColor),
            )
          }
        }
        if (selectedTab == "threads") {
          newThreadButton(
            fraction = fraction,
            railInset = railInset,
            expandedWidth = expandedWidth,
          ) {
            expanded = false
            onNewThread(emptyMap<String, Any>())
          }
        }
        Spacer(Modifier.height(if (compactRail) 16.dp else 20.dp))
        primaryTabs.forEach { tab ->
          railItem(
            tab = tab,
            fraction = fraction,
            railInset = railInset,
            expandedWidth = expandedWidth,
          ) {
            expanded = false
            onTabSelected(mapOf("tab" to tab))
          }
        }
        Spacer(Modifier.weight(1f))
        if (settingsTab != null) {
          railItem(
            tab = settingsTab,
            fraction = fraction,
            railInset = railInset,
            expandedWidth = expandedWidth,
          ) {
            expanded = false
            onTabSelected(mapOf("tab" to settingsTab))
          }
        }
      }
    }
  }

  /** The collapsed FAB widens with the rail and reveals its label as it goes. */
  @Composable
  private fun newThreadButton(
    fraction: Float,
    railInset: Dp,
    expandedWidth: Dp,
    onClick: () -> Unit,
  ) {
    val fabSize = if (compactRail) COMPACT_FAB_SIZE else FAB_SIZE
    val iconSize = if (compactRail) COMPACT_FAB_ICON_SIZE else ICON_SIZE
    val labelWidth = expandedWidth - railInset * 2 - (fabSize - iconSize) / 2 - iconSize - LABEL_GAP
    Surface(
      onClick = onClick,
      enabled = newEnabled,
      shape = if (compactRail) COMPACT_FAB_SHAPE else MaterialTheme.shapes.large,
      color = Color(actionColor),
      contentColor = Color(actionContentColor),
      shadowElevation = if (compactRail) 1.dp else 3.dp,
      modifier = Modifier
        .padding(start = railInset, top = if (compactRail) 6.dp else 10.dp)
        .height(fabSize)
        .width(lerp(fabSize, expandedWidth - railInset * 2, fraction))
        .alpha(if (newEnabled) 1f else DISABLED_ALPHA)
        .semantics { contentDescription = "New thread" },
    ) {
      Row(
        Modifier.padding(start = (fabSize - iconSize) / 2).clipToBounds(),
        verticalAlignment = Alignment.CenterVertically,
      ) {
        Icon(
          painterResource(R.drawable.goat_new_thread),
          contentDescription = null,
          modifier = Modifier.size(iconSize),
        )
        railLabel("New thread", fraction, maxWidth = labelWidth)
      }
    }
  }

  /**
   * A destination whose indicator stretches from a circle around the icon into a pill around
   * the icon and label. The icon never moves, so the collapsed and expanded rails share it.
   */
  @Composable
  private fun railItem(
    tab: String,
    fraction: Float,
    railInset: Dp,
    expandedWidth: Dp,
    onClick: () -> Unit,
  ) {
    val selected = selectedTab == tab
    val title = expandedTabTitle(tab)
    val badgeCount = if (tab == "inbox" && inboxBadgeCount > 0) inboxBadgeCount else 0
    val accessibilityLabel = if (badgeCount > 0) "$title, $badgeCount pending" else title
    val tint = Color(if (selected) selectedColor else unselectedColor)
    val visualSize = if (compactRail) COMPACT_ITEM_VISUAL_SIZE else ITEM_HEIGHT
    val touchHeight = if (compactRail) COMPACT_ITEM_TOUCH_HEIGHT else ITEM_HEIGHT + 4.dp
    val iconSize = if (compactRail) COMPACT_ICON_SIZE else ICON_SIZE
    val labelWidth =
      expandedWidth - railInset * 2 - (visualSize - iconSize) / 2 - iconSize - LABEL_GAP
    // Preserve full 48dp vertical touch target while rendering a crisp 40dp active pill on foldables.
    Box(
      Modifier
        .height(touchHeight)
        .width(lerp(if (compactRail) COMPACT_RAIL_WIDTH else RAIL_WIDTH, expandedWidth, fraction))
        .selectable(selected = selected, role = Role.Tab, onClick = onClick)
        .semantics { contentDescription = accessibilityLabel },
      contentAlignment = Alignment.CenterStart,
    ) {
      Box(
        Modifier
          .padding(start = railInset)
          .height(visualSize)
          .width(lerp(visualSize, expandedWidth - railInset * 2, fraction))
          .clip(CircleShape)
          .background(if (selected) Color(indicatorColor) else Color.Transparent),
      ) {
        Row(
          Modifier.fillMaxHeight().padding(start = (visualSize - iconSize) / 2).clipToBounds(),
          verticalAlignment = Alignment.CenterVertically,
        ) {
          tabIcon(tab, tint = tint, iconSize = iconSize)
          railLabel(title, fraction, tint, maxWidth = labelWidth)
        }
      }
    }
  }

  @Composable
  private fun tabIcon(tab: String, tint: Color? = null, iconSize: Dp = ICON_SIZE) {
    val badgeCount = if (tab == "inbox" && inboxBadgeCount > 0) inboxBadgeCount else 0
    val iconContent: @Composable () -> Unit = {
      if (tint != null) {
        Icon(
          tabIconPainter(tab),
          contentDescription = null,
          modifier = Modifier.size(iconSize),
          tint = tint,
        )
      } else {
        Icon(
          tabIconPainter(tab),
          contentDescription = null,
          modifier = Modifier.size(iconSize),
        )
      }
    }
    if (badgeCount > 0) {
      val badgeText = if (badgeCount > 99) "99+" else badgeCount.toString()
      val badgeContainer = if (dark) BADGE_DARK_CONTAINER else BADGE_LIGHT_CONTAINER
      val badgeContent = if (dark) BADGE_DARK_CONTENT else BADGE_LIGHT_CONTENT
      BadgedBox(
        badge = {
          Badge(
            containerColor = badgeContainer,
            contentColor = badgeContent,
            modifier = Modifier.semantics {
              contentDescription = "$badgeCount pending"
            },
          ) {
            Text(badgeText, maxLines = 1, softWrap = false)
          }
        },
      ) {
        iconContent()
      }
    } else {
      iconContent()
    }
  }

  @Composable
  private fun railLabel(
    text: String,
    fraction: Float,
    color: Color = Color.Unspecified,
    maxWidth: Dp = RAIL_LABEL_WIDTH,
  ) {
    // autoSize isn't in Text's element equality; re-key so new bounds apply.
    key(textScale) {
      Text(
        text,
        Modifier
          .padding(start = LABEL_GAP)
          // Sized against the open rail, not the animating row, so autosize settles once.
          .wrapContentWidth(Alignment.Start, unbounded = true)
          .widthIn(max = maxWidth)
          .alpha(labelAlpha(fraction))
          .clearAndSetSemantics {},
        color = color,
        style = MaterialTheme.typography.labelLarge,
        maxLines = 1,
        softWrap = false,
        overflow = TextOverflow.Ellipsis,
        autoSize = TextAutoSize.StepBased(
          minFontSize = (10 * textScale).sp,
          maxFontSize = (14 * textScale).sp,
          stepSize = 0.5.sp,
        ),
      )
    }
  }

  private fun tabTitle(tab: String) = when (tab) {
    "bots" -> "Bots"
    "threads" -> "Threads"
    "inbox" -> "Inbox"
    "library" -> "Library"
    "pullRequests" -> "Pulls"
    "usage" -> "Usage"
    else -> "Settings"
  }

  private fun expandedTabTitle(tab: String) =
    if (tab == "pullRequests") "Pull requests" else tabTitle(tab)

  @Composable
  private fun tabIconPainter(tab: String) = painterResource(
    when (tab) {
      "bots" -> R.drawable.goat_bots
      "threads" -> R.drawable.goat_chats
      "inbox" -> R.drawable.goat_inbox
      "library" -> R.drawable.goat_library
      "pullRequests" -> R.drawable.goat_pull_requests
      "usage" -> R.drawable.goat_usage
      else -> R.drawable.goat_settings
    }
  )

  private companion object {
    // Material's 80dp compact rail, minus 8dp: still a 48dp touch target with 12dp margins on tablets.
    val RAIL_WIDTH = 72.dp
    val EXPANDED_RAIL_WIDTH = 240.dp
    val RAIL_INSET = 12.dp
    val ITEM_HEIGHT = 48.dp
    val FAB_SIZE = 48.dp
    val ICON_SIZE = 24.dp
    // Slimmer 52dp rail on compact foldables (600-839dp) with 40dp visual pills inside 48dp touch rows.
    val COMPACT_RAIL_WIDTH = 52.dp
    val COMPACT_EXPANDED_RAIL_WIDTH = 224.dp
    val COMPACT_RAIL_INSET = 6.dp
    val COMPACT_ITEM_VISUAL_SIZE = 40.dp
    val COMPACT_ITEM_TOUCH_HEIGHT = 48.dp
    val COMPACT_FAB_SIZE = 40.dp
    val COMPACT_FAB_ICON_SIZE = 20.dp
    val COMPACT_ICON_SIZE = 21.dp
    val COMPACT_FAB_SHAPE = RoundedCornerShape(12.dp)
    val LABEL_GAP = 12.dp
    val RAIL_LABEL_WIDTH =
      EXPANDED_RAIL_WIDTH - RAIL_INSET * 2 - (ITEM_HEIGHT - ICON_SIZE) / 2 - ICON_SIZE - LABEL_GAP
    val RAIL_SHADOW = 6.dp
    val RAIL_EXPANDED_SHAPE = RoundedCornerShape(topEnd = 16.dp, bottomEnd = 16.dp)
    const val DISABLED_ALPHA = 0.4f
    // Matches GOAT 2 Needs-you/Unread accent tokens (#0169CC light / #3B9EFF dark).
    val BADGE_LIGHT_CONTAINER = Color(0xFF0169CC)
    val BADGE_LIGHT_CONTENT = Color(0xFFFFFFFF)
    val BADGE_DARK_CONTAINER = Color(0xFF3B9EFF)
    val BADGE_DARK_CONTENT = Color(0xFF020203)

    // Labels fade in over the second half of the widening, once there is room for them, and
    // fade out over the first half of the narrowing, before the surface clips them.
    fun labelAlpha(fraction: Float) = ((fraction - 0.5f) / 0.5f).coerceIn(0f, 1f)
  }
}
