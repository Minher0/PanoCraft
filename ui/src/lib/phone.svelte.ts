// What differs on a phone. `?phone` in a browser shows that interface too.

import { inTauri } from "./api";

export const phone = inTauri ? /android/i.test(navigator.userAgent) : new URLSearchParams(location.search).has("phone");

/** Narrow: controls below the picture take the whole width, in several rows. */
const query = matchMedia("(max-width: 699px)");
export const layout = $state({ narrow: query.matches });
query.addEventListener("change", () => (layout.narrow = query.matches));

/** Room taken by the system's bars and the camera. */
function onInsets(text: string) {
  const [top, right, bottom, left] = text.split(",").map(Number);
  const s = document.documentElement.style;
  for (const [k, v] of Object.entries({ top, right, bottom, left })) s.setProperty(`--safe-${k}`, `${v || 0}px`);
}
if (phone) {
  document.documentElement.classList.add("phone");
  const w = window as unknown as { Phone?: { insets(): string }; onInsets: typeof onInsets };
  w.onInsets = onInsets;
  if (w.Phone) onInsets(w.Phone.insets());
}
