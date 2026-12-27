import { useEffect, useState } from "react";

import logo from "../assets/logo.png";

/** The name filling from left to right as the app opens. A click skips it. */
export function Splash() {
  const [shown, setShown] = useState(() => !window.matchMedia("(prefers-reduced-motion: reduce)").matches);

  // The fill, a moment to see it, and the fade: see `.splash` in the styles.
  useEffect(() => {
    const timer = window.setTimeout(() => {
      setShown(false);
    }, 2300);
    return () => {
      window.clearTimeout(timer);
    };
  }, []);

  if (!shown) return null;
  return (
    <div
      aria-hidden
      className="splash"
      onPointerDown={() => {
        setShown(false);
      }}
    >
      <img className="splash-logo" src={logo} alt="" />
      <span className="splash-name">Better Record</span>
    </div>
  );
}
