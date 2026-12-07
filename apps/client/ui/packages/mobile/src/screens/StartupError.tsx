import { StartupErrorScreen } from "@shiro/ui-shared/features/startup/startup-error-screen"

/** Android has no native folder picker for repairing the library root. */
export function MobileStartupErrorScreen() {
  return <StartupErrorScreen allowPickLibraryDir={false} />
}
