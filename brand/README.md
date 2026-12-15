# Ivvo

<sub><b>English</b> · <a href="README.pt-BR.md">Português (BR)</a></sub>

*Your coding companion. Any model.*

Ivvo is a local coding companion and workbench for connecting models, managing accounts and following operations. Use **Ivvo** in titles and interfaces, `ivvo` in commands and identifiers, and `@withivvo` / `ivvo@eduardoaugusto.work` for co-authorship.

## Assets

| File | Usage |
| --- | --- |
| [icon.svg](icon.svg) | Official tilted `i` monogram inside the mint tile (`#A3EAD3` / `#093E39`) for favicons, avatars and compact marks. |
| [icon-512.png](icon-512.png) | 512×512 PNG export of the official monogram for the desktop AppImage, `.desktop` shortcut and `@withivvo` avatar. |
| [ivvo-light.svg](ivvo-light.svg) | Full wordmark + monogram with deep pine ink (`#093E39`) for light backgrounds (used by the README hero). |
| [ivvo-dark.svg](ivvo-dark.svg) | Full wordmark + monogram with mint ink (`#A3EAD3`) for dark backgrounds (used by the README hero and web dashboard). |

## Palette

| Role | Value |
| --- | --- |
| Deep Pine canvas (dark) | `#0B1918` |
| Sidebar rail | `#081513` |
| Panel surface | `#102320` |
| Interactive control / elevated surface | `#19312E` |
| Mint accent | `#A3EAD3` |
| Deep Pine ink (on mint & light canvas) | `#093E39` |
| Frost text & light canvas | `#F3FAF7` |
| Secondary sage text | `#B3CCC3` |

## Quick guidelines

- Preserve the tilted `i` monogram and its mint rounded square (`rx="24"` on a `100×100` viewBox) with clear space around it.
- Keep the wordmark `Ivvo` using the vector paths in [ivvo-dark.svg](ivvo-dark.svg) and [ivvo-light.svg](ivvo-light.svg) (wider kerning between the double `v`s so they stay distinct from `w`).
- Pair the light and dark SVG wordmarks with `<picture>` and `prefers-color-scheme` in Markdown so the mark stays legible on both themes.
- Use `system-ui, sans-serif` in the interface and a monospaced font for commands, metrics and identifiers.
- Respect the reduced motion preference (`NO_MOTION=1` in the TUI, `prefers-reduced-motion` in the dashboard) and keep focus states visible and accessible.
