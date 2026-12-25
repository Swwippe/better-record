import { memo } from "react";

import type { BlurBlock } from "../../ipc";
import { lanes, moveBlur, resizeBlur } from "../../lib/blurs";
import { BlockTrack, type TrackFrame } from "./BlockTrack";
import { t } from "../../i18n";

type Props = TrackFrame & { blurs: readonly BlurBlock[]; onChange: (blurs: BlurBlock[]) => void };

/** More areas at once than this share the last row. */
const ROWS = 3;

const describe = () => ({ name: t("Blur"), icon: "blur", text: t("Blur") }) as const;

/** The blurred areas; those at the same time are on separate rows. */
export const BlurTrack = memo(function BlurTrack({ blurs, ...rest }: Props) {
  return (
    <BlockTrack
      {...rest}
      blocks={blurs}
      describe={describe}
      move={moveBlur}
      resize={resizeBlur}
      empty={{ icon: "blur", text: t("No blurred areas") }}
      rows={lanes(blurs, ROWS)}
      rowHeight={28}
      className="mt-2"
    />
  );
});
