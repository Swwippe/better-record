import { motion } from "motion/react";
import type { ReactNode } from "react";

import dusk from "../../assets/wallpapers/dusk.jpg";
import { appear, cn, Icon, Logo, spring, type IconName } from "../../ui";

/** The little films of the tour. Decorative: the text beside them says it all. */

const forever = { duration: 6, repeat: Infinity, ease: "easeInOut" } as const;

function Wallpaper() {
  return <img src={dusk} alt="" draggable={false} className="absolute inset-0 size-full object-cover" />;
}

/** A window with some content, in percent of the scene. */
function MockWindow({ className, children }: { className?: string; children?: ReactNode }) {
  return (
    <div className={cn("absolute overflow-hidden rounded-lg bg-fg shadow-card", className)}>
      <div className="flex h-[9%] items-center gap-1 px-2">
        {[0, 1, 2].map((i) => (
          <span key={i} className="size-1.5 rounded-full bg-fg-subtle/40" />
        ))}
      </div>
      <div className="absolute top-[18%] left-[7%] h-[8%] w-[32%] rounded-full bg-fg-subtle/50" />
      <div className="absolute top-[31%] left-[7%] h-[5%] w-[48%] rounded-full bg-fg-subtle/25" />
      <div className="absolute inset-x-[7%] bottom-[9%] flex h-[42%] items-end gap-[3%]">
        {[45, 70, 38, 88, 60, 96].map((h, i) => (
          <span key={i} style={{ height: `${h.toString()}%` }} className="flex-1 rounded-sm bg-accent/25" />
        ))}
      </div>
      {children}
    </div>
  );
}

export function WelcomeScene() {
  return (
    <>
      <Wallpaper />
      <div className="absolute inset-0 flex items-center justify-center">
        <motion.div initial={{ scale: 0.6, rotate: -45 }} animate={{ scale: 1, rotate: 0 }} transition={{ ...spring, stiffness: 180, damping: 16 }}>
          <Logo size={128} />
        </motion.div>
      </div>
    </>
  );
}

function Pick({ icon, chosen, delay }: { icon: IconName; chosen: boolean; delay: number }) {
  return (
    <motion.span
      initial={{ opacity: 0, y: 18 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ ...appear, delay }}
      className={cn(
        "flex items-center justify-center rounded-xl",
        chosen ? "bg-accent text-fg" : "bg-raised text-fg-muted",
      )}
    >
      <Icon name={icon} size={chosen ? 56 : 48} />
    </motion.span>
  );
}

export function ChooseScene() {
  return (
    <div className="absolute inset-0 grid grid-rows-[1.7fr_1fr] gap-4 p-[9%]">
      <div className="grid grid-cols-2 gap-4">
        <Pick icon="display" chosen delay={0.05} />
        <Pick icon="window" chosen={false} delay={0.12} />
      </div>
      <div className="grid grid-cols-3 gap-4">
        {(["microphone", "sound", "webcam"] as const).map((icon, i) => (
          <motion.span
            key={icon}
            initial={{ opacity: 0, y: 18 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ ...appear, delay: 0.2 + i * 0.07 }}
            className="flex items-center justify-center rounded-xl bg-raised text-fg"
          >
            <Icon name={icon} size={32} />
          </motion.span>
        ))}
      </div>
    </div>
  );
}

export function RecordScene() {
  return (
    <>
      <Wallpaper />
      <MockWindow className="inset-x-[16%] top-[24%] bottom-[10%]" />
      <motion.div
        initial={{ y: -60 }}
        animate={{ y: 0 }}
        transition={{ ...spring, delay: 0.35 }}
        className="absolute inset-x-0 top-[5%] mx-auto flex h-12 w-56 items-center gap-2 rounded-full bg-panel pr-1.5 pl-4"
      >
        <motion.span
          animate={{ opacity: [1, 0.35, 1] }}
          transition={{ duration: 1.6, repeat: Infinity }}
          className="size-2.5 rounded-full bg-record"
        />
        <span className="flex-1 text-left text-base font-bold text-fg tabular">0:12</span>
        <span className="flex size-9 items-center justify-center rounded-full bg-active">
          <Icon name="pause" size={17} />
        </span>
        <span className="flex size-9 items-center justify-center rounded-full bg-record">
          <Icon name="stop" size={17} />
        </span>
      </motion.div>
    </>
  );
}

/** The pointer goes to a button and clicks: the picture zooms on it, then comes back. */
export function EditScene() {
  const times = [0, 0.25, 0.4, 0.7, 0.85, 1];
  return (
    <>
      <Wallpaper />
      <motion.div
        className="absolute inset-0"
        style={{ transformOrigin: "76% 30%" }}
        animate={{ scale: [1, 1, 1.75, 1.75, 1, 1] }}
        transition={{ ...forever, times }}
      >
        <MockWindow className="inset-x-[14%] top-[12%] bottom-[12%]">
          <motion.span
            className="absolute top-[17%] right-[7%] h-[13%] w-[20%] rounded-md bg-accent"
            animate={{ scale: [1, 1, 0.9, 1, 1] }}
            transition={{ ...forever, times: [0, 0.24, 0.27, 0.32, 1] }}
          />
        </MockWindow>
        <motion.span
          className="absolute text-bg"
          initial={{ left: "36%", top: "72%" }}
          animate={{ left: ["36%", "76%", "76%", "36%"], top: ["72%", "29%", "29%", "72%"] }}
          transition={{ ...forever, times: [0, 0.23, 0.72, 1] }}
        >
          <Icon name="click" size={30} />
        </motion.span>
      </motion.div>
    </>
  );
}

export function ShareScene() {
  return (
    <div className="absolute inset-0 flex items-center justify-center gap-[7%]">
      {[
        { shape: "h-[44%] aspect-video", delay: 0.05 },
        { shape: "h-[70%] aspect-[9/16]", delay: 0.15 },
      ].map(({ shape, delay }) => (
        <motion.div
          key={shape}
          initial={{ opacity: 0, scale: 0.85 }}
          animate={{ opacity: 1, scale: 1 }}
          transition={{ ...spring, delay }}
          className={cn("relative overflow-hidden rounded-xl", shape)}
        >
          <Wallpaper />
          <span className="absolute inset-0 flex items-center justify-center text-fg">
            <Icon name="play" size={36} />
          </span>
        </motion.div>
      ))}
      <motion.span
        initial={{ opacity: 0, scale: 0.4 }}
        animate={{ opacity: 1, scale: 1 }}
        transition={{ ...spring, delay: 0.4 }}
        className="flex size-20 items-center justify-center rounded-full bg-accent text-fg"
      >
        <Icon name="link" size={38} />
      </motion.span>
    </div>
  );
}
