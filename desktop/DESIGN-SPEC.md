# Especificação de design — `ivvo-app` (Deep Pine & Mint)

Referência obrigatória de estilo para `desktop/app`, combinando a estrutura de
telas do harness com a estética **Deep Pine (`#0B1918`) & Mint (`#A3EAD3`)**
(e tema claro **Frost & Deep Pine**), ícones vetoriais desenhados nativamente via
`gpui::canvas` + `PathBuilder` (`ui/icons.rs`), superfícies delineadas por
hairlines translúcidas e telemetria em tempo real.

## 1. Paleta (tema dark Deep Pine & Mint é o padrão; light Frost & Deep Pine também implementado)

### Dark (padrão — Deep Pine & Mint)

| Alias | Valor |
| --- | --- |
| bg-base | `#0B1918` |
| specific-sidebar-fill | `#081513` |
| bg-layer-1 / 2 / 3 | `#102320` / `#19312E` / `#23413B` |
| bg-overlay | `#305049` |
| card-fill / hover | `#102320` / `#19312E` |
| border-l1 / l2 / l3 / l4 | `rgba(243,250,247,.06 / .09 / .12 / .18)` |
| border-selected | `#A3EAD3` |
| brand-primary / button-info-fill (Mint) | `#A3EAD3` |
| button-primary-hover / button-info-hover | `#F3FAF7` |
| label-on-color / send-icon | `#093E39` |
| session-active-bg / hover | `#19312E` / `#23413B` |
| session-active-fg / meta / dot | `#F3FAF7` / `#B3CCC3` / `#A3EAD3` |
| button-ghost-active / hover | `#23413B` / `#19312E` |
| button-elevated-fill / hover | `#102320` / `#19312E` |
| label-primary / secondary / tertiary / caption | `#F3FAF7` / `#B3CCC3` / `#A6BEB6` / `#A6BEB6` |
| interactive-bg-hover / active | `rgba(243,250,247,.05)` / `.09` |
| state-business-primary | `#A3EAD3` |
| specific-bubble (cápsula delineada do usuário) | `#19312E` |
| specific-input-major (composer) | `#102320` |
| sidebar-nav-item-active | `#19312E` |
| specific-selector | `#102320` |
| markdown-code-block | `#081513` |
| tooltip-bg | `#19312E` |
| state-success / warn / error / done | `#8BD8A7` / `#D9B478` / `#FDA29B` / `#8BD8A7` |

### Light (Frost & Deep Pine)

| Alias | Valor |
| --- | --- |
| bg-base / specific-sidebar-fill | `#F3FAF7` / `#E6F3EE` |
| bg-layer-1 / 2 / 3 | `#EAF5F0` / `#DCEFE8` / `#CCE6DD` |
| card-fill / hover | `#FFFFFF` / `#F3FAF7` |
| border-l1..l4 | `rgba(9,62,57,.06 / .13 / .20 / .29)` |
| brand-primary / button-info-fill | `#093E39` |
| label-on-color / send-icon | `#F3FAF7` |
| state-business-primary | `#136853` |
| session-active-bg / hover / fg / dot | `#D0EDE2` / `#C2E6D9` / `#093E39` / `#136853` |
| label-primary / secondary / tertiary / caption | `#093E39` / `#375850` / `#41635B` / `#45645D` |
| specific-bubble / specific-selector | `#EAF5F0` |
| specific-input-major | `#FFFFFF` |
| markdown-code-block | `#EAF5F0` |
| tooltip-bg | `#102320` |

## 2. Tipografia

- UI: system sans (Segoe UI/Helvetica); código/terminal: SF Mono/JetBrains
  Mono/Fira Code/Consolas.
- Corpo 14px/24 (400); secundário 13px; caption 12px/20; H1 21/30 (700);
  H2 19/28; H3 18/26; H4 14/24 (600); código bloco 11px; terminal 13px;
  tabs 13px/16 (500); brand 18px/24 (600), letter-spacing 0.04em.

## 3. Métricas-chave

- Raios: xs 4 · sm 8 · md 12 · lg 16 · xl 20 · composer **18px**.
- Conversa: largura máx até **1180px** com padding horizontal 20px (14px em telas estreitas); gap entre mensagens 4px (mesmo turno), 12px (resposta), **44px entre turnos**.
- Header da conversa: min-height **84px**, borda inferior hairline (`border-l2`); pílula de status delineada com equalizador de 5 barras; botão `Painel` com dot luminoso; tabs com ícone vetorial + barra ativa `2px` em menta `#A3EAD3` com glow suave.
- Bolha do usuário: alinhada à direita, cápsula delineada (`border-l3`, raio `16px`, fundo `#19312E`) com ícone `InfoHex`.
- Atividade do turno e execução ao vivo: card tabular agrupado (`Atividade do turno (N chamadas)`) com ícone vetorial por ferramenta e nome monospace fixo; barra de execução ao vivo com spinner radial de 8 pontos, **barra inclinada de 12 paralelogramos** e telemetria tabular (`56,0s · ~29 tok · 1 tok/s · TTFT 37,4s`); texto em streaming com filete vertical menta de `2px` e 3 quadrados pulsantes.
- Composer: card raio **18px**, fundo `specific-input-major`, stroke `border-l3` (`border-l4` em foco); `+` quadrado `30×30` (raio `8px`), pílulas `Automático` e `Plano` (`30px` alto, raio `9px`), equalizador `18px`, `ContextMeter` (`62 / 128k · 6%`) e botão enviar squircle **36×32px** em menta `#A3EAD3` com avião de papel em pinho `#093E39`.
- Sidebar: botão `+ Nova sessão` sólido menta (`40px`, raio `12px`) com `shadow_accent_glow`; busca `34px`; sessão ativa em `#19312E` com texto `#F3FAF7` e dot `#A3EAD3`; rodapé com `Atalhos` e `Configurações`.
- **Nenhuma cor azul de acento**: toda a identidade visual utiliza Deep Pine (`#0B1918`) e Mint (`#A3EAD3`).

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
