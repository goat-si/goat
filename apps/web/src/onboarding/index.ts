// Public barrel for GOAT 2 first-run onboarding (J1–J5) and menu-bar residency UI.
export {
  OnboardingHomeChoice,
  type OnboardingHomeChoiceProps,
} from "./OnboardingHomeChoice.tsx";
export {
  OnboardingJoinPeer,
  type DiscoveredPeer,
  type DiscoveredPeerSource,
  type OnboardingJoinPeerProps,
} from "./OnboardingJoinPeer.tsx";
export {
  OnboardingSasVerify,
  type OnboardingSasVerifyProps,
} from "./OnboardingSasVerify.tsx";
export {
  HomeAdmissionCard,
  type HomeAdmissionCardProps,
  type HomeAdmissionRequest,
} from "./HomeAdmissionCard.tsx";
export {
  HomeOfflineDockPrompt,
  type HomeOfflineDockPromptProps,
} from "./HomeOfflineDockPrompt.tsx";
export {
  ActiveRunQuitDialog,
  FirstCloseResidencyNotice,
  type ActiveRunQuitDialogProps,
  type FirstCloseResidencyNoticeProps,
} from "./MenuBarResidencyPrompts.tsx";
export {
  OnboardingFlow,
  type OnboardingFlowProps,
  type OnboardingFlowStep,
  type OnboardingSasChallenge,
} from "./OnboardingFlow.tsx";
export { formatSasCode } from "./onboardingStyles.ts";
export {
  DEFAULT_RESIDENCY_PREFERENCES,
  FIRST_CLOSE_NOTICE_DISMISSED_KEY,
  MENU_BAR_RESIDENCY_STORAGE_KEY,
  readFirstCloseNoticeDismissed,
  readMenuBarResidencyEnabled,
  readResidencyPreferences,
  resetResidencyPreferences,
  subscribeResidencyPreferences,
  useMenuBarResidencyEnabled,
  useResidencyPreferences,
  writeFirstCloseNoticeDismissed,
  writeMenuBarResidencyEnabled,
  type ResidencyPreferences,
} from "./residencyStore.ts";
