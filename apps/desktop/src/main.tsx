import { StrictMode, type ReactNode } from "react";
import { createRoot } from "react-dom/client";

import "@fontsource-variable/dm-sans/index.css";

import { loadLanguage } from "./i18n";
import "./styles.css";

const root = document.getElementById("root");
if (!root) throw new Error("index.html has no #root element");

// The windows over the screen before and during a recording: see
// `countdown.rs` and `pill.rs`.
const countdown = /^#countdown=(\d+)-(\d+)$/.exec(window.location.hash);
const pill = window.location.hash === "#pill";
const toast = window.location.hash === "#toast";
if (countdown || pill) document.body.style.background = "transparent";

// The pages read their texts when they are loaded.
async function page(): Promise<ReactNode> {
  await loadLanguage();
  if (countdown) {
    const { CountdownPage } = await import("./features/recording/CountdownPage");
    return <CountdownPage endsAt={Number(countdown[1])} seconds={Number(countdown[2])} />;
  }
  if (pill) {
    const { PillPage } = await import("./features/recording/PillPage");
    return <PillPage />;
  }
  if (toast) {
    const { ToastPage } = await import("./features/recording/ToastPage");
    return <ToastPage name={(window as { clipName?: string }).clipName ?? ""} />;
  }
  const { App } = await import("./App");
  return <App />;
}

void page().then((shown) => {
  createRoot(root).render(<StrictMode>{shown}</StrictMode>);
});
