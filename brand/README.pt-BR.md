# Ivvo

<sub><a href="README.md">English</a> · <b>Português (BR)</b></sub>

*Seu companheiro de código. Qualquer modelo.*

Ivvo é um companheiro de programação e bancada local para conectar modelos, administrar contas e acompanhar operações. Use **Ivvo** em títulos e interfaces, `ivvo` em comandos e identificadores e `@withivvo` / `ivvo@eduardoaugusto.work` na coautoria.

## Ativos

| Arquivo | Aplicação |
| --- | --- |
| [icon.svg](icon.svg) | Monograma oficial do `i` inclinado sobre o quadrado menta (`#A3EAD3` / `#093E39`) para favicons, avatares e marcas compactas. |
| [icon-512.png](icon-512.png) | Exportação PNG 512×512 do monograma oficial para o AppImage desktop, atalho `.desktop` e avatar de `@withivvo`. |
| [ivvo-light.svg](ivvo-light.svg) | Wordmark completo + monograma com tinta pinho profundo (`#093E39`) para fundos claros (usado no hero do README). |
| [ivvo-dark.svg](ivvo-dark.svg) | Wordmark completo + monograma com tinta menta (`#A3EAD3`) para fundos escuros (usado no hero do README e no dashboard web). |

## Paleta

| Papel | Valor |
| --- | --- |
| Fundo pinho profundo (escuro) | `#0B1918` |
| Barra lateral (rail) | `#081513` |
| Superfície de painel | `#102320` |
| Controle interativo / superfície elevada | `#19312E` |
| Destaque menta | `#A3EAD3` |
| Tinta pinho profundo (sobre menta e fundo claro) | `#093E39` |
| Texto principal e fundo claro (frost) | `#F3FAF7` |
| Texto secundário sálvia | `#B3CCC3` |

## Diretrizes rápidas

- Preserve o monograma do `i` inclinado e seu quadrado menta arredondado (`rx="24"` em `viewBox="0 0 100 100"`) com margem livre ao redor.
- Mantenha o wordmark `Ivvo` com os caminhos vetoriais de [ivvo-dark.svg](ivvo-dark.svg) e [ivvo-light.svg](ivvo-light.svg) (espaçamento entre os dois `v` para não se confundirem com `w`).
- Combine as variantes clara e escura com `<picture>` e `prefers-color-scheme` em Markdown para que a marca permaneça legível nos dois temas.
- Use `system-ui, sans-serif` na interface e fonte monoespaçada para comandos, métricas e identificadores.
- Respeite a preferência de movimento reduzido (`NO_MOTION=1` na TUI, `prefers-reduced-motion` no dashboard) e mantenha estados de foco visíveis e acessíveis.
