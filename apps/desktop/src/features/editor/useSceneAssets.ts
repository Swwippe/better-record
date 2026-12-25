import { useEffect, useState } from "react";

import { call, commands, describe, type SceneAssets } from "../../ipc";

// The same for the life of the app: asked for once.
let loaded: SceneAssets | null = null;

/** The wallpapers and cursors to choose from; `null` until they are there. */
export function useSceneAssets(onError: (message: string) => void): SceneAssets | null {
  const [assets, setAssets] = useState(loaded);
  useEffect(() => {
    if (loaded) return;
    let cancelled = false;
    call(commands.sceneAssets())
      .then((a) => {
        loaded = a;
        if (!cancelled) setAssets(a);
      })
      .catch((e: unknown) => {
        if (!cancelled) onError(describe(e));
      });
    return () => {
      cancelled = true;
    };
  }, [onError]);
  return assets;
}
