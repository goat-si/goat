// The sidebar's code for external jobs is a chunk of its own, so the first screen does without it and a person whose computer
// serves no jobs never loads it. jobsStore.ts shows no job before the chunk is here, so whoever has a job also has its code.
import type { createJobCards } from "./jobCards.ts";

type JobsCode = typeof import("./sidebarJobs.ts");
let code: JobsCode | null = null;
let loading: Promise<JobsCode> | null = null;

/** The chunk once it is here. */
export const jobsCode = (): JobsCode | null => code;

/** A load that failed is tried again by the next call. */
export function loadJobsCode(): Promise<JobsCode> {
  loading ??= import("./sidebarJobs.ts").then((loaded) => (code = loaded), (error: unknown) => { loading = null; throw error; });
  return loading;
}

/** createJobCards for one mounted list: until the code is here there is no job, and the cards stay as they are. */
export function createJobPlacer(): ReturnType<typeof createJobCards> {
  let place: ReturnType<typeof createJobCards> | null = null;
  return (cards, jobs, view) => {
    place ??= code?.createJobCards() ?? null;
    return place ? place(cards, jobs, view) : cards;
  };
}
