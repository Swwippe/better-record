import { useEffect, useState } from "react";

const NEW_YEAR = new Date(2027, 0, 1).getTime();
const two = (n: number) => String(n).padStart(2, "0");

/** How long until 2027, in the corner of the New Year theme. */
export function Countdown2027() {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => {
      setNow(Date.now());
    }, 1000);
    return () => {
      window.clearInterval(timer);
    };
  }, []);

  const left = Math.max(0, Math.floor((NEW_YEAR - now) / 1000));
  const parts = [
    [Math.floor(left / 86_400), "d"],
    [Math.floor(left / 3600) % 24, "h"],
    [Math.floor(left / 60) % 60, "m"],
    [left % 60, "s"],
  ] as const;

  return (
    <div className="countdown-2027" aria-hidden>
      <span className="countdown-year">{left === 0 ? "Happy New Year 2027 🎉" : "2027"}</span>
      {left > 0 &&
        parts.map(([value, unit]) => (
          <span key={unit} className="countdown-part">
            {two(value)}
            <small>{unit}</small>
          </span>
        ))}
    </div>
  );
}
