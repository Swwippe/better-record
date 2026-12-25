import { useEffect, useState } from "react";

import { call, commands, type SharingAccount } from "../../ipc";

/** The accounts videos can be sent to; none if the app was built without. */
export function useAccounts(onError: (e: unknown) => void) {
  const [accounts, setAccounts] = useState<readonly SharingAccount[]>([]);
  useEffect(() => {
    call(commands.sharingAccounts()).then(setAccounts).catch(() => undefined);
  }, []);
  const disconnect = (service: SharingAccount["service"]) => {
    call(commands.disconnectAccount(service))
      .then(() => {
        setAccounts((all) => all.map((a) => (a.service === service ? { ...a, connected: false } : a)));
      })
      .catch(onError);
  };
  return { accounts, disconnect };
}
