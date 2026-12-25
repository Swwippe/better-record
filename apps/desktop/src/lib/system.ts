/** The system the app runs on, as its web view says it. */
const agent = navigator.userAgent;

export const isWindows = agent.includes("Windows");
export const isMac = agent.includes("Macintosh");
