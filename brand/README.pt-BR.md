# Novidia

<sub><a href="README.md">English</a> · <b>Português (BR)</b></sub>

*A pocketknife for local AI.*

Novidia é uma bancada local para conectar modelos, administrar contas e acompanhar operações. Use **Novidia** em títulos e interfaces e `novidia` em comandos e identificadores.

## Ativos

| Arquivo | Aplicação |
| --- | --- |
| [engraving.png](engraving.png) | Gravura oficial do canivete em PNG transparente (RGBA, sem fundo) para app desktop, dashboard e documentação. |
| [engraving-light.png](engraving-light.png) | Variante em tinta escura para fundos claros (usada no hero do README). |
| [engraving-dark.png](engraving-dark.png) | Variante em branco suave para fundos escuros (usada no hero do README). |

## Paleta

| Papel | Valor |
| --- | --- |
| Fundo carvão | `#171717` |
| Superfície | `#202020` |
| Texto e gravura em branco suave | `#F2F2F2` |
| Texto secundário | `#ABABAB` |
| Foco e destaque em cinza claro | `#C6C6C6` |
| Texto sobre cinza claro | `#1A1A1A` |

## Diretrizes rápidas

- Preserve a silhueta diagonal do canivete com margem livre ao redor e use a versão transparente diretamente sobre fundos escuros ou neutros, sem caixas opacas.
- Combine as variantes clara e escura da gravura com `<picture>` e `prefers-color-scheme` em Markdown para a marca continuar visível nos dois temas.
- Use fonte de sistema na interface e fonte monoespaçada para comandos, métricas e identificadores.
- Respeite a preferência de movimento reduzido e mantenha estados de foco visíveis e acessíveis.
