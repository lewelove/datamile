import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { nav } from "../../src/navigation.svelte.ts";
import { fakeStorage } from "../support/fixtures.ts";
import { resetNavigation, resetSync } from "../support/app-state.ts";
import { sync } from "../../src/library/sync.svelte.ts";
import { applySavedState, type UiStorage } from "../../src/library/persistence.svelte.ts";
import { ViewState } from "../../src/library/view.svelte.ts";
import type { PresetUiState } from "../../src/types.ts";

const originalConsoleError = console.error;

beforeEach(() => {
  resetNavigation();
  resetSync();
});

afterEach(() => {
  console.error = originalConsoleError;
});

describe("browser stored UI state", () => {
  // Every saved field survives one write and one fresh start through browser
  // storage, including the per-Preset state.
  test("round-trips all eight saved fields through datamile.ui", () => {
    const storage = fakeStorage();
    const view = new ViewState(() => storage);
    nav.activeTab = "queue";
    view.homeSubView = "cabinets";
    view.activeCabinet = ["cabinet", "music"];
    view.activeLibrary = ["library", "all"];
    view.activePreset = ["shelf", "main"];
    view.presetStates = {
      "library/all": {
        filter: "owned",
        order: null,
        reverse: null,
        group: null,
        bucket: null
      }
    };
    view.activeFilter = "f1";
    view.activeOrder = "az";
    view.activeReverse = true;
    view.activeSidebarGroup = "genre";
    view.activeBucket = { group: "genre", value: "Rock" };
    view.isShaderEnabled = false;
    view.sidebarWidth = 333;

    view.persistState();

    const saved = JSON.parse(storage.value ?? "null") as Record<string, unknown>;
    expect(Object.keys(saved).sort()).toEqual(
      [
        "activeCabinet",
        "activeLibrary",
        "activePreset",
        "activeTab",
        "homeSubView",
        "isShaderEnabled",
        "presetStates",
        "sidebarWidth"
      ].sort()
    );
    expect(saved).toEqual({
      activeTab: "queue",
      homeSubView: "cabinets",
      activeCabinet: ["cabinet", "music"],
      activeLibrary: ["library", "all"],
      activePreset: ["shelf", "main"],
      presetStates: {
        "library/all": {
          filter: "owned",
          order: null,
          reverse: null,
          group: null,
          bucket: null
        },
        "shelf/main": {
          filter: "f1",
          order: "az",
          reverse: true,
          group: "genre",
          bucket: { group: "genre", value: "Rock" }
        }
      },
      isShaderEnabled: false,
      sidebarWidth: 333
    });

    const fresh = new ViewState(() => storage);
    applySavedState(fresh, storage);
    expect(nav.activeTab).toBe("queue");
    expect(fresh.homeSubView).toBe("cabinets");
    expect(fresh.activeCabinet).toEqual(["cabinet", "music"]);
    expect(fresh.activeLibrary).toEqual(["library", "all"]);
    expect(fresh.activePreset).toEqual(["shelf", "main"]);
    expect(fresh.presetStates).toEqual(saved["presetStates"] as Record<string, PresetUiState>);
    expect(fresh.isShaderEnabled).toBe(false);
    expect(fresh.sidebarWidth).toBe(333);
  });

  // A user change to a saved field writes the whole saved object under
  // datamile.ui.
  test("writes the whole saved object after a user change", () => {
    const storage = fakeStorage();
    const view = new ViewState(() => storage);
    sync.isReady = true;

    view.toggleShader();

    const saved = JSON.parse(storage.value ?? "null") as Record<string, unknown>;
    expect(saved["isShaderEnabled"]).toBe(false);
    expect(saved["sidebarWidth"]).toBe(280);
    expect(saved["activeTab"]).toBe("home");
  });

  // An absent key, invalid JSON, and a non-object value all load as no saved
  // state with defaults and no logged error.
  test("loads defaults when the stored value is absent or not an object", () => {
    const logged: unknown[][] = [];
    console.error = (...args: unknown[]) => {
      logged.push(args);
    };

    for (const raw of [null, "{broken", "[1,2]", "42", "null", '{"presetStates":{"a":null}}']) {
      const view = new ViewState(() => fakeStorage(raw));

      expect(() => applySavedState(view, fakeStorage(raw))).not.toThrow();
      expect(nav.activeTab).toBe("home");
      expect(view.homeSubView).toBe("libraries");
      expect(view.sidebarWidth).toBe(280);
    }

    expect(logged).toEqual([]);
  });

  // A storage write failure leaves the in-memory state active and logs no error.
  test("keeps the in-memory state when a storage write fails", () => {
    const logged: unknown[][] = [];
    console.error = (...args: unknown[]) => {
      logged.push(args);
    };
    const storage: UiStorage = {
      getItem: () => null,
      setItem: () => {
        throw new Error("quota");
      }
    };
    const view = new ViewState(() => storage);
    view.sidebarWidth = 320;

    expect(() => view.persistState()).not.toThrow();
    expect(view.sidebarWidth).toBe(320);
    expect(logged).toEqual([]);
  });
});
