---
name: NOVIDIA
description: "Local panel for proxy usage, connections and operations."
colors:
  accent: "#f2e4cb"
  accent-ink: "#141311"
  canvas: "#11100f"
  rail: "#0e0d0c"
  panel: "#151412"
  control: "#1c1a17"
  line: "rgba(242, 228, 203, .15)"
  ink: "#f5efe6"
  muted: "#c9c0b1"
  ready: "#acd4b6"
  error: "#ffc0b2"
  danger-surface: "#382524"
  heat-0: "#352f28"
  heat-1: "#625546"
  heat-2: "#8f7d68"
  heat-3: "#bdab92"
  heat-4: "#f2e4cb"
  chart-1: "#f2e4cb"
  chart-2: "#bdab92"
  chart-3: "#8f7d68"
  chart-4: "#625546"
  mascot-mint: "#9be0c0"
  mascot-blue: "#9ec1ff"
  mascot-peach: "#f5b698"
  mascot-lilac: "#c6b3f8"
typography:
  display:
    fontFamily: "system-ui, sans-serif"
    fontSize: "1.375rem"
    fontWeight: 700
    lineHeight: 1.3
    letterSpacing: "-.025em"
  title:
    fontFamily: "system-ui, sans-serif"
    fontSize: "1.32rem"
    fontWeight: 660
    lineHeight: 1.2
    letterSpacing: "-.026em"
  body:
    fontFamily: "system-ui, sans-serif"
    lineHeight: 1.55
  label:
    fontFamily: "system-ui, sans-serif"
    fontSize: ".83rem"
rounded:
  cell: "3px"
  chip: "4px"
  row: "7px"
  control: "8px"
  menu: "9px"
  log: "12px"
  panel: "13px"
  dialog: "15px"
spacing:
  cell-gap: "3px"
  action-gap: "6px"
  mobile-inset: "13px"
  panel-gap: "15px"
  panel-inset: "20px"
  desktop-inset: "28px"
  section-gap: "40px"
components:
  button-primary:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.accent-ink}"
    rounded: "{rounded.control}"
    padding: "8px 13px"
  button-secondary:
    backgroundColor: "{colors.control}"
    textColor: "{colors.ink}"
    rounded: "{rounded.control}"
    padding: "8px 13px"
  button-danger:
    backgroundColor: "{colors.danger-surface}"
    textColor: "{colors.error}"
    rounded: "{rounded.control}"
    padding: "8px 13px"
  identity-field:
    backgroundColor: "{colors.control}"
    rounded: "{rounded.menu}"
    padding: "10px 12px"
  usage-panel:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.panel}"
  pool-panel:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.panel}"
    padding: "16px 13px"
  pool-row:
    rounded: "{rounded.row}"
    padding: "5px"
  dialog:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.dialog}"
    padding: "23px"
---

# Design System: NOVIDIA

<sub><b>English</b> · <a href="DESIGN.pt-BR.md">Português (BR)</a></sub>

## Overview

**Creative North Star: "Operate"**

Reading begins with usage and with the state of the rotation. Navigation splits the panel into tabs — Activity, Telemetry, Resources, Tools, Profiles, Models and Logs — to investigate a connection, CPU/RAM consumption, or act on profiles. Warm Obsidian, thin lines and Warm Cream make controls and selection visible without competing with the data.

**Key Characteristics**

- Warm Obsidian surfaces with Warm Cream for actions, focus and selection.
- Fixed sidebar on wide screens and a sticky top bar on mobile.
- Tabs that fill the full height of the content area: the page never scrolls.
- Connection filter shared between Activity and Rotation; per-model filter in the telemetry tabs.
- Hand-built SVG charts, on the warm neutral ramp of the calendar scale.
- Brief motion to confirm an action.

## Colors

The identity follows the [NOVIDIA brand guide](brand/README.md). Use the compact monogram in navigation and the ASCII engraving on wide surfaces.

Warm Cream highlights the primary action, focus and selected tab. The calendar has five ordered steps from dark taupe to cream.

The dashboard follows the desktop’s Warm Obsidian palette. Soft white highlights the main content, and warm gray marks labels and details. Identify an available connection, errors and destructive actions by label and icon. Distinguish mascot previews by tone and silhouette.

## Typography

The interface uses `system-ui, sans-serif`. Each tab supplies the current page title at `1.375rem`. Compact section titles use `1.02rem`. In the Settings tab, the form's main heading uses `1.32rem`. Usage numbers, rotation counters and log timestamps use tabular figures to keep alignment while updating.

## Layout

The panel fills the full height of the window: the body does not scroll, and each tab fits inside the content area. From `1130px`, the fixed `200px` bar reserves space on the side and the tabs stack vertically. Below that threshold, the sticky bar splits the top between identity, horizontally scrolling tabs and connection state, and the content moves to the following row. Up to `900px`, the Telemetry and Tools grids stack into one column and scroll inside their own panel. Up to `640px`, the header and the gauges reorganize into one or two columns.

Activity splits the area between usage and Rotation, with `14px` of space. The Rotation column measures from `230px` to `270px`. The calendar's minimum width of `480px` is contained in its scrollable area, which opens on the most recent dates.

Profile creation and API key sync are available in Profiles. Restart is available from every tab.

Settings keeps origin and priority visible. Advanced parameters and the configuration in use live in expandable sections, closed by default. Save feedback sits next to the button.

Telemetry and Resources use four bands: filters/controls, gauges, charts and tables. The charts split the row into two columns — distribution by category and daily series in Telemetry; live time series and distribution by part/core/memory in Resources — and the tables share the following row with internal scrolling. Tools uses three index columns (tools, MCPs and skills) and a runs table. Profiles, Models and Logs take the remaining area with internal scrolling.

## Elevation & Depth

One-pixel borders and tone shifts define surfaces at rest. The navigation uses an opaque Warm Obsidian surface. Open selectors use the shadow `0 11px 28px #0008`. Dialogs isolate the form with the `#000a` layer behind it.

## Shapes

The calendar's square cells use a `3px` radius. Selectable rows and navigation areas use `7px`, controls `8px` and menus `9px`. The usage and rotation panels use `12px`, and dialogs `15px`. Mascot shapes vary between rounded, cat and robot.

## Components

- **Navigation.** Tabs with the current state marked by cream text, a tinted background and a two-pixel indicator. The sidebar shows icons next to the labels. Arrow keys, Home and End move through the tabs; each tab has a matching panel.
- **Charts.** Hand-built SVG in four forms: multi-line time series with an area for live CPU and RAM, segmented bar for proportion by category/component, stacked columns for the daily series and horizontal bars for usage indexes. The warm neutral ramp organizes the series. Also use dashes, markers or labels to tell them apart. No chart uses an external library.
- **Tables.** Fixed header, tabular figures and a share column with a thin bar. Long rows scroll inside the panel, never the page.
- **Buttons and fields.** The primary action has a Warm Cream fill. Alternatives use a charcoal background, with a transparent background for profile actions. Dialog fields have their own outline and highlight the focused group. Mascot options show previews with visible selection and focus.
- **Selectors.** The connection has a preview in the button and in the options. The smaller selector changes the calendar metric. Lists use visible selection and keyboard controls.
- **Calendar.** Days have five intensities and an accessible name with date and total. Arrow keys move across the grid and the footer shows the day's detail. The legend keeps the scale order in each metric.
- **Rotation.** Counters show active requests, connections with a free slot and items in the queue. Up to five connections appear as buttons with identity, origin and textual state. Pressing the selected connection again returns to All connections. Focus follows the row during refresh. The full list lives in Profiles.
- **Logs.** Time, level and description sit in columns. Levels use textual labels. The Pause logs button keeps a pressed state while refresh is paused.
- **Motion.** Press shrinks buttons, selectors and Rotation rows to `.98` in `140ms`. Tab switches enter with `220ms` of opacity and a `6px` offset. The dialog appears in `180ms` with scale and opacity. Chart bars animate width in `320ms`. The reduced-motion preference disables these transitions, the dialog animation and smooth scrolling.

## Do's and Don'ts

### Do

- Identify states with labels and icons. Keep a minimum contrast of 4.5:1 for regular text and 3:1 for focus indicators.
- Show previews on choices with a visual result.
- Preserve visible focus and keyboard navigation.

### Don't

- Avoid menus, buttons and fields with the browser's default appearance.
- Reserve mascot variations for identity previews.
