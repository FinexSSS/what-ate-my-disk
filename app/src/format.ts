// Sizes and dates written the way people say them.

const UNITS = ["bytes", "KB", "MB", "GB", "TB"];

/** "42.1 GB", using 1024-based units so numbers match File Explorer. */
export function size(bytes: number): string {
  const neg = bytes < 0;
  let v = Math.abs(bytes);
  let i = 0;
  while (v >= 1024 && i < UNITS.length - 1) {
    v /= 1024;
    i++;
  }
  const text = i === 0 ? `${Math.round(v)} bytes` : `${v >= 100 ? v.toFixed(0) : v.toFixed(1)} ${UNITS[i]}`;
  return neg ? `−${text}` : text;
}

/** "+1.2 GB" or "−300 MB". */
export function signed(bytes: number): string {
  return bytes >= 0 ? `+${size(bytes)}` : size(bytes);
}

/** About how many phone photos (4 MB each) fit in this space. */
export function photos(bytes: number): string {
  const n = bytes / (4 * 1024 * 1024);
  if (n < 100) return "";
  const rounded = n >= 10000 ? Math.round(n / 1000) * 1000 : Math.round(n / 100) * 100;
  return `room for about ${rounded.toLocaleString()} photos`;
}

export function count(n: number, one: string, many?: string): string {
  return `${n.toLocaleString()} ${n === 1 ? one : many ?? one + "s"}`;
}

const dayFmt = new Intl.DateTimeFormat(undefined, { weekday: "short", day: "numeric", month: "short" });
const dateFmt = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "long", year: "numeric" });
const timeFmt = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });

function startOfDay(d: Date) {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

/** "today at 10:42", "yesterday at 9:10", "Mon 2 Dec". */
export function when(unix: number): string {
  const d = new Date(unix * 1000);
  const days = Math.round((startOfDay(new Date()) - startOfDay(d)) / 86400000);
  if (days === 0) return `today at ${timeFmt.format(d)}`;
  if (days === 1) return `yesterday at ${timeFmt.format(d)}`;
  return dayFmt.format(d);
}

export function shortDay(unix: number): string {
  return dayFmt.format(new Date(unix * 1000));
}

export function longDate(unix: number): string {
  return dateFmt.format(new Date(unix * 1000));
}

/** "3 months ago" style age for old files. */
export function age(unix: number): string {
  // Dates before 1990 are placeholders some apps write, not real dates.
  if (!unix || unix < 631152000) return "";
  const days = Math.floor((Date.now() / 1000 - unix) / 86400);
  if (days < 1) return "today";
  if (days < 30) return count(days, "day") + " ago";
  if (days < 365) return count(Math.floor(days / 30), "month") + " ago";
  return count(Math.floor(days / 365), "year") + " ago";
}

export const CATEGORY_COLORS: Record<string, string> = {
  windows: "#5b6fd8",
  old_windows: "#8b5cf6",
  apps: "#0f766e",
  games: "#a855f7",
  app_data: "#d97706",
  downloads: "#2f9e44",
  pictures: "#db2777",
  videos: "#ea580c",
  music: "#0891b2",
  documents: "#64748b",
  cloud: "#3b82f6",
  recycle: "#9ca3af",
  other: "#94a3b8",
};
