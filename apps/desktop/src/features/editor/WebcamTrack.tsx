import { memo } from "react";

import type { WebcamBlock } from "../../ipc";
import { moveLayout, places, resizeLayout } from "../../lib/webcam";
import { BlockTrack, type TrackFrame } from "./BlockTrack";
import { t } from "../../i18n";

type Props = TrackFrame & { layouts: readonly WebcamBlock[]; onChange: (layouts: WebcamBlock[]) => void };

const describe = (b: WebcamBlock) => {
  const { label, icon } = places[b.layout];
  return { name: `${t("Webcam")}: ${label}`, icon, text: label };
};

/** When the webcam is elsewhere than in its corner. */
export const WebcamTrack = memo(function WebcamTrack({ layouts, ...rest }: Props) {
  return (
    <BlockTrack
      {...rest}
      blocks={layouts}
      describe={describe}
      move={moveLayout}
      resize={resizeLayout}
      empty={{ icon: "webcam", text: t("The webcam stays in its corner") }}
      rowHeight={28}
      className="mt-2"
    />
  );
});
