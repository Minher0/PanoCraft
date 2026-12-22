// Entrances and exits (Svelte transitions). The spring is the easing: an exit
// asked in the middle of an entrance starts from what is on screen.

const reduced = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

/** Damped spring sampled on its settling time (same curves as in app.css). */
function spring(zeta: number, stiffness: number, seconds: number) {
  const w = Math.sqrt(stiffness);
  const wd = w * Math.sqrt(Math.max(0, 1 - zeta * zeta));
  return (p: number) => {
    if (p >= 1) return 1;
    const t = p * seconds;
    if (zeta >= 1) return 1 - Math.exp(-w * t) * (1 + w * t);
    return 1 - Math.exp(-zeta * w * t) * (Math.cos(wd * t) + ((zeta * w) / wd) * Math.sin(wd * t));
  };
}
const fastSpatial = spring(0.6, 800, 0.36);
const defaultSpatial = spring(0.8, 380, 0.43);
const fastEffects = spring(1, 3800, 0.15);

type Direction = { direction: "in" | "out" | "both" };
const opacity = (t: number) => `opacity:${Math.min(1, Math.max(0, t * 1.02))};`;

function make(easingIn: (p: number) => number, ms: number, move: (t: number) => string) {
  return (_: Element, _p: unknown, { direction }: Direction) => {
    if (reduced()) return { duration: 120, css: opacity };
    const out = direction === "out";
    return { duration: out ? 150 : ms, easing: out ? fastEffects : easingIn, css: (t: number) => opacity(t) + move(t) };
  };
}

/** Popovers and dialogs: from their trigger (`transform-origin` in the CSS). */
export const pop = make(fastSpatial, 360, (t) => `transform:scale(${0.95 + 0.05 * t})`);
/** Notices arriving from the edge they are attached to. */
export const drop = make(defaultSpatial, 430, (t) => `transform:translateY(${(t - 1) * 16}px)`);
export const fade = make(fastEffects, 150, () => "");
