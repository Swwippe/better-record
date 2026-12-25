import { useCallback, useEffect, useState } from "react";

import { call, commands, describe, type Library } from "../../ipc";

export type LibraryState = {
  library: Library | null;
  loading: boolean;
  error: string | null;
  refresh: () => void;
};

/** The recordings folder's bundles, listed on mount and on demand. */
export function useLibrary(): LibraryState {
  const [library, setLibrary] = useState<Library | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(() => {
    call(commands.listProjects())
      .then((l) => {
        setLibrary(l);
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

  return { library, loading, error, refresh };
}
