/** Tag field names the web app reads for display. */
export const TAG_FIELDS = {
  album: "album",
  title: "title",
  albumartist: "albumartist",
  artist: "artist",
  date: "date",
  lyrics: "lyrics",
  unsyncedLyrics: "unsynced_lyrics"
} as const;

export type TagField = (typeof TAG_FIELDS)[keyof typeof TAG_FIELDS];

/** Info field names the web app reads for display. */
export const INFO_FIELDS = {
  totalDiscs: "total_discs",
  totalTracks: "total_tracks",
  durationFormatted: "duration_formatted",
  durationMilliseconds: "duration_milliseconds",
  virtual: "virtual",
  trackNumber: "tracknumber",
  discNumber: "discnumber",
  encoding: "encoding",
  instrumental: "instrumental"
} as const;

export type InfoField = (typeof INFO_FIELDS)[keyof typeof INFO_FIELDS];

const MAX_INFO_INTEGER = 9223372036854775807n;

/**
 * Reads display values from View tree fields.
 *
 * A missing value and a `null` value read the same way. Wrong value kinds read
 * as absent so a partial tree stays safe to render.
 */

/** The text value of one tag, or an empty string when it is absent or a list. */
export function tagText(tags: Record<string, unknown> | null | undefined, name: TagField): string {
  const value = tags?.[name];
  return typeof value === "string" ? value : "";
}

/** The text form of one info value, or an empty string when it is not text or a number. */
export function infoText(
  info: Record<string, unknown> | null | undefined,
  name: InfoField
): string {
  const value = info?.[name];
  if (typeof value === "string") {
    return value;
  }
  if (typeof value === "number" && Number.isFinite(value)) {
    return String(value);
  }
  return "";
}

/** The non-negative integer value of one info value, or `fallback` when it is absent. */
export function numberValue(value: unknown, fallback: number): number {
  if (typeof value === "number" && Number.isInteger(value) && value >= 0) {
    if (BigInt(value) <= MAX_INFO_INTEGER) {
      return value;
    }
    return fallback;
  }
  if (typeof value === "string" && /^\d+$/.test(value)) {
    const parsed = BigInt(value);
    if (parsed <= MAX_INFO_INTEGER) {
      return Number(parsed);
    }
  }
  return fallback;
}

/** The number value of one info field, or `fallback` when it is absent. */
export function infoNumber(
  info: Record<string, unknown> | null | undefined,
  name: InfoField,
  fallback: number
): number {
  return numberValue(info?.[name], fallback);
}

/** The boolean value of one info field, or `undefined` when it is absent or another kind. */
export function infoBoolean(
  info: Record<string, unknown> | null | undefined,
  name: InfoField
): boolean | undefined {
  const value = info?.[name];
  return typeof value === "boolean" ? value : undefined;
}
