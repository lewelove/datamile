import type { FullAlbum } from "./types.ts";

export function getSocketUrl(): string {
  const protocol = window.location.protocol === "https:" ? "wss:" : "ws:";
  const host = import.meta.env.VITE_DATAMILE_HOST || "127.0.0.1:8000";
  return `${protocol}//${host}/ws`;
}

/**
 * Where one Image derivative lives.
 *
 * `memory` keeps the derivative on the daemon side only, and `disk` also saves
 * it there, so the next request for the same URL is served from a file.
 */
export type DerivativeCache = "memory" | "disk";

/**
 * The URL of one Image derivative.
 *
 * `size` asks the daemon to resize the master to that many pixels. Without it
 * the daemon converts the master pixels as they are. `filter` names the resize
 * filter and only matters with `size`. `cache` says whether the daemon saves
 * the result on disk.
 *
 * An empty address builds no URL, because there is no image to ask for.
 */
export function imageUrl(
  address: string,
  {
    size,
    filter,
    cache = "memory"
  }: { size?: number; filter?: string; cache?: DerivativeCache } = {}
): string {
  if (!address) {
    return "";
  }

  const params = new URLSearchParams();
  if (size !== undefined) {
    params.set("size", String(size));
  }
  if (filter !== undefined) {
    params.set("filter", filter);
  }
  if (cache === "disk") {
    params.set("cache", "true");
  }

  const query = params.toString();
  return `/api/images/${address}.bmp${query ? `?${query}` : ""}`;
}

export async function fetchMedia(
  type: string,
  id: string,
  depth?: number
): Promise<FullAlbum | null> {
  const encodedId = encodeURIComponent(id);
  const suffix = depth !== undefined ? `?depth=${depth}` : "";
  const response = await fetch(`/api/media/${type}/${encodedId}${suffix}`);
  if (!response.ok) {
    return null;
  }
  return (await response.json()) as FullAlbum;
}

export async function playMedia(
  type: string,
  id: string,
  opts: { start?: number; count?: number; offset?: number } = {}
): Promise<unknown> {
  const encodedId = encodeURIComponent(id);
  const params = new URLSearchParams();
  if (opts.start !== undefined) {
    params.set("start", String(opts.start));
  }
  if (opts.count !== undefined) {
    params.set("count", String(opts.count));
  }
  if (opts.offset !== undefined) {
    params.set("offset", String(opts.offset));
  }
  const query = params.toString();
  const suffix = query ? `?${query}` : "";
  const response = await fetch(`/api/media/${type}/play/${encodedId}${suffix}`, {
    method: "POST"
  });
  return await response.json();
}

export async function queueMedia(
  type: string,
  id: string,
  opts: { start?: number; count?: number } = {}
): Promise<unknown> {
  const encodedId = encodeURIComponent(id);
  const params = new URLSearchParams();
  if (opts.start !== undefined) {
    params.set("start", String(opts.start));
  }
  if (opts.count !== undefined) {
    params.set("count", String(opts.count));
  }
  const query = params.toString();
  const suffix = query ? `?${query}` : "";
  const response = await fetch(`/api/media/${type}/queue/${encodedId}${suffix}`, {
    method: "POST"
  });
  return await response.json();
}

export async function jumpToQueueIndex(index: string | number): Promise<unknown> {
  const response = await fetch(`/api/playback/jump/${index}`, { method: "POST" });
  return await response.json();
}

/**
 * Runs an action in the daemon against one target. A `null` media and dir mean
 * a targetless run, which only generic actions accept.
 */
export async function executeAction(
  name: string,
  media: string | null,
  dir: string | null,
  options: string[] = []
): Promise<unknown> {
  const response = await fetch("/api/x", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      name,
      dirs: dir ? [dir] : [],
      media,
      options,
      execute: true
    })
  });
  return await response.json();
}

export async function updateMedia(type: string, id: string): Promise<unknown> {
  const encodedId = encodeURIComponent(id);
  const response = await fetch(`/api/media/${type}/update/${encodedId}`, { method: "POST" });
  return await response.json();
}
