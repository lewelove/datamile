<script lang="ts">
import { SvelteSet } from "svelte/reactivity";
import { view } from "../../library/view.svelte.ts";
import { collection } from "../../library/collection.svelte.ts";
import { menuItems, presetKey } from "../../library/presets.ts";
import type { BucketTreeNode, PresetRef } from "../../types.ts";

interface MenuOption {
  key: string | null;
  label: string;
  selected: boolean;
  select: () => void;
}

interface MenuModel {
  panelId: string;
  title: string;
  label: string;
  icon?: string;
  iconless?: boolean;
  options: MenuOption[];
}

const CABINET_MENU_ID = "cabinet-menu";
const PRESET_MENU_ID = "preset-menu";
const FILTER_MENU_ID = "filter-menu";
const GROUP_MENU_ID = "group-menu";
const SORT_MENU_ID = "sort-menu";

let openMenu: string | null = $state(null);
const expandedNodes = new SvelteSet<string>();

let isCabinetsMode = $derived(view.isCabinetsMode);
let libraries = $derived(view.libraryPresets);
let cabinets = $derived(view.cabinetPresets);
let shelves = $derived(view.cabinetChildren);
let activeDef = $derived(view.activeDef);
let cabinetDef = $derived(view.cabinetDef);

let filterItems = $derived(
  isCabinetsMode ? [] : menuItems(collection.snapshot.presets, activeDef, "filter")
);
let groupItems = $derived(
  isCabinetsMode ? [] : menuItems(collection.snapshot.presets, activeDef, "group")
);
let orderItems = $derived(
  isCabinetsMode
    ? menuItems(collection.snapshot.presets, cabinetDef, "order")
    : menuItems(collection.snapshot.presets, activeDef, "order")
);

let presetLabel = $derived(view.activePresetLabel);
let cabinetLabel = $derived(view.activeCabinetLabel);
let filterLabel = $derived(
  view.activeFilter
    ? (filterItems.find((item) => item.key === view.activeFilter)?.label ?? view.activeFilter)
    : "Filter"
);
let groupLabel = $derived(
  view.activeSidebarGroup
    ? (groupItems.find((item) => item.key === view.activeSidebarGroup)?.label ??
        view.activeSidebarGroup)
    : ""
);
let sortLabel = $derived(
  view.activeOrder
    ? (orderItems.find((item) => item.key === view.activeOrder)?.label ?? view.activeOrder)
    : isCabinetsMode
      ? "Original"
      : activeDef?.sequence?.order
        ? activeDef.sequence.order
        : "Default"
);

let isReverse = $derived(view.activeReverse === true);
let items = $derived(view.buckets);

function hidePopover(panelId: string) {
  document.getElementById(panelId)?.hidePopover();
}

function toggleSubView() {
  view.toggleHomeSubView();
}

function selectLibrary(ref: PresetRef) {
  view.selectLibrary(ref);
  hidePopover(PRESET_MENU_ID);
}

function selectCabinet(ref: PresetRef) {
  view.selectCabinet(ref);
  hidePopover(CABINET_MENU_ID);
}

function selectShelf(ref: PresetRef) {
  view.selectShelf(ref);
}

function selectFilter(key: string) {
  view.setPresetFilter(key);
  hidePopover(FILTER_MENU_ID);
}

function selectGroup(key: string) {
  view.setSidebarGroup(key);
  hidePopover(GROUP_MENU_ID);
}

function selectOrder(key: string) {
  view.setPresetOrder(key);
  hidePopover(SORT_MENU_ID);
}

function selectCabinetOrder(key: string | null) {
  view.setCabinetOrder(key);
  hidePopover(SORT_MENU_ID);
}

function selectOrderItem(key: string) {
  if (isCabinetsMode) {
    selectCabinetOrder(key);
  } else {
    selectOrder(key);
  }
}

function toggleDirection() {
  view.toggleSortOrder();
}

function toggleExpand(value: string) {
  if (expandedNodes.has(value)) {
    expandedNodes.delete(value);
  } else {
    expandedNodes.add(value);
  }
}

function presetMenu(
  panelId: string,
  title: string,
  label: string,
  entries: { ref: PresetRef; label: string }[],
  selected: PresetRef | null,
  select: (ref: PresetRef) => void
): MenuModel {
  return {
    panelId,
    title,
    label,
    iconless: true,
    options: entries.map((entry) => ({
      key: presetKey(entry.ref),
      label: entry.label,
      selected: selected !== null && presetKey(selected) === presetKey(entry.ref),
      select: () => select(entry.ref)
    }))
  };
}

function listMenu(
  panelId: string,
  title: string,
  label: string,
  icon: string,
  items: { key: string; label: string }[],
  isSelected: (key: string) => boolean,
  select: (key: string) => void
): MenuModel | null {
  if (items.length === 0) {
    return null;
  }
  return {
    panelId,
    title,
    label,
    icon,
    options: items.map((item) => ({
      key: item.key,
      label: item.label,
      selected: isSelected(item.key),
      select: () => select(item.key)
    }))
  };
}

let cabinetMenu: MenuModel = $derived(
  presetMenu(CABINET_MENU_ID, "Cabinet", cabinetLabel, cabinets, view.activeCabinet, selectCabinet)
);

let libraryMenu: MenuModel = $derived(
  presetMenu(PRESET_MENU_ID, "Library", presetLabel, libraries, view.activePreset, selectLibrary)
);

let filterMenu: MenuModel | null = $derived(
  listMenu(
    FILTER_MENU_ID,
    "Filter",
    filterLabel,
    "texture",
    filterItems,
    (key) => view.activeFilter === key,
    selectFilter
  )
);

let groupMenu: MenuModel | null = $derived(
  listMenu(
    GROUP_MENU_ID,
    "Group By",
    groupLabel,
    "stack_group",
    groupItems,
    (key) => view.activeSidebarGroup === key,
    selectGroup
  )
);

let orderMenu: MenuModel | null = $derived.by(() => {
  if (orderItems.length === 0) {
    return null;
  }
  const options: MenuOption[] = [];
  if (isCabinetsMode) {
    options.push({
      key: null,
      label: "Original",
      selected: view.activeOrder === null,
      select: () => selectCabinetOrder(null)
    });
  }
  for (const item of orderItems) {
    options.push({
      key: item.key,
      label: item.label,
      selected: view.activeOrder === item.key,
      select: () => selectOrderItem(item.key)
    });
  }
  return {
    panelId: SORT_MENU_ID,
    title: "Sort By",
    label: sortLabel,
    icon: "swap_vert",
    options
  };
});
</script>

{#snippet TreeNode(item: BucketTreeNode, idPrefix: string, depth: number)}
  {let hasChildren = $derived(Boolean(item.children && item.children.length > 0))}
  {let isExpanded = $derived(expandedNodes.has(item.value))}
  {let activeGroup = $derived(view.activeSidebarGroup)}
  {let currentBucketValue = $derived(
    Boolean(activeGroup) && view.activeBucket.group === activeGroup ? view.activeBucket.value : null
  )}
  {let isActive = $derived(currentBucketValue !== null && currentBucketValue === item.value)}

  <div class="v-tree-node">
    <div class={["v-tree-row", { active: isActive }]} style:padding-left="{depth * 8}px">
      <button
        type="button"
        id="sidebar-item-{idPrefix}"
        class={["v-sidebar-item", { active: isActive }]}
        onclick={() => view.applyBucket(item.value)}
      >
        <span class="v-truncate label" title={item.label}>{item.label}</span>
        {#if item.sublabel}
          <span class="sublabel">{item.sublabel}</span>
        {/if}
      </button>

      {#if hasChildren}
        <button
          type="button"
          class={["v-tree-toggle", { active: isActive }]}
          onclick={() => toggleExpand(item.value)}
          title={isExpanded ? "Collapse" : "Expand"}
        >
          <span class="icon tree-icon">{isExpanded ? "arrow_drop_up" : "arrow_drop_down"}</span>
        </button>
      {/if}
    </div>

    {#if hasChildren && isExpanded}
      <div class="v-tree-children">
        {#each item.children as child, childIdx (child.value || child.label || childIdx)}
          {@render TreeNode(child, `${idPrefix}-${childIdx}`, depth + 1)}
        {/each}
      </div>
    {/if}
  </div>
{/snippet}

{#snippet PresetMenu(menu: MenuModel)}
  <div class="v-button-wrapper v-flex-grow">
    <button
      type="button"
      class={["v-btn-icon v-sidebar-button v-btn-menu", { active: openMenu === menu.panelId }]}
      popovertarget={menu.panelId}
      title={menu.title}
    >
      {#if menu.icon}
        <span class="icon start-icon">{menu.icon}</span>
      {/if}
      <span class={menu.iconless ? "v-truncate btn-label iconless" : "v-truncate btn-label"}
        >{menu.label}</span
      >
      <span class="icon end-icon"
        >{openMenu === menu.panelId ? "arrow_drop_up" : "arrow_drop_down"}</span
      >
    </button>

    <div
      id={menu.panelId}
      class="v-menu"
      popover="auto"
      ontoggle={(e) => {
        if (e.newState === "open") {
          openMenu = menu.panelId;
        } else if (openMenu === menu.panelId) {
          openMenu = null;
        }
      }}
    >
      {#each menu.options as option (option.key)}
        <button
          type="button"
          class={["v-menu-item", { selected: option.selected }]}
          onclick={option.select}
        >
          {option.label}
        </button>
      {/each}
    </div>
  </div>
{/snippet}

<div class="v-sidebar-container">
  <div class="v-sidebar-controls">
    <div class="v-control-row">
      <button
        type="button"
        class="v-btn-icon v-sidebar-button"
        onclick={toggleSubView}
        title={isCabinetsMode ? "Cabinets" : "Libraries"}
      >
        <span class="icon">{isCabinetsMode ? "shelves" : "auto_stories"}</span>
      </button>

      {#if isCabinetsMode}
        {#if cabinets.length > 0}
          {@render PresetMenu(cabinetMenu)}
        {/if}
      {:else}
        {@render PresetMenu(libraryMenu)}
      {/if}
    </div>

    {#if filterMenu}
      <div class="v-control-row">
        {@render PresetMenu(filterMenu)}
      </div>
    {/if}

    {#if groupMenu}
      <div class="v-control-row">
        {@render PresetMenu(groupMenu)}
      </div>
    {/if}

    {#if orderMenu}
      <div class="v-control-row">
        {@render PresetMenu(orderMenu)}
        <button
          type="button"
          class="v-btn-icon v-sidebar-button"
          onclick={toggleDirection}
          title={isReverse ? "Reverse Order" : "Default Order"}
        >
          <span class={["icon order-arrow", { mirrored: isReverse }]}>arrow_shape_up_stack</span>
        </button>
      </div>
    {/if}
  </div>

  <div class="v-sidebar-body">
    <div class="v-sidebar-scroll">
      {#if isCabinetsMode}
        {#each shelves as shelf (presetKey(shelf.ref))}
          <button
            type="button"
            class={[
              "v-sidebar-item",
              {
                active:
                  view.activePreset !== null &&
                  presetKey(view.activePreset) === presetKey(shelf.ref)
              }
            ]}
            onclick={() => selectShelf(shelf.ref)}
          >
            <span class="v-truncate label" title={shelf.label}>{shelf.label}</span>
          </button>
        {/each}
      {:else}
        {#each items as item, i (item.value || item.label || i)}
          {@render TreeNode(item, String(i), 0)}
        {/each}
      {/if}
    </div>
  </div>
</div>

<style>
.order-arrow {
  font-size: 22px;
}

.order-arrow.mirrored {
  transform: scaleY(-1);
}
</style>
