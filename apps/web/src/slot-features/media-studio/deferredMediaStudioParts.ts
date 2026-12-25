// The parts of MediaStudioOnDemand.tsx under their own names. The page fetches them once it is on screen (MediaStudioMode.tsx).
import type { ComponentProps } from "react";
import { DeferredLoadFailedNotice } from "../../DeferredLoadFailed.tsx";
import { deferredSurface } from "../../deferredSurface.ts";
import type * as Parts from "./MediaStudioOnDemand.tsx";

const load = () => import("./MediaStudioOnDemand.tsx");
const failed = DeferredLoadFailedNotice;

export const ModelOptions = deferredSurface<ComponentProps<typeof Parts.ModelOptions>>(() => load().then((m) => m.ModelOptions), { failed });
export const AddMenu = deferredSurface<ComponentProps<typeof Parts.AddMenu>>(() => load().then((m) => m.AddMenu), { failed });
export const FormatOptions = deferredSurface<ComponentProps<typeof Parts.FormatOptions>>(() => load().then((m) => m.FormatOptions), { failed });
export const OptionsSheet = deferredSurface<ComponentProps<typeof Parts.OptionsSheet>>(() => load().then((m) => m.OptionsSheet), { failed });
/** Only names what a switch already did: without its chunk the options themselves still show the new values. */
export const SwitchNotice = deferredSurface<ComponentProps<typeof Parts.SwitchNotice>>(() => load().then((m) => m.SwitchNotice), { failed: () => null });

export const MEDIA_STUDIO_PARTS = [ModelOptions, AddMenu, FormatOptions, OptionsSheet, SwitchNotice];
