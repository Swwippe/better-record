document.documentElement.classList.add("js");
const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;

// Videos load and play only while they are on screen.
const inView = new IntersectionObserver(
  (entries) => {
    for (const { target, isIntersecting } of entries) {
      target.seen = isIntersecting;
      refresh(target);
    }
  },
  { threshold: 0.25 },
);

function refresh(film) {
  film.classList.toggle("paused", film.stopped);
  const button = film.querySelector(".hold");
  button.setAttribute("aria-label", film.stopped ? button.dataset.play : button.dataset.pause);
  for (const video of film.querySelectorAll("video")) {
    const wanted = !video.classList.contains("raw") || film.compared;
    if (film.seen && !film.stopped && wanted) video.play().catch(() => {});
    else video.pause();
  }
}

for (const film of document.querySelectorAll(".film")) {
  film.stopped = calm;
  for (const video of film.querySelectorAll("video")) video.controls = false;
  film.querySelector(".hold").addEventListener("click", () => {
    film.stopped = !film.stopped;
    refresh(film);
  });
  refresh(film);
  inView.observe(film);
}

// Before and after: the raw video is only downloaded when asked for.
const stage = document.querySelector(".wide.compare");
if (stage) compare();
function compare() {
const [done, raw] = stage.querySelectorAll("video");
const sides = document.querySelectorAll(".switch button");
function align() {
  if (Math.abs(raw.currentTime - done.currentTime) > 0.06) raw.currentTime = done.currentTime;
}
sides.forEach((button, index) =>
  button.addEventListener("click", async () => {
    const before = index === 0;
    sides.forEach((other) => other.setAttribute("aria-pressed", String(other === button)));
    if (before && !stage.compared) {
      stage.compared = true;
      raw.preload = "auto";
      raw.load();
      if (raw.readyState < 2) await new Promise((ready) => raw.addEventListener("loadeddata", ready, { once: true }));
      refresh(stage);
      done.addEventListener("timeupdate", align);
    }
    align();
    stage.classList.toggle("before", sides[0].getAttribute("aria-pressed") === "true");
  }),
);
}

// Name the visitor's system on the download buttons.
const system = /android|iphone|ipad/i.test(navigator.userAgent)
  ? ""
  : /windows/i.test(navigator.userAgent)
    ? "windows"
    : /macintosh/i.test(navigator.userAgent) && navigator.maxTouchPoints < 2
      ? "mac" // An iPad says it is a Mac, but has a touch screen.
      : /linux/i.test(navigator.userAgent)
        ? "linux"
        : "";
const mine = document.querySelector(`[data-system="${system || "none"}"] .yours`);
if (mine) mine.hidden = false;
if (system) for (const label of document.querySelectorAll("[data-windows]")) label.textContent = label.dataset[system];
