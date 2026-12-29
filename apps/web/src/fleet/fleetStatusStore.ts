import { resolveHostHttpConfig, type FleetHostHttpConfig } from "./fleetControlClient.ts";

export interface HostHttpTarget {
  readonly config: FleetHostHttpConfig;
  readonly fetchImpl: typeof fetch;
}

/** Resolve the endpoint on each request. An explicit null config disables the host. */
export function createHostHttpSource(target?: () => HostHttpTarget | null) {
  let config: FleetHostHttpConfig | null | undefined;
  let fetchImpl: typeof fetch | undefined;
  return {
    activeConfig: () => target?.()?.config ?? (config === undefined ? resolveHostHttpConfig() : config),
    activeFetch: () => target?.()?.fetchImpl ?? fetchImpl ?? globalThis.fetch,
    hasConfigOverride: () => config !== undefined,
    resetHttpForTests(options?: { readonly config?: FleetHostHttpConfig | null; readonly fetchImpl?: typeof fetch }) {
      config = options?.config;
      fetchImpl = options?.fetchImpl;
    },
  };
}

export interface FleetStatusSnapshot<Data> {
  readonly phase: "idle" | "loading" | "ready" | "error";
  readonly data: Data | null;
  readonly error: string | null;
  readonly saving: boolean;
  readonly fakeMode: boolean;
}

type Request<Result> = (config: FleetHostHttpConfig, fetchImpl: typeof fetch) => Promise<Result>;

export function createFleetStatusStore<Data, Variant extends string>(
  load: Request<Data>,
  readError: string,
  buildFake: (variant: Variant) => Data,
  defaultVariant: Variant,
) {
  const initial: FleetStatusSnapshot<Data> = { phase: "idle", data: null, error: null, saving: false, fakeMode: false };
  let state = initial;
  let hydratedBase: string | null = null;
  let target: HostHttpTarget | null = null;
  let generation = 0;
  const listeners = new Set<() => void>();
  const { activeConfig, activeFetch, resetHttpForTests } = createHostHttpSource(() => target);

  function emit(next: FleetStatusSnapshot<Data>) {
    state = next;
    for (const listener of listeners) listener();
  }

  function setTarget(next: HostHttpTarget | null) {
    if ((next?.config.baseUrl ?? null) === (target?.config.baseUrl ?? null)) return;
    target = next;
    generation++;
    hydratedBase = null;
    emit(initial);
    if (listeners.size > 0) void refresh();
  }

  async function refresh(): Promise<Data | null> {
    if (state.fakeMode) return state.data;
    const config = activeConfig();
    if (!config) return null;
    const gen = generation;
    const fetchImpl = activeFetch();
    hydratedBase = config.baseUrl;
    emit({ ...state, phase: state.data ? state.phase : "loading", error: null });
    try {
      const data = await load(config, fetchImpl);
      if (gen !== generation) return null;
      emit({ ...state, phase: "ready", data, error: null });
      return data;
    } catch (err) {
      if (gen !== generation) return null;
      emit({ ...state, phase: "error", error: err instanceof Error ? err.message : readError });
      return null;
    }
  }

  async function save<Result>(
    request: Request<Result>,
    changes: (result: Result, current: Data | null) => Partial<FleetStatusSnapshot<Data>>,
    saveError: string,
    offlineError?: string,
  ): Promise<Result | null> {
    const config = activeConfig();
    if (!config) {
      if (offlineError) throw new Error(offlineError);
      return null;
    }
    const gen = generation;
    const fetchImpl = activeFetch();
    emit({ ...state, saving: true, error: null });
    try {
      const result = await request(config, fetchImpl);
      // Never publish or return a previous machine's result, including a newly minted token.
      if (gen !== generation) return null;
      emit({ ...state, ...changes(result, state.data), saving: false });
      return result;
    } catch (err) {
      if (gen !== generation) return null;
      emit({ ...state, saving: false, error: err instanceof Error ? err.message : saveError });
      throw err;
    }
  }

  function configureFakeMode(enabled: boolean, variant: Variant = defaultVariant) {
    if (!enabled) {
      if (state.fakeMode) {
        hydratedBase = null;
        emit(initial);
      }
      return;
    }
    if (state.fakeMode && hydratedBase === `fake:${variant}`) return;
    hydratedBase = `fake:${variant}`;
    emit({ ...initial, phase: "ready", data: buildFake(variant), fakeMode: true });
  }

  return {
    setTarget, refresh, save, configureFakeMode, emit,
    targetGeneration: () => generation,
    getSnapshot: () => state,
    subscribe(listener: () => void) {
      listeners.add(listener);
      if (!state.fakeMode) {
        const config = activeConfig();
        if (config && hydratedBase !== config.baseUrl) void refresh();
      }
      return () => { listeners.delete(listener); };
    },
    resetForTests(opts?: {
      readonly snapshot?: FleetStatusSnapshot<Data>;
      readonly config?: FleetHostHttpConfig | null;
      readonly fetchImpl?: typeof fetch;
    }) {
      hydratedBase = null;
      resetHttpForTests(opts);
      emit(opts?.snapshot ?? initial);
    },
  };
}
