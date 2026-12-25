/** Shared motion: one spring for things that move, one ease for things that appear. */
export const spring = { type: "spring", stiffness: 420, damping: 34, mass: 0.9 } as const;
export const appear = { duration: 0.55, ease: [0.22, 1, 0.36, 1] } as const;
