
export type PersistenceChoice = {
  readonly enabled: boolean;
  readonly disabled: boolean;
  readonly supported: boolean;
  readonly toggle: () => void;
};

export function PersistenceIcon({ paused = false }: { paused?: boolean }) {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      {paused ? <path d="M9 5v14M15 5v14" /> :
        <path d="M12 12C9 8 8 7 6 7a5 5 0 0 0 0 10C10 17 14 7 18 7a5 5 0 0 1 0 10c-2 0-3-1-6-5Z" />}
    </svg>
  );
}

