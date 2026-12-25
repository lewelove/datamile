import { describe, expect, test } from "bun:test";
import appConfig from "../../config.json";
import { mergeConfig, type AppConfig } from "../../src/config.svelte.ts";

function currentConfig(): AppConfig {
  return structuredClone(appConfig) as AppConfig;
}

describe("config merge", () => {
  // A partial shader update must change only the named fields; dropping a
  // sibling or mutating the input would leave the shader config wrong.
  test("merges nested shader keys and keeps sibling values", () => {
    const current = currentConfig();
    const next = mergeConfig(current, { shader: { speed: 0.25 } });

    expect(next.shader.speed).toBe(0.25);
    expect(next.shader.name).toBe(current.shader.name);
    expect(next.shader.zoom).toBe(current.shader.zoom);
    expect(next.album_grid).toEqual(current.album_grid);
    expect(next).not.toBe(current);
    expect(next.shader).not.toBe(current.shader);
  });

  // A grid update must reach nested text values while preserving cover and
  // spacing; a shallow replace would drop those siblings.
  test("merges nested grid keys and keeps sibling values", () => {
    const current = currentConfig();
    const next = mergeConfig(current, {
      album_grid: {
        album_card: {
          text: {
            enable: false,
            title: { size: 18 }
          }
        }
      }
    });

    expect(next.album_grid.album_card.text.enable).toBe(false);
    expect(next.album_grid.album_card.text.title.size).toBe(18);
    expect(next.album_grid.album_card.text.spacing).toEqual(
      current.album_grid.album_card.text.spacing
    );
    expect(next.album_grid.album_card.cover).toEqual(current.album_grid.album_card.cover);
    expect(next.album_grid.spacing).toEqual(current.album_grid.spacing);
  });

  // Empty or unknown updates must leave every existing value in place; a
  // blind merge would overwrite values or add unknown keys.
  test("leaves the config unchanged for empty and unknown updates", () => {
    const current = currentConfig();

    expect(mergeConfig(current, {})).toEqual(current);
    expect(mergeConfig(current, { shader: { unknown: 1 } })).toEqual(current);
    expect(mergeConfig(current, { album_grid: { unknown: {} } })).toEqual(current);
  });
});
