---
name: NOVIDIA
description: "Local panel for proxy usage, connections and operations."
colors:
  accent: "#c6c6c6"
  accent-ink: "#1a1a1a"
  canvas: "#171717"
  rail: "#1b1b1b"
  panel: "#202020"
  control: "#292929"
  line: "#3b3b3b"
  ink: "#f2f2f2"
  muted: "#ababab"
  ready: "#d4d4d4"
  error: "#f2f2f2"
  danger-surface: "#383838"
  heat-0: "#353535"
  heat-1: "#595959"
  heat-2: "#7d7d7d"
  heat-3: "#a1a1a1"
  chart-1: "#c6c6c6"
  chart-2: "#a1a1a1"
  chart-3: "#7d7d7d"
  chart-4: "#595959"
  mascot-mint: "#d9d9d9"
  mascot-blue: "#bebebe"
  mascot-peach: "#a8a8a8"
  mascot-lilac: "#909090"
typography:
  display:
    fontFamily: "system-ui, sans-serif"
    fontSize: "1.9rem"
    fontWeight: 660
    lineHeight: 1.08
    letterSpacing: "-.032em"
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

Reading begins with usage and with the state of the rotation. Navigation splits the panel into tabs — Activity, Telemetry, Resources, Tools, Profiles, Models and Logs — to investigate a connection, CPU/RAM consumption, or act on profiles. Neutral charcoal, thin lines and light gray make controls and selection visible without competing with the data.

**Key Characteristics**

- Neutral charcoal surfaces with light gray for actions, focus and selection.
- Fixed sidebar on wide screens and a sticky top bar on mobile.
- Tabs that fill the full height of the content area: the page never scrolls.
- Connection filter shared between Activity and Rotation; per-model filter in the telemetry tabs.
- Hand-built SVG charts, on the gray ramp of the calendar scale.
- Brief motion to confirm an action.

## Colors

The identity follows the [NOVIDIA brand guide](brand/README.md). Use the compact monogram in navigation and the ASCII engraving on wide surfaces.

Light gray highlights the primary action and focus. Selection combines a gray background and a visible indicator. The calendar uses five ordered steps, from dark gray to light gray.

Use only white, gray and black. The background, the sidebar and the panels use neutral layers. Soft white highlights the main content and mid gray marks labels and details. Identify an available connection, errors and destructive actions by label and icon. Distinguish mascot previews by tone and silhouette.

## Typography

The interface uses `system-ui, sans-serif`. The panel title is `1.9rem` and shrinks to `1.55rem` up to `640px`. Compact section titles use `1.02rem`. In the Settings tab, the form's main heading uses `1.32rem`. Usage numbers, rotation counters and log timestamps use tabular figures to keep alignment while updating.

## Layout

The panel fills the full height of the window: the body does not scroll, and each tab fits inside the content area. From `1130px`, the fixed `186px` bar reserves space on the side and the tabs stack vertically. Below that threshold, the sticky bar splits the top between identity, horizontally scrolling tabs and connection state, and the content moves to the following row. Up to `900px`, the Telemetry and Tools grids stack into one column and scroll inside their own panel. Up to `640px`, the header and the gauges reorganize into one or two columns.

Activity splits the area between usage and Rotation, with `14px` of space. The Rotation column measures from `230px` to `270px`. The calendar's minimum width of `480px` is contained in its scrollable area, which opens on the most recent dates.

Settings keeps origin and priority visible. Advanced parameters and the configuration in use live in expandable sections, closed by default. Save feedback sits next to the button.

Telemetry and Resources use four bands: filters/controls, gauges, charts and tables. The charts split the row into two columns — distribution by category and daily series in Telemetry; live time series and distribution by part/core/memory in Resources — and the tables share the following row with internal scrolling. Tools uses three index columns (tools, MCPs and skills) and a runs table. Profiles, Models and Logs take the remaining area with internal scrolling.

## Elevation & Depth

One-pixel borders and tone shifts define surfaces at rest. The top bar uses a translucent background and a `16px` blur. Lower-transparency or higher-contrast preferences apply an opaque background. Open selectors use the shadow `0 11px 28px #0008`. Dialogs isolate the form with the `#000a` layer behind it.

## Shapes

The calendar's square cells use a `3px` radius. Selectable rows and navigation areas use `7px`, controls `8px` and menus `9px`. The usage and rotation panels use `13px`, and dialogs `15px`. Mascot shapes vary between rounded, cat and robot.

## Components

- **Navigation.** Tabs with the current state marked by light text and a gray background with a selection indicator. The sidebar shows icons next to the labels. Arrow keys, Home and End move through the tabs; each tab has a matching panel.
- **Charts.** Hand-built SVG in four forms: multi-line time series with an area for live CPU and RAM, segmented bar for proportion by category/component, stacked columns for the daily series and horizontal bars for usage indexes. The gray ramp organizes the series. Also use dashes, markers or labels to tell them apart. No chart uses an external library.
- **Tables.** Fixed header, tabular figures and a share column with a thin bar. Long rows scroll inside the panel, never the page.
- **Buttons and fields.** The primary action has a light gray fill. Alternatives use a charcoal background, with a transparent background for profile actions. Dialog fields have their own outline and highlight the focused group. Mascot options show previews with visible selection and focus.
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
