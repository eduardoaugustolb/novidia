# Novidia

<sub><b>English</b> · <a href="README.pt-BR.md">Português (BR)</a></sub>

*A pocketknife for local AI.*

Novidia is a local workbench for connecting models, managing accounts and following operations. Use **Novidia** in titles and interfaces and `novidia` in commands and identifiers.

## Assets

| File | Usage |
| --- | --- |
| [engraving.png](engraving.png) | Official pocketknife engraving as a transparent PNG (RGBA, no background) for the desktop app, dashboard and documentation. |
| [engraving-light.png](engraving-light.png) | Dark-ink variant for light backgrounds (used by the README hero). |
| [engraving-dark.png](engraving-dark.png) | Soft-white variant for dark backgrounds (used by the README hero). |

## Palette

| Role | Value |
| --- | --- |
| Charcoal background | `#171717` |
| Surface | `#202020` |
| Text and engraving in soft white | `#F2F2F2` |
| Secondary text | `#ABABAB` |
| Focus and highlight in light gray | `#C6C6C6` |
| Text on light gray | `#1A1A1A` |

## Quick guidelines

- Preserve the pocketknife's diagonal silhouette with clear space around it, and use the transparent version directly on dark or neutral backgrounds, without opaque boxes.
- Pair the light and dark engraving variants with `<picture>` and `prefers-color-scheme` in Markdown so the mark stays visible on both themes.
- Use a system font in the interface and a monospaced font for commands, metrics and identifiers.
- Respect the reduced motion preference and keep focus states visible and accessible.
