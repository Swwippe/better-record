// The mouse wheel moves the page in one glide instead of in steps. Touch
// screens, touchpads, the keyboard and the scroll bar keep their own way.
const calm = matchMedia("(prefers-reduced-motion: reduce)");
let target = 0;
let position = 0;
let last = 0;
let moving = false;

function step(now) {
  if (!moving) return;
  // Something else moved the page (a link, a key, the scroll bar): let it.
  if (Math.abs(scrollY - position) > 2) {
    moving = false;
    return;
  }
  const passed = Math.min(now - last, 50);
  last = now;
  position += (target - position) * (1 - Math.exp(-passed / 95));
  if (Math.abs(target - position) < 0.5) {
    position = target;
    moving = false;
  }
  scrollTo({ top: position, behavior: "instant" });
  position = moving ? position : scrollY;
  if (moving) requestAnimationFrame(step);
}

addEventListener(
  "wheel",
  (event) => {
    // A wheel moves by large whole steps; a touchpad already glides.
    const wheel = event.deltaMode !== 0 || (Math.abs(event.deltaY) >= 60 && Number.isInteger(event.wheelDeltaY / 120));
    if (!wheel || calm.matches || event.ctrlKey || event.shiftKey || event.defaultPrevented) {
      moving = false;
      return;
    }
    event.preventDefault();
    const size = event.deltaMode === 1 ? 34 : event.deltaMode === 2 ? innerHeight : 1;
    const end = document.documentElement.scrollHeight - innerHeight;
    if (!moving) target = position = scrollY;
    target = Math.max(0, Math.min(end, target + event.deltaY * size));
    if (!moving) {
      moving = true;
      last = performance.now();
      requestAnimationFrame(step);
    }
  },
  { passive: false },
);
