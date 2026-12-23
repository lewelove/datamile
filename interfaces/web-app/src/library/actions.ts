import type { ActionTarget, PathStep } from "../types.ts";

/** The only Media type this app renders, so every target names it. */
export const MEDIA_ALBUM = "album";

/** One target for one entity, or no target when the id is missing. */
export function entityTargets(
  media: string,
  id: string | null | undefined,
  steps: PathStep[] = []
): ActionTarget[] {
  return id ? [{ media, id, steps }] : [];
}

/** One target for one album, or no target when the id is missing. */
export function albumTargets(
  id: string | null | undefined,
  steps: PathStep[] = []
): ActionTarget[] {
  return entityTargets(MEDIA_ALBUM, id, steps);
}
