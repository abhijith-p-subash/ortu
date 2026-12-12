export const DEFAULT_ACCENT = "#ff8a3d";

export const ACCENT_PRESETS = [
  { label: "Orange", value: DEFAULT_ACCENT },
  { label: "Red", value: "#f87171" },
  { label: "Pink", value: "#f472b6" },
  { label: "Purple", value: "#a78bfa" },
  { label: "Blue", value: "#60a5fa" },
  { label: "Teal", value: "#2dd4bf" },
  { label: "Green", value: "#4ade80" },
];

const KEY = "ortu-accent";
const HEX = /^#[0-9a-f]{6}$/i;

export function getStoredAccent(): string {
  const v = typeof localStorage === "undefined" ? null : localStorage.getItem(KEY);
  return v && HEX.test(v) ? v.toLowerCase() : DEFAULT_ACCENT;
}

/** Black or white, whichever reads better on the given color (WCAG contrast). */
export function readableOn(rgb: number[]): "0 0 0" | "255 255 255" {
  const [r, g, b] = rgb.map((c) => {
    const s = c / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  const luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  // Contrast against black beats contrast against white above this point.
  return luminance > 0.179 ? "0 0 0" : "255 255 255";
}

export function applyAccent(hex: string = getStoredAccent()): void {
  if (typeof document === "undefined") return;
  const rgb = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
  const style = document.documentElement.style;
  style.setProperty("--accent-rgb", rgb.join(" "));
  style.setProperty("--accent-fg", readableOn(rgb));
  // The default look pairs orange with sage; a chosen accent replaces both.
  if (hex === DEFAULT_ACCENT) style.removeProperty("--highlight-rgb");
  else style.setProperty("--highlight-rgb", rgb.join(" "));
}

export function setAccent(hex: string): void {
  if (!HEX.test(hex)) return;
  if (typeof localStorage !== "undefined") localStorage.setItem(KEY, hex.toLowerCase());
  applyAccent(hex);
}
