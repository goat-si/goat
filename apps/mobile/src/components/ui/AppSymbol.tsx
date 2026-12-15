import { StyleSheet, View } from "react-native";
import type { Icon } from "@tabler/icons-react-native/types";
/* Package-root imports eagerly register the entire Tabler icon set in Metro. */
import IconAdjustmentsHorizontal from "@tabler/icons-react-native/IconAdjustmentsHorizontal";
import IconAlignLeft from "@tabler/icons-react-native/IconAlignLeft";
import IconAlertCircle from "@tabler/icons-react-native/IconAlertCircle";
import IconAlertCircleFilled from "@tabler/icons-react-native/IconAlertCircleFilled";
import IconAlertOctagonFilled from "@tabler/icons-react-native/IconAlertOctagonFilled";
import IconAlertTriangle from "@tabler/icons-react-native/IconAlertTriangle";
import IconLayoutGrid from "@tabler/icons-react-native/IconLayoutGrid";
import IconArchive from "@tabler/icons-react-native/IconArchive";
import IconCalendarClock from "@tabler/icons-react-native/IconCalendarClock";
import IconPointer from "@tabler/icons-react-native/IconPointer";
import IconArrowBackUp from "@tabler/icons-react-native/IconArrowBackUp";
import IconArrowDown from "@tabler/icons-react-native/IconArrowDown";
import IconArrowForwardUp from "@tabler/icons-react-native/IconArrowForwardUp";
import IconArrowLeft from "@tabler/icons-react-native/IconArrowLeft";
import IconArrowRight from "@tabler/icons-react-native/IconArrowRight";
import IconArrowDownCircle from "@tabler/icons-react-native/IconArrowDownCircle";
import IconArrowRightCircle from "@tabler/icons-react-native/IconArrowRightCircle";
import IconArrowUp from "@tabler/icons-react-native/IconArrowUp";
import IconArrowUpCircle from "@tabler/icons-react-native/IconArrowUpCircle";
import IconArrowUpRight from "@tabler/icons-react-native/IconArrowUpRight";
import IconArrowUpRightCircle from "@tabler/icons-react-native/IconArrowUpRightCircle";
import IconArrowsLeftRight from "@tabler/icons-react-native/IconArrowsLeftRight";
import IconArrowsDiagonal2 from "@tabler/icons-react-native/IconArrowsDiagonal2";
import IconArrowsMaximize from "@tabler/icons-react-native/IconArrowsMaximize";
import IconArrowsMinimize from "@tabler/icons-react-native/IconArrowsMinimize";
import IconArrowsSort from "@tabler/icons-react-native/IconArrowsSort";
import IconBan from "@tabler/icons-react-native/IconBan";
import IconBellRinging from "@tabler/icons-react-native/IconBellRinging";
import IconBolt from "@tabler/icons-react-native/IconBolt";
import IconBoltOff from "@tabler/icons-react-native/IconBoltOff";
import IconBook from "@tabler/icons-react-native/IconBook";
import IconBox from "@tabler/icons-react-native/IconBox";
import IconBrain from "@tabler/icons-react-native/IconBrain";
import IconBriefcase from "@tabler/icons-react-native/IconBriefcase";
import IconCamera from "@tabler/icons-react-native/IconCamera";
import IconCar from "@tabler/icons-react-native/IconCar";
import IconChartBar from "@tabler/icons-react-native/IconChartBar";
import IconCheck from "@tabler/icons-react-native/IconCheck";
import IconCloud from "@tabler/icons-react-native/IconCloud";
import IconChevronDown from "@tabler/icons-react-native/IconChevronDown";
import IconChevronLeft from "@tabler/icons-react-native/IconChevronLeft";
import IconChevronRight from "@tabler/icons-react-native/IconChevronRight";
import IconChevronUp from "@tabler/icons-react-native/IconChevronUp";
import IconCircle from "@tabler/icons-react-native/IconCircle";
import IconCircleFilled from "@tabler/icons-react-native/IconCircleFilled";
import IconCircleCheck from "@tabler/icons-react-native/IconCircleCheck";
import IconCircleDashed from "@tabler/icons-react-native/IconCircleDashed";
import IconCircleDot from "@tabler/icons-react-native/IconCircleDot";
import IconCircleDotted from "@tabler/icons-react-native/IconCircleDotted";
import IconCircleXFilled from "@tabler/icons-react-native/IconCircleXFilled";
import IconClipboard from "@tabler/icons-react-native/IconClipboard";
import IconMoodPlus from "@tabler/icons-react-native/IconMoodPlus";
import IconTag from "@tabler/icons-react-native/IconTag";
import IconTicket from "@tabler/icons-react-native/IconTicket";
import IconClock from "@tabler/icons-react-native/IconClock";
import IconCode from "@tabler/icons-react-native/IconCode";
import IconContrast from "@tabler/icons-react-native/IconContrast";
import IconCopy from "@tabler/icons-react-native/IconCopy";
import IconCpu from "@tabler/icons-react-native/IconCpu";
import IconCursorText from "@tabler/icons-react-native/IconCursorText";
import IconDatabase from "@tabler/icons-react-native/IconDatabase";
import IconDeviceDesktop from "@tabler/icons-react-native/IconDeviceDesktop";
import IconDeviceLaptop from "@tabler/icons-react-native/IconDeviceLaptop";
import IconDeviceMobile from "@tabler/icons-react-native/IconDeviceMobile";
import IconDots from "@tabler/icons-react-native/IconDots";
import IconPlusMinus from "@tabler/icons-react-native/IconPlusMinus";
import IconDotsVertical from "@tabler/icons-react-native/IconDotsVertical";
import IconDotsCircleHorizontal from "@tabler/icons-react-native/IconDotsCircleHorizontal";
import IconEdit from "@tabler/icons-react-native/IconEdit";
import IconExternalLink from "@tabler/icons-react-native/IconExternalLink";
import IconEyeOff from "@tabler/icons-react-native/IconEyeOff";
import IconEye from "@tabler/icons-react-native/IconEye";
import IconFileText from "@tabler/icons-react-native/IconFileText";
import IconFileDiff from "@tabler/icons-react-native/IconFileDiff";
import IconFilter from "@tabler/icons-react-native/IconFilter";
import IconFilterFilled from "@tabler/icons-react-native/IconFilterFilled";
import IconFolder from "@tabler/icons-react-native/IconFolder";
import IconFolderOpen from "@tabler/icons-react-native/IconFolderOpen";
import IconHeadphones from "@tabler/icons-react-native/IconHeadphones";
import IconFolderPlus from "@tabler/icons-react-native/IconFolderPlus";
import IconGitPullRequestClosed from "@tabler/icons-react-native/IconGitPullRequestClosed";
import IconGitPullRequestDraft from "@tabler/icons-react-native/IconGitPullRequestDraft";
import IconGitCommit from "@tabler/icons-react-native/IconGitCommit";
import IconGitBranch from "@tabler/icons-react-native/IconGitBranch";
import IconGitMerge from "@tabler/icons-react-native/IconGitMerge";
import IconGitPullRequest from "@tabler/icons-react-native/IconGitPullRequest";
import IconHammer from "@tabler/icons-react-native/IconHammer";
import IconHelpCircle from "@tabler/icons-react-native/IconHelpCircle";
import IconHelpCircleFilled from "@tabler/icons-react-native/IconHelpCircleFilled";
import IconHistory from "@tabler/icons-react-native/IconHistory";
import IconHome from "@tabler/icons-react-native/IconHome";
import IconHourglass from "@tabler/icons-react-native/IconHourglass";
import IconInbox from "@tabler/icons-react-native/IconInbox";
import IconInfoCircle from "@tabler/icons-react-native/IconInfoCircle";
import IconKeyboard from "@tabler/icons-react-native/IconKeyboard";
import IconKeyboardHide from "@tabler/icons-react-native/IconKeyboardHide";
import IconLock from "@tabler/icons-react-native/IconLock";
import IconLogout from "@tabler/icons-react-native/IconLogout";
import IconLayoutColumns from "@tabler/icons-react-native/IconLayoutColumns";
import IconLayoutSidebar from "@tabler/icons-react-native/IconLayoutSidebar";
import IconLayoutSidebarRight from "@tabler/icons-react-native/IconLayoutSidebarRight";
import IconLetterSpacing from "@tabler/icons-react-native/IconLetterSpacing";
import IconList from "@tabler/icons-react-native/IconList";
import IconMicrophone from "@tabler/icons-react-native/IconMicrophone";
import IconLink from "@tabler/icons-react-native/IconLink";
import IconListNumbers from "@tabler/icons-react-native/IconListNumbers";
import IconMail from "@tabler/icons-react-native/IconMail";
import IconMailOpened from "@tabler/icons-react-native/IconMailOpened";
import IconMenu2 from "@tabler/icons-react-native/IconMenu2";
import IconMessageCircleQuestion from "@tabler/icons-react-native/IconMessageCircleQuestion";
import IconMessage from "@tabler/icons-react-native/IconMessage";
import IconMessagePlus from "@tabler/icons-react-native/IconMessagePlus";
import IconMessages from "@tabler/icons-react-native/IconMessages";
import IconMinus from "@tabler/icons-react-native/IconMinus";
import IconMoon from "@tabler/icons-react-native/IconMoon";
import IconMovie from "@tabler/icons-react-native/IconMovie";
import IconNetwork from "@tabler/icons-react-native/IconNetwork";
import IconPalette from "@tabler/icons-react-native/IconPalette";
import IconPencil from "@tabler/icons-react-native/IconPencil";
import IconPlug from "@tabler/icons-react-native/IconPlug";
import IconPhoto from "@tabler/icons-react-native/IconPhoto";
import IconLibraryPhoto from "@tabler/icons-react-native/IconLibraryPhoto";
import IconPictureInPicture from "@tabler/icons-react-native/IconPictureInPicture";
import IconPictureInPictureOff from "@tabler/icons-react-native/IconPictureInPictureOff";
import IconPin from "@tabler/icons-react-native/IconPin";
import IconPinnedOff from "@tabler/icons-react-native/IconPinnedOff";
import IconPlayerPause from "@tabler/icons-react-native/IconPlayerPause";
import IconPlayerPlay from "@tabler/icons-react-native/IconPlayerPlay";
import IconPlayerStopFilled from "@tabler/icons-react-native/IconPlayerStopFilled";
import IconPlus from "@tabler/icons-react-native/IconPlus";
import IconPower from "@tabler/icons-react-native/IconPower";
import IconQrcode from "@tabler/icons-react-native/IconQrcode";
import IconRefresh from "@tabler/icons-react-native/IconRefresh";
import IconRotate from "@tabler/icons-react-native/IconRotate";
import IconRepeat from "@tabler/icons-react-native/IconRepeat";
import IconSearch from "@tabler/icons-react-native/IconSearch";
import IconShare from "@tabler/icons-react-native/IconShare";
import IconServer from "@tabler/icons-react-native/IconServer";
import IconSettings from "@tabler/icons-react-native/IconSettings";
import IconShieldCheck from "@tabler/icons-react-native/IconShieldCheck";
import IconShieldLock from "@tabler/icons-react-native/IconShieldLock";
import IconSparkles from "@tabler/icons-react-native/IconSparkles";
import IconStack2 from "@tabler/icons-react-native/IconStack2";
import IconStar from "@tabler/icons-react-native/IconStar";
import IconStarFilled from "@tabler/icons-react-native/IconStarFilled";
import IconStethoscope from "@tabler/icons-react-native/IconStethoscope";
import IconSun from "@tabler/icons-react-native/IconSun";
import IconShieldQuestion from "@tabler/icons-react-native/IconShieldQuestion";
import IconTable from "@tabler/icons-react-native/IconTable";
import IconTarget from "@tabler/icons-react-native/IconTarget";
import IconInfinity from "@tabler/icons-react-native/IconInfinity";
import IconTerminal2 from "@tabler/icons-react-native/IconTerminal2";
import IconTextDecrease from "@tabler/icons-react-native/IconTextDecrease";
import IconTextIncrease from "@tabler/icons-react-native/IconTextIncrease";
import IconTool from "@tabler/icons-react-native/IconTool";
import IconTools from "@tabler/icons-react-native/IconTools";
import IconTrash from "@tabler/icons-react-native/IconTrash";
import IconTypography from "@tabler/icons-react-native/IconTypography";
import IconSitemap from "@tabler/icons-react-native/IconSitemap";
import IconUpload from "@tabler/icons-react-native/IconUpload";
import IconUserCircle from "@tabler/icons-react-native/IconUserCircle";
import IconUserCheck from "@tabler/icons-react-native/IconUserCheck";
import IconUserX from "@tabler/icons-react-native/IconUserX";
import IconUserQuestion from "@tabler/icons-react-native/IconUserQuestion";
import IconUserPlus from "@tabler/icons-react-native/IconUserPlus";
import IconUsers from "@tabler/icons-react-native/IconUsers";
import IconWifi from "@tabler/icons-react-native/IconWifi";
import IconWifiOff from "@tabler/icons-react-native/IconWifiOff";
import IconWorld from "@tabler/icons-react-native/IconWorld";
import IconX from "@tabler/icons-react-native/IconX";
import IconZoomIn from "@tabler/icons-react-native/IconZoomIn";
import IconZoomOut from "@tabler/icons-react-native/IconZoomOut";
import IconZoomReset from "@tabler/icons-react-native/IconZoomReset";
import type { AndroidSymbol, SFSymbol, SymbolViewProps } from "expo-symbols";
import { withUniwind } from "uniwind";

const ANDROID_ICON_BY_SF_SYMBOL = {
  "1.magnifyingglass": IconZoomReset,
  plusminus: IconPlusMinus,
  "git.pull-request.closed": IconGitPullRequestClosed,
  "git.pull-request.draft": IconGitPullRequestDraft,
  "git.commit": IconGitCommit,
  "arrow.branch": IconGitBranch,
  "arrow.left": IconArrowLeft,
  "arrow.right": IconArrowRight,
  "arrow.left.arrow.right": IconArrowsLeftRight,
  "arrow.up.arrow.down": IconArrowsSort,
  "arrow.clockwise": IconRefresh,
  "arrow.clockwise.circle": IconRefresh,
  "arrow.counterclockwise": IconRotate,
  "arrow.down": IconArrowDown,
  "arrow.down.circle": IconArrowDownCircle,
  "arrow.right.circle": IconArrowRightCircle,
  "arrow.triangle.branch": IconGitBranch,
  "arrow.triangle.merge": IconGitMerge,
  "arrow.triangle.pull": IconGitPullRequest,
  "square.3.layers.3d": IconStack2,
  "arrow.turn.left.up": IconArrowBackUp,
  "arrow.up": IconArrowUp,
  "arrow.up.circle": IconArrowUpCircle,
  "arrow.up.left.and.arrow.down.right": IconArrowsDiagonal2,
  "arrow.down.right.and.arrow.up.left": IconArrowsMinimize,
  "arrow.up.right": IconArrowUpRight,
  "arrow.up.right.circle": IconArrowUpRightCircle,
  "arrow.uturn.backward": IconArrowBackUp,
  "arrow.uturn.forward": IconArrowForwardUp,
  archivebox: IconArchive,
  "archivebox.fill": IconArchive,
  "bell.badge": IconBellRinging,
  bolt: IconBolt,
  "bolt.fill": IconBolt,
  "bolt.circle": IconBolt,
  "bolt.horizontal.circle": IconBolt,
  "flashlight.on.fill": IconBolt,
  "flashlight.off.fill": IconBoltOff,
  book: IconBook,
  brain: IconBrain,
  briefcase: IconBriefcase,
  "bubble.left.and.text.bubble.right": IconMessages,
  "cable.connector": IconPlug,
  camera: IconCamera,
  car: IconCar,
  "character.cursor.ibeam": IconCursorText,
  // "Paste inline" in the attached text file's menu (AttachmentFileScreen).
  "text.insert": IconCursorText,
  "chart.bar.xaxis": IconChartBar,
  checkmark: IconCheck,
  "checkmark.circle": IconCircleCheck,
  "checkmark.circle.fill": IconCircleCheck,
  "checkmark.shield": IconShieldCheck,
  circle: IconCircle,
  "circle.fill": IconCircleFilled,
  "circle.dashed": IconCircleDashed,
  "circle.dotted": IconCircleDotted,
  "circle.lefthalf.filled": IconContrast,
  "circle.inset.filled": IconCircleDot,
  "circle.dashed.inset.filled": IconCircleDot,
  "calendar.badge.clock": IconCalendarClock,
  clock: IconClock,
  "clock.arrow.circlepath": IconHistory,
  timer: IconClock,
  cpu: IconCpu,
  "face.smiling": IconMoodPlus,
  film: IconMovie,
  tag: IconTag,
  ticket: IconTicket,
  cloud: IconCloud,
  cube: IconBox,
  "chevron.backward": IconChevronLeft,
  "chevron.down": IconChevronDown,
  "chevron.left": IconChevronLeft,
  "chevron.left.forwardslash.chevron.right": IconCode,
  "chevron.right": IconChevronRight,
  "chevron.up": IconChevronUp,
  desktopcomputer: IconDeviceDesktop,
  doc: IconFileText,
  "doc.on.clipboard": IconClipboard,
  "doc.on.doc": IconCopy,
  "doc.text": IconFileText,
  "document.on.document": IconCopy,
  "file.diff": IconFileDiff,
  ellipsis: IconDots,
  "envelope.badge": IconMail,
  "envelope.open": IconMailOpened,
  moon: IconMoon,
  "ellipsis.circle": IconDotsCircleHorizontal,
  "exclamationmark.triangle": IconAlertTriangle,
  "exclamationmark.circle": IconAlertCircle,
  "exclamationmark.circle.fill": IconAlertCircleFilled,
  eye: IconEye,
  "eye.slash": IconEyeOff,
  folder: IconFolder,
  "folder.badge.plus": IconFolderPlus,
  "folder.fill": IconFolder,
  gearshape: IconSettings,
  globe: IconWorld,
  cursorarrow: IconPointer,
  hammer: IconHammer,
  headphones: IconHeadphones,
  house: IconHome,
  hourglass: IconHourglass,
  "info.circle": IconInfoCircle,
  internaldrive: IconDatabase,
  iphone: IconDeviceMobile,
  keyboard: IconKeyboard,
  "keyboard.chevron.compact.down": IconKeyboardHide,
  laptopcomputer: IconDeviceLaptop,
  link: IconLink,
  "list.bullet": IconList,
  lock: IconLock,
  "lock.shield": IconShieldLock,
  "list.number": IconListNumbers,
  "line.3.horizontal": IconMenu2,
  "line.3.horizontal.decrease": IconFilter,
  "line.3.horizontal.decrease.circle": IconFilter,
  "line.3.horizontal.decrease.circle.fill": IconFilterFilled,
  macmini: IconServer,
  macstudio: IconDeviceDesktop,
  magnifyingglass: IconSearch,
  message: IconMessage,
  mic: IconMicrophone,
  waveform: IconChartBar,
  "minus.magnifyingglass": IconZoomOut,
  paintbrush: IconPalette,
  pencil: IconPencil,
  "person.crop.circle": IconUserCircle,
  "person.2": IconUsers,
  "person.fill.checkmark": IconUserCheck,
  "person.fill.xmark": IconUserX,
  "person.badge.clock": IconUserQuestion,
  "person.badge.plus": IconUserPlus,
  photo: IconPhoto,
  "photo.on.rectangle": IconLibraryPhoto,
  pin: IconPin,
  "pin.slash": IconPinnedOff,
  "pip.enter": IconPictureInPicture,
  "pip.exit": IconPictureInPictureOff,
  play: IconPlayerPlay,
  pause: IconPlayerPause,
  plus: IconPlus,
  "plus.magnifyingglass": IconZoomIn,
  power: IconPower,
  minus: IconMinus,
  "slash.circle": IconBan,
  smartphone: IconDeviceMobile,
  "qrcode.viewfinder": IconQrcode,
  "point.3.connected.trianglepath.dotted": IconNetwork,
  flowchart: IconSitemap,
  "point.topleft.down.curvedto.point.bottomright.up": IconGitMerge,
  "rectangle.and.arrow.up.right.and.arrow.down.left": IconArrowsMaximize,
  repeat: IconRepeat,
  safari: IconExternalLink,
  "server.rack": IconServer,
  stethoscope: IconStethoscope,
  "sidebar.left": IconLayoutSidebar,
  "sidebar.right": IconLayoutSidebarRight,
  "slider.horizontal.3": IconAdjustmentsHorizontal,
  "square.and.arrow.up": IconShare,
  "square.and.pencil": IconEdit,
  "square.on.square": IconCopy,
  "square.grid.2x2": IconLayoutGrid,
  "square.split.2x1": IconLayoutColumns,
  star: IconStar,
  "star.fill": IconStarFilled,
  "sun.max": IconSun,
  "stop.fill": IconPlayerStopFilled,
  tablecells: IconTable,
  target: IconTarget,
  // Persistence mode in the composer status banners.
  infinity: IconInfinity,
  terminal: IconTerminal2,
  // The thread header's terminal button while a terminal runs; Android marks it selected instead of filling the glyph.
  "terminal.fill": IconTerminal2,
  "text.alignleft": IconAlignLeft,
  "text.bubble": IconMessage,
  "questionmark.bubble": IconMessageCircleQuestion,
  "exclamationmark.shield": IconShieldQuestion,
  "bubble.left.and.bubble.right": IconMessage,
  "bubble.left": IconMessage,
  sparkles: IconSparkles,
  "plus.bubble": IconMessagePlus,
  "text.word.spacing": IconLetterSpacing,
  "textformat.size": IconTypography,
  "textformat.size.larger": IconTextIncrease,
  "textformat.size.smaller": IconTextDecrease,
  tray: IconInbox,
  "tray.fill": IconInbox,
  "tray.and.arrow.up": IconUpload,
  "questionmark.circle": IconHelpCircle,
  "questionmark.circle.fill": IconHelpCircleFilled,
  "rectangle.portrait.and.arrow.right": IconLogout,
  trash: IconTrash,
  wifi: IconWifi,
  "wifi.slash": IconWifiOff,
  wrench: IconTool,
  "wrench.and.screwdriver": IconTools,
  xmark: IconX,
  "xmark.circle.fill": IconCircleXFilled,
  "xmark.octagon.fill": IconAlertOctagonFilled,
} satisfies Partial<
  Record<
    SFSymbol | "git.pull-request.closed" | "git.pull-request.draft" | "git.commit" | "file.diff",
    Icon
  >
>;
const SF_ICON_LOOKUP: Partial<
  Record<
    SFSymbol | "git.pull-request.closed" | "git.pull-request.draft" | "git.commit" | "file.diff",
    Icon
  >
> = ANDROID_ICON_BY_SF_SYMBOL;

const ANDROID_ICON_BY_MATERIAL_NAME = {
  auto_awesome: IconSparkles,
  bolt: IconBolt,
  build: IconTool,
  chat: IconMessage,
  chat_bubble: IconMessage,
  check: IconCheck,
  close: IconX,
  construction: IconHammer,
  content_copy: IconCopy,
  desktop_windows: IconDeviceDesktop,
  edit: IconEdit,
  error: IconAlertCircle,
  folder: IconFolder,
  folder_open: IconFolderOpen,
  keyboard: IconKeyboard,
  keyboard_arrow_down: IconChevronDown,
  keyboard_arrow_up: IconChevronUp,
  keyboard_hide: IconKeyboardHide,
  lock: IconLock,
  more_vert: IconDotsVertical,
  merge: IconGitMerge,
  psychology: IconBrain,
  public: IconWorld,
  remove: IconMinus,
  smartphone: IconDeviceMobile,
  terminal: IconTerminal2,
  visibility: IconEye,
} satisfies Partial<Record<AndroidSymbol, Icon>>;

export type { SFSymbol } from "expo-symbols";
export type AppSymbolName =
  | keyof typeof ANDROID_ICON_BY_SF_SYMBOL
  | {
      ios: SFSymbol;
      android: keyof typeof ANDROID_ICON_BY_MATERIAL_NAME;
    };

export type AppSymbolViewProps = Omit<SymbolViewProps, "name"> & { name: AppSymbolName };

export function isAppSymbolName(name: string): name is Extract<AppSymbolName, string> {
  return Object.prototype.hasOwnProperty.call(ANDROID_ICON_BY_SF_SYMBOL, name);
}

function AppSymbolView(props: AppSymbolViewProps) {
  const materialName = typeof props.name === "string" ? undefined : props.name.android;
  const sfSymbol = typeof props.name === "string" ? props.name : props.name.ios;
  const AndroidIcon =
    (materialName ? ANDROID_ICON_BY_MATERIAL_NAME[materialName] : undefined) ??
    (sfSymbol ? SF_ICON_LOOKUP[sfSymbol] : undefined);

  if (!AndroidIcon) {
    return props.fallback ?? null;
  }

  const transformed = StyleSheet.flatten(props.style)?.transform !== undefined;
  const icon = (
    <AndroidIcon
      accessibilityLabel={props.accessibilityLabel}
      color={props.tintColor}
      size={props.size}
      strokeWidth={1.75}
      style={transformed ? undefined : props.style}
      testID={props.testID}
    />
  );
  return transformed ? <View style={props.style}>{icon}</View> : icon;
}

export const SymbolView = withUniwind(AppSymbolView);
