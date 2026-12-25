import { AnimatePresence, motion } from "motion/react";
import { createPortal } from "react-dom";

import { Button } from "./Button";
import { spring } from "./motion";
import { t } from "../i18n";

type Props = {
  open: boolean;
  title: string;
  detail: string;
  confirm: string;
  onConfirm: () => void;
  onCancel: () => void;
};

/** A question over the dimmed page. Escape or a click outside cancels. */
export function ConfirmDialog({ open, title, detail, confirm, onConfirm, onCancel }: Props) {
  return createPortal(
    <AnimatePresence>
      {open && (
        <motion.div
          className="fixed inset-0 z-50 flex items-center justify-center bg-bg/60 backdrop-blur-sm"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0, transition: { duration: 0.15 } }}
          onPointerDown={(e) => {
            if (e.target === e.currentTarget) onCancel();
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") onCancel();
          }}
        >
          <motion.div
            role="alertdialog"
            aria-modal="true"
            aria-label={title}
            initial={{ scale: 0.9, y: 12 }}
            animate={{ scale: 1, y: 0 }}
            exit={{ scale: 0.95 }}
            transition={spring}
            className="flex w-88 flex-col gap-6 rounded-card bg-raised p-6 text-center shadow-card ring-1 ring-fg/10"
          >
            <div className="flex flex-col gap-1.5">
              <h2 className="text-lead font-bold text-fg">{title}</h2>
              <p className="text-sm text-fg-muted">{detail}</p>
            </div>
            <div className="grid grid-cols-2 gap-2.5">
              <Button autoFocus className="bg-active" onClick={onCancel}>
                {t("Cancel")}
              </Button>
              <Button variant="record" onClick={onConfirm}>
                {confirm}
              </Button>
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  );
}
