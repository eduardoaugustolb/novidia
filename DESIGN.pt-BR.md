---
name: NOVIDIA
description: "Painel local de uso, conexões e operações do proxy."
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

<sub><a href="DESIGN.md">English</a> · <b>Português (BR)</b></sub>

## Overview

**Creative North Star: "Operar"**

A leitura começa pelo uso e pelo estado do rodízio. A navegação divide o painel em abas — Atividade, Telemetria, Recursos, Ferramentas, Perfis, Modelos e Logs — para investigar uma conexão, o consumo de CPU/RAM ou agir sobre os perfis. Carvão neutro, linhas finas e cinza claro tornam visíveis os controles e a seleção sem competir com os dados.

**Key Characteristics**

- Superfícies em carvão neutro com cinza claro para ações, foco e seleção.
- Barra lateral fixa em telas largas e barra superior aderente no celular.
- Abas que ocupam a altura inteira da área de conteúdo: a página nunca rola.
- Filtro de conexão compartilhado entre Atividade e Rodízio; filtro por modelo nas abas de telemetria.
- Gráficos em SVG próprio, na rampa de cinza da escala do calendário.
- Movimento breve para confirmar uma ação.

## Colors

A identidade segue o [guia de marca da NOVIDIA](brand/README.pt-BR.md). Use o monograma compacto na navegação e a gravura ASCII em superfícies amplas.

O cinza claro destaca a ação principal e o foco. A seleção combina fundo cinza e um indicador visível. O calendário usa cinco degraus ordenados, do cinza escuro ao claro.

Use apenas branco, cinza e preto. O fundo, a barra lateral e os painéis usam camadas neutras. Branco suave destaca o conteúdo principal e cinza médio indica rótulos e detalhes. Identifique conexão livre, erro e ações destrutivas por rótulo e ícone. Diferencie as prévias de mascotes por tom e silhueta.

## Typography

A interface usa `system-ui, sans-serif`. O título do painel tem `1.9rem` e reduz para `1.55rem` até `640px`. Títulos compactos de seção usam `1.02rem`. Na aba Configurações, a legenda principal do formulário usa `1.32rem`. Números de uso, contadores do rodízio e horários dos logs usam algarismos tabulares para manter o alinhamento ao atualizar.

## Layout

O painel ocupa a altura inteira da janela: o corpo não rola, e cada aba se acomoda na área de conteúdo. A partir de `1130px`, a barra fixa de `186px` reserva espaço na lateral e as abas ficam empilhadas na vertical. Abaixo desse limiar, a barra aderente divide o topo entre identificação, abas em rolagem horizontal e estado da conexão, e o conteúdo passa a ocupar a linha seguinte. Até `900px`, as grades de Telemetria e Ferramentas empilham em uma coluna e rolam dentro do próprio painel. Até `640px`, o cabeçalho e os indicadores se reorganizam em uma ou duas colunas.

Atividade divide a área entre uso e Rodízio, com `14px` de espaço. A coluna do Rodízio mede de `230px` a `270px`. A largura mínima de `480px` do calendário fica contida em sua área rolável, que abre nas datas mais recentes.

Configurações deixa origem e prioridade visíveis. Parâmetros avançados e configuração em uso ficam em seções expansíveis, fechadas por padrão. O retorno do salvamento fica junto ao botão.

Telemetria e Recursos usam quatro faixas: filtros/controles, indicadores, gráficos e tabelas. Os gráficos dividem a linha em duas colunas — distribuição por categoria e série diária em Telemetria; série temporal ao vivo e distribuição por parte/núcleo/memória em Recursos — e as tabelas dividem a linha seguinte com rolagem interna. Ferramentas usa três colunas de índice (tools, MCPs e skills) e uma tabela de execuções. Perfis, Modelos e Logs ocupam a área restante com rolagem interna.

## Elevation & Depth

Bordas de um pixel e mudanças de tom definem as superfícies em repouso. A barra superior usa fundo translúcido e desfoque de `16px`. As preferências de menor transparência ou maior contraste aplicam fundo opaco. Seletores abertos usam a sombra `0 11px 28px #0008`. Diálogos isolam o formulário com a camada `#000a` atrás dele.

## Shapes

As células quadradas do calendário usam raio de `3px`. Linhas selecionáveis e áreas de navegação usam `7px`, controles `8px` e menus `9px`. Os painéis de uso e rodízio usam `13px`, e os diálogos `15px`. Formas de mascote variam entre arredondada, gato e robô.

## Components

- **Navegação.** Abas com estado atual indicado por texto claro e fundo cinza com indicador de seleção. A barra lateral mostra ícones ao lado dos rótulos. Setas, Home e End percorrem as abas; cada aba tem um painel correspondente.
- **Gráficos.** SVG próprio em quatro formas: série temporal multi-linha com área para CPU e RAM em tempo real, barra segmentada para proporção por categoria/componente, colunas empilhadas para série diária e barras horizontais para índices de uso. A rampa de cinza organiza as séries. Use também traços, marcadores ou rótulos para distingui-las. Nenhum gráfico usa biblioteca externa.
- **Tabelas.** Cabeçalho fixo, algarismos tabulares e coluna de participação com barra fina. Linhas extensas rolam dentro do painel, nunca a página.
- **Botões e campos.** A ação principal tem preenchimento cinza claro. Alternativas usam fundo carvão, com fundo transparente nas ações de perfil. Os campos do diálogo têm contorno próprio e destacam o grupo em foco. Opções de mascote mostram prévias com seleção e foco visíveis.
- **Seletores.** A conexão tem prévia no botão e nas opções. O seletor menor troca a métrica do calendário. Listas usam seleção visível e controles por teclado.
- **Calendário.** Os dias têm cinco intensidades e nome acessível com data e total. Setas percorrem a grade e o rodapé exibe o detalhe do dia. A legenda mantém a ordem da escala em cada métrica.
- **Rodízio.** Contadores mostram requisições ativas, conexões com vaga e itens na fila. Até cinco conexões aparecem como botões com identidade, origem e estado textual. Pressionar novamente a conexão selecionada retorna a Todas as conexões. O foco acompanha a linha durante a atualização. A lista completa fica em Perfis.
- **Logs.** Hora, nível e descrição ficam em colunas. Os níveis usam rótulos textuais. O botão Pausar logs mantém estado pressionado enquanto a atualização estiver pausada.
- **Movimento.** A pressão reduz botões, seletores e linhas do Rodízio para `.98` em `140ms`. A troca de aba entra com `220ms` de opacidade e deslocamento de `6px`. O diálogo aparece em `180ms` com escala e opacidade. As barras de gráfico animam a largura em `320ms`. A preferência por movimento reduzido desativa essas transições, a animação do diálogo e a rolagem suave.

## Do's and Don'ts

### Do

- Identifique estados com rótulos e ícones. Mantenha contraste mínimo de 4,5:1 para texto comum e 3:1 para indicadores de foco.
- Mostre prévias em escolhas com resultado visual.
- Preserve o foco visível e a navegação por teclado.

### Don't

- Evite menus, botões e campos com a aparência padrão do navegador.
- Reserve as variações dos mascotes para as prévias de identidade.
