import { useAtomValue } from "@effect/atom-react";
import { DiskUsageSection } from "../../components/settings/DiskUsageSettings";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { diskPressureAtom } from "./diskUsage";

/** Wait for a real host reading before showing the v1 section. */
export function V1DiskUsageSection() {
  const pressure = useAtomValue(diskPressureAtom(GOAT2_ENVIRONMENT_ID));
  if (pressure._tag !== "Success" || pressure.value === null) return null;
  return <DiskUsageSection />;
}
