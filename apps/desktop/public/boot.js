// The opening screen. It is part of the first page, so it shows before the app
// has loaded, and it is already in the saved theme's colour.
(() => {
  const screen = document.getElementById("boot");
  // Only the main window has one: not the pill, the countdown or the pop-up.
  if (location.hash || location.search) {
    screen.remove();
    return;
  }
  let theme = null;
  try {
    theme = localStorage.getItem("theme");
  } catch {
    // Nothing saved can be read: the red theme.
  }
  // The limited New Year theme is gone from 2 January 2027.
  if (theme === "newyear" && new Date() >= new Date(2027, 0, 2)) theme = null;
  document.documentElement.setAttribute("data-theme", theme || "red");
  screen.addEventListener("pointerdown", () => screen.remove());
  // Gone once the name has filled and the app is there behind it.
  const leave = () => {
    if (!document.getElementById("root").firstChild) {
      setTimeout(leave, 100);
      return;
    }
    screen.classList.add("leaving");
    setTimeout(() => screen.remove(), 400);
  };
  setTimeout(leave, 1900);
})();
