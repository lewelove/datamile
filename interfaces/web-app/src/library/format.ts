function twoDigits(value: number): string {
  return String(value).padStart(2, "0");
}

function clockText(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return `${minutes}:${twoDigits(rest)}`;
}

/** Formats whole seconds as minutes and two second digits. */
export function formatClock(totalSeconds: number): string {
  return clockText(Math.floor(totalSeconds || 0));
}

/** Formats session seconds, or an empty string for missing data. */
export function formatSeconds(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds)) {
    return "";
  }
  return clockText(Math.floor(seconds));
}

/** Formats a millisecond total as clock text, with hours when needed. */
export function formatMs(ms: number): string {
  if (!ms) {
    return "0:00";
  }
  const totalSeconds = Math.floor(ms / 1000);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  if (hours > 0) {
    return `${hours}:${twoDigits(minutes)}:${twoDigits(seconds)}`;
  }
  return `${minutes}:${twoDigits(seconds)}`;
}
