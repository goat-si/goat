// Barrel exports for GOAT 2 Computer Use UI components, hooks, and copy (read from the GOAT 2 web catalog).
export {
  getCuaCopy,
  resolveCuaLocale,
  useCuaCopy,
  type ComputerUseApprovalCategory,
  type ComputerUseReceiptDecision,
  type ComputerUseSessionStatus,
  type CuaCopyCatalog,
  type CuaLocale,
} from "./cuaCopy.ts";
export {
  ComputerUseStatusPill,
  type ComputerUseStatusPillProps,
} from "./ComputerUseStatusPill.tsx";
export {
  CUA_EMERGENCY_STOP_EVENT,
  ComputerUseEscStopHistoryLine,
  ComputerUseEscStopNotice,
  useEscEmergencyStop,
  type ComputerUseEscStopHistoryLineProps,
  type ComputerUseEscStopNoticeProps,
  type EmergencyStopSource,
  type UseEscEmergencyStopOptions,
} from "./ComputerUseEscStopNotice.tsx";
export {
  ComputerUseApprovalDock,
  ComputerUseApprovalReceipt,
  ComputerUsePermissionDock,
  ComputerUseResumeDock,
  type ComputerUseApprovalDecision,
  type ComputerUseApprovalDockProps,
  type ComputerUseApprovalReceiptProps,
  type ComputerUseApprovalRequestView,
  type ComputerUsePermissionDockProps,
  type ComputerUsePermissionRequestView,
  type ComputerUseResumeDockProps,
  type ComputerUseResumeRequestView,
} from "./ComputerUseApprovalDock.tsx";
export {
  ThreadComputerUseStrip,
  deriveThreadComputerUseStatus,
  hasActiveComputerUseStrip,
  type ThreadComputerUseDockState,
  type ThreadComputerUseStripProps,
} from "./ThreadComputerUseStrip.tsx";
