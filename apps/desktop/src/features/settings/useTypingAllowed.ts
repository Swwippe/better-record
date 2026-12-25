import { useEffect, useState } from "react";

import { commands } from "../../ipc";

/** Whether zooms can follow the typing; `null` where nobody has to allow it. */
export function useTypingAllowed(): boolean | null {
  const [allowed, setAllowed] = useState<boolean | null>(null);
  useEffect(() => {
    const read = () => {
      void commands.typingAllowed().then(setAllowed);
    };
    read();
    // The user comes back from the settings of the system.
    window.addEventListener("focus", read);
    return () => {
      window.removeEventListener("focus", read);
    };
  }, []);
  return allowed;
}
