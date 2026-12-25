import { useCallback, useEffect, useState } from "react";

import { call, commands, describe, type Sources } from "../../ipc";

export type SourcesState = {
  sources: Sources | null;
  loading: boolean;
  error: string | null;
  refresh: () => void;
};

/** Displays and windows, listed on mount and on demand. */
export function useSources(): SourcesState {
  const [sources, setSources] = useState<Sources | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  // State is only set once the list arrives (never synchronously in an effect).
  const load = useCallback(() => {
    call(commands.listSources())
      .then((s) => {
        setSources(s);
        setError(null);
      })
      .catch((e: unknown) => {
        setError(describe(e));
      })
      .finally(() => {
        setLoading(false);
      });
  }, []);

  const refresh = useCallback(() => {
    setLoading(true);
    load();
  }, [load]);

  useEffect(() => {
    load();
  }, [load]);
  return { sources, loading, error, refresh };
}
