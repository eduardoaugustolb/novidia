# Especificação de design — `novidia-app` (Warm Obsidian & Warm Cream)

Referência obrigatória de estilo para `desktop/app`, combinando a estrutura de
telas do harness com a estética **Warm Obsidian (`#11100F`) & Warm Cream
(`#F2E4CB`)**, ícones vetoriais desenhados nativamente via `gpui::canvas` +
`PathBuilder` (`ui/icons.rs`), superfícies delineadas por hairlines quentes e
telemetria em tempo real.

## 1. Paleta (tema dark Warm Obsidian é o padrão; light Warm Parchment também implementado)

### Dark (padrão — Warm Obsidian & Warm Cream)

| Alias | Valor |
| --- | --- |
| bg-base | `#11100F` |
| specific-sidebar-fill | `#0E0D0C` |
| bg-layer-1 / 2 / 3 | `#151412` / `#1A1815` / `#24211D` |
| bg-overlay | `#2B2722` |
| card-fill / hover | `#151412` / `#1C1A17` |
| border-l1 / l2 / l3 / l4 | `rgba(242,228,203,.08 / .15 / .25 / .40)` |
| border-selected | `#F2E4CB` |
| brand-primary / button-info-fill (Warm Cream) | `#F2E4CB` |
| button-primary-hover / button-info-hover | `#FAF0DC` |
| label-on-color / send-icon | `#141311` |
| session-active-bg / hover (taupe areia) | `#9D907E` / `#A89B89` |
| session-active-fg / meta / dot | `#141311` / `#2E2A24` / `#FAF3E6` |
| button-ghost-active / hover | `#2A2723` / `#332F2A` |
| button-elevated-fill / hover | `#1C1A17` / `#26231F` |
| label-primary / secondary / tertiary / caption | `#F5EFE6` / `#C9C0B1` / `#9B9284` / `#787064` |
| interactive-bg-hover / active | `rgba(242,228,203,.07)` / `.13` |
| state-business-primary | `#F2E4CB` |
| specific-bubble (cápsula delineada do usuário) | `#151412` |
| specific-input-major (composer) | `#141311` |
| sidebar-nav-item-active | `rgba(242,228,203,.09)` |
| specific-selector | `#161513` |
| markdown-code-block | `#141311` |
| tooltip-bg | `#26231F` |
| state-success / warn / error / done | `#4ADE80` / `#F59E0B` / `#F25A5A` / `#D8B480` |

### Light (Warm Parchment & Espresso)

| Alias | Valor |
| --- | --- |
| bg-base / specific-sidebar-fill | `#FAF7F2` / `#F2EDE4` |
| bg-layer-1 / 2 / 3 | `#F5F0E6` / `#ECE5D8` / `#E2D9C9` |
| card-fill / hover | `#FFFFFF` / `#F7F3EC` |
| border-l1..l4 | `rgba(28,25,22,.06 / .12 / .20 / .29)` |
| brand-primary / button-info-fill | `#1C1916` |
| label-on-color / send-icon | `#FAF7F2` |
| state-business-primary | `#7A6348` |
| session-active-bg / fg | `#E3DACB` / `#161412` |
| label-primary / secondary / tertiary / caption | `#161412` / `#4F483E` / `#756C5F` / `#958B7D` |
| specific-bubble / specific-selector | `#F4EFE6` |
| specific-input-major | `#FFFFFF` |
| markdown-code-block | `#F4EFE6` |
| tooltip-bg | `#26231F` |

## 2. Tipografia

- UI: system sans (Segoe UI/Helvetica); código/terminal: SF Mono/JetBrains
  Mono/Fira Code/Consolas.
- Corpo 14px/24 (400); secundário 13px; caption 12px/20; H1 21/30 (700);
  H2 19/28; H3 18/26; H4 14/24 (600); código bloco 11px; terminal 13px;
  tabs 13px/16 (500); brand 18px/24 (600), letter-spacing 0.04em.

## 3. Métricas-chave

- Raios: xs 4 · sm 8 · md 12 · lg 16 · xl 20 · composer **18px**.
- Conversa: largura máx até **1180px** com padding horizontal 20px (14px em telas estreitas); gap entre mensagens 4px (mesmo turno), 12px (resposta), **44px entre turnos**.
- Header da conversa: min-height **84px**, borda inferior hairline (`border-l2`); pílula de status delineada com equalizador de 5 barras; botão `Painel` com dot luminoso; tabs com ícone vetorial + barra ativa `2px` em warm cream com glow suave.
- Bolha do usuário: alinhada à direita, cápsula delineada (`border-l3`, raio `16px`, fundo `#151412`) com ícone `InfoHex`.
- Atividade do turno e execução ao vivo: card tabular agrupado (`Atividade do turno (N chamadas)`) com ícone vetorial por ferramenta e nome monospace fixo; barra de execução ao vivo com spinner radial de 8 pontos, **barra inclinada de 12 paralelogramos** e telemetria tabular (`56,0s · ~29 tok · 1 tok/s · TTFT 37,4s`); texto em streaming com filete vertical warm cream de `2px` e 3 quadrados pulsantes.
- Composer: card raio **18px**, fundo `specific-input-major`, stroke `border-l3` (`border-l4` em foco); `+` quadrado `30×30` (raio `8px`), pílulas `Automático` e `Plano` (`30px` alto, raio `9px`), equalizador `18px`, `ContextMeter` (`62 / 128k · 6%`) e botão enviar squircle **36×32px** em warm cream `#F2E4CB` com avião de papel escuro `#141311`.
- Sidebar: botão `+ Nova sessão` sólido warm cream (`40px`, raio `12px`) com `shadow_cream_glow`; busca `34px`; sessão ativa em taupe quente `#9D907E` com texto escuro `#141311`; rodapé com `Atalhos` e `Configurações`.
- **Nenhuma cor azul de acento**: toda a identidade visual utiliza Warm Obsidian (`#11100F`) e Warm Cream (`#F2E4CB`).

## 4. Estrutura de telas

- **Sidebar** (fundo specific-sidebar-fill): logo row (60px) → New Session →
  rows de painéis (Conversa, Proxy, Automação, Plugins) → navegador de sessões
  (busca + rows 32px) → rodapé com Settings.
- **Conversa** (centro): header 76px (título da sessão + status + ações) →
  transcript (herói quando vazio; bolhas à direita; assistente full-width; tool
  rows; approval card) → composer card (raio 28) ancorado embaixo.
- **Rightbar**: dock com abas (Files/Terminal/Plano/Aprovações/Entregáveis),
  header com fullscreen/fechar.
- **Settings**: nav 212px (General, Models, Proxy) + conteúdo com cards de
  preferências (switches, selects, inputs); tema Dark/Light com troca real em
  runtime, persistido junto do layout (`layout.json`, campo `theme_mode`).
- **Proxy**: painel que consolida o dashboard (tab strip no header, abas 13px
  com barra ativa azul 2px): Atividade, Telemetria, Recursos, Ferramentas,
  Perfis, Modelos, Logs, Configurações, Orquestrador, Benchmarks e Harness
  (skills/MCP/tools). Automação e Plugins são painéis próprios do slot `main`
  (Plugins hoje é placeholder); Terminal, Plano, Aprovações e Entregáveis
  vivem na rightbar.
- **Atalho global**: Ctrl/Cmd+N cria uma nova sessão (fase de captura,
  independente do foco).
