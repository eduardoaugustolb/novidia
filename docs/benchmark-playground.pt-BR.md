# Benchmark do NVIDIA Playground com MiniMax

<sub><a href="benchmark-playground.md">English</a> · <b>Português (BR)</b></sub>

**3 de dezembro de 2026 · `minimaxai/minimax-m3.1-flash`**

Na captura detalhada com Chromium e janela, o `ask` esperou **16,73 s** pelo botão **Tools**, apesar de executar sem `--tools`. Do início do preenchimento até a conclusão do clique em **Send** foram **1,24 s**. O POST de geração apareceu **8,33 s** depois do clique nessa captura.

## Metodologia

Foram feitas capturas com a mesma sessão autenticada e o mesmo prompt, `Quanto é 2 + 2?`, usando Bun 1.4.2 e Playwright 1.64.1. Cada captura abriu um novo contexto e navegou diretamente para o MiniMax. Uma captura com janela detalhou as esperas por elementos. O arquivo da sessão permaneceu idêntico ao final de cada captura.

A medição usou as mesmas funções de abertura de sessão e envio da CLI. Um relógio monotônico no Bun registrou os marcos de automação e os eventos de requisição, resposta, falha e navegação emitidos pelo Playwright. Navigation Timing e Paint Timing forneceram os tempos reportados pela página. O CDP foi habilitado para observar os primeiros bytes do corpo e o fim da resposta. A coleta foi encerrada até 35 s após o clique, sem repetir automaticamente o POST.

Os comandos equivalentes para reproduzir os modos de execução são os seguintes. Eles executam a pergunta normalmente. As tabelas foram obtidas com a instrumentação descrita acima.

```sh
bun run playground ask --account SUA_CONTA --headed --model minimaxai/minimax-m3.1-flash "Quanto é 2 + 2?"
bun run playground ask --account SUA_CONTA --model minimaxai/minimax-m3.1-flash "Quanto é 2 + 2?"
```

## Tempos por etapa

| Etapa | Chromium com janela | Chromium headless |
| --- | ---: | ---: |
| Início da medição até o contexto pronto | 4,35 s | 1,33 s |
| Navegação até o primeiro byte do documento, segundo a página | 1,09 s | 1,16 s |
| Navegação até a primeira pintura | 2,16 s | 2,26 s |
| Navegação até `DOMContentLoaded` | 2,59 s | 3,04 s |
| Navegação até `load` | 3,79 s | 5,19 s |
| Navegação até confirmação da sessão | 3,01 s | 4,34 s |
| Sessão confirmada até início do preenchimento | 17,07 s | 25,59 s |
| Preenchimento até conclusão do clique | 1,17 s | 1,47 s |
| Conclusão do clique até POST de geração | 10,22 s | 2,06 s |

O documento principal retornou HTTP 200 nos dois modos, com aproximadamente 80 kB transferidos. Cada captura registrou uma resposta de documento principal e uma navegação adicional no frame principal. A captura com janela registrou essa navegação adicional para o mesmo endereço, sem outra resposta de documento principal. A causa da piscada visual ficou em aberto.

### Captura detalhada com janela

| Espera ou ação | Tempo |
| --- | ---: |
| Botão com `aria-controls="tools-side-panel"` entrar no DOM | 16,73 s |
| Aviso de uso ficar oculto | 0,17 s |
| Aviso de privacidade ficar oculto | 0,06 s |
| Preencher o campo e conferir o valor | 0,59 s |
| Clicar em **Send** | 0,65 s |
| Clique concluído até o POST de geração | 8,33 s |

A exportação da sessão levou entre **1,09 s e 1,20 s** nas duas capturas com janela. A CLI já faz a gravação depois da tentativa de geração.

## Requisições observadas

| Métrica | Chromium com janela | Chromium headless |
| --- | ---: | ---: |
| Requisições totais | 252 | 269 |
| Hosts | 41 | 41 |
| Scripts | 92 | 94 |
| Requisições `fetch`/`xhr` | 76 | 91 |
| Falhas de rede reportadas | 12 | 12 |
| Respostas HTTP 4xx | 1 | 1 |
| Respostas HTTP 5xx | 0 | 0 |
| POSTs de geração observados | 1 | 1 |

As contagens incluem recursos carregados pelo site e pelos frames até o fim da janela de captura. Nenhuma captura recebeu cabeçalhos do POST de geração dentro do prazo observado, então não foi possível medir o primeiro byte do stream, o primeiro token ou o tempo de geração completa.

## Limites da comparação

São amostras individuais, com duas execuções no modo com janela. O benchmark não inclui uso manual do site, consumo de CPU ou memória e não valida a meta de redução de consumo em 5×. A diferença na contagem de requisições indica o que o Playwright observou em cada execução.

## Aba fria e aba pronta

Uma segunda medição usou Chromium headless, a mesma sessão autenticada e o mesmo prompt. A ordem foi fria, pronta, pronta, fria. Na aba fria, a contagem começou antes da abertura do contexto. Na aba pronta, começou depois de o navegador abrir o modelo e mostrar o perfil e o botão Tools. O preparo feito antes do pedido levou 22,98 s e 25,69 s.

| Até o início do POST | Rodada 1 | Rodada 2 | Média |
| --- | ---: | ---: | ---: |
| Aba fria | 34,59 s | 37,02 s | 35,81 s |
| Aba pronta | 13,45 s | 11,85 s | 12,65 s |

Todos os POSTs receberam HTTP 200. O tempo médio até os cabeçalhos foi de 38,13 s na aba fria e 15,09 s na aba pronta. O ensaio mediu a aba preparada diretamente, com o mesmo fluxo de envio usado pelo proxy. Um teste local separado verifica se o pool começa a preparar a próxima aba antes de o POST em andamento receber os cabeçalhos.
