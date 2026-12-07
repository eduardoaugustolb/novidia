# NVIDIA Playground Proxy

Proxy local compatível com as APIs da OpenAI e da Anthropic, dirigido pelo Playwright e pelo NVIDIA Playground. A página oficial continua responsável pela autenticação e pela obtenção do token hCaptcha. O proxy substitui o corpo da requisição e encaminha a resposta em streaming.

> **Aviso:** este é um projeto experimental e não possui vínculo com a NVIDIA, a OpenAI ou a Anthropic. A interface do Playground pode mudar sem aviso. Use somente com uma conta autorizada e respeite os termos e os limites da plataforma.

## Recursos

- Endpoints compatíveis com OpenAI e Anthropic.
- Respostas em streaming com Server Sent Events.
- Conversão de mensagens, ferramentas e resultados de ferramentas.
- Fila global e limite de concorrência por modelo.
- Tentativas automáticas com backoff exponencial e suporte a `Retry-After`.
- Cancelamento da espera quando o cliente encerra a conexão.
- Sessões do Chromium isoladas por conta, com estado salvo localmente.

## Requisitos

- [Bun](https://bun.sh/) 1.4.2, a mesma versão usada no CI.
- Chromium instalado no sistema ou pelo Playwright (o fluxo headless usa o `chrome-headless-shell`).
- Conta com acesso ao [NVIDIA Playground](https://build.nvidia.com/).
- Terminal interativo para o primeiro login e para eventuais desafios de captcha.

## Instalação

```sh
git clone https://github.com/eduardoaugustolb/nvidia-playground.git
cd nvidia-playground
bun install --frozen-lockfile
bunx --bun playwright install chromium
```

Se já houver um Chromium no sistema, defina `CHROMIUM_PATH` com o caminho do executável quando necessário.

### Navegador

Os comandos `serve`, `worker` e `ask` usam Chromium sem janela por padrão, com o `chrome-headless-shell` do Playwright. Cada conta abre um `BrowserContext` isolado no mesmo processo compartilhado, com cookies, proxy e máscara de dispositivo próprios. Páginas pré-hidratadas ficam no pool para tirar a navegação do caminho crítico de cada geração.

O login interativo e o modo `--headed` abrem uma janela. Veja os tempos de carregamento, envio e rede no [benchmark do Playground com MiniMax](docs/benchmark-playground.md).

## Autenticação

Execute o login em um terminal interativo:

```sh
bun run playground login
```

Clique em **Login** no Chromium e conclua a autenticação da NVIDIA. A janela fecha assim que o Playground mostra o menu de perfil. A sessão fica salva em `.playground/storage-state.json` por padrão (ou em `.playground/accounts/<nome>/storage-state.json`). Perfis legados no subdiretório `nvidia-playground/` de cada conta são migrados automaticamente na primeira abertura. Use `PLAYGROUND_STATE_DIR` para mover o diretório de estado.

Nunca compartilhe esse arquivo nem o diretório legado. Eles contêm cookies e outros dados da sessão.

## Uso

Liste os modelos disponíveis:

```sh
bun run playground models
```

Modelos suportados:

| Modelo | Playground |
| --- | --- |
| `moonshotai/kimi-k3.1-pro` | `https://build.nvidia.com/moonshotai/kimi-k3_1-pro/playground` |
| `minimaxai/minimax-m3.1-flash` | `https://build.nvidia.com/minimaxai/minimax-m3.1-flash/playground` |
| `z-ai/glm-5.3-flash` | `https://build.nvidia.com/z-ai/glm-5-3-flash/playground` |
| `thinkingmachines/inkling-2-small` | `https://build.nvidia.com/thinkingmachines/inkling-2-small/playground` |

Use no cliente o identificador da coluna Modelo.

Faça uma pergunta diretamente:

```sh
bun run playground ask "Explique o que este projeto faz"
```

Para usar outro modelo, ferramentas ou uma janela visível:

```sh
bun run playground ask --model minimaxai/minimax-m3.1-flash --headed --tools "Seu prompt"
```

Inicie o servidor local:

```sh
bun run playground serve
```

O servidor escuta somente em `127.0.0.1` e utiliza a porta `8788` por padrão.

O mesmo comando `bun run playground serve` compila o dashboard com Vite e sobe um supervisor local na porta `8788` à frente do núcleo do proxy (`http://127.0.0.1:8788/`). Pelo painel você pode adicionar ou renovar uma sessão no Chromium local, validar o login, renomear ou remover perfis, personalizar um mascote por conta e reiniciar sem derrubar agentes em execução:

- **Reiniciar proxy + dashboard** (menu **Reiniciar** no topo ou `bun run playground restart` / `kill -USR2 <pid>`): valida os módulos e recompila o dashboard antes de tocar no tráfego; se tudo passar, espera as requisições já em andamento terminarem no núcleo antigo, segura novas requisições na porta local sem rejeitá-las, encerra por completo o Chromium/Playwright/SQLite antigos e encaminha as requisições seguradas para o novo núcleo.
- **Reiniciar só o dashboard** (`bun run playground restart --dashboard-only` ou pelo menu **Reiniciar**): recompila e recarrega a interface imediatamente a qualquer momento, sem esperar nem interromper gerações em curso.

Pelo terminal, com o proxy parado, use `bun run playground rename NOME_ATUAL NOVO_NOME`. A mudança preserva a sessão local e o mascote.

O painel registra gerações concluídas por dia, modelo e conexão. Use **Filtrar uso por conexão** para ver um perfil do Playground, uma chave NVIDIA ou o histórico anterior ao filtro. O total de tokens usa a contagem informada pelo provedor quando disponível. Histórico e mascotes ficam no arquivo local `.playground/dashboard.sqlite`.

A seção **Logs** consulta `GET /dashboard/logs` a cada dois segundos. Exibe até 150 operações recentes do processo atual, incluindo gerações, retentativas e mudanças de perfil. O log do painel não registra prompts, respostas nem valores de chaves.

### Telemetria local

O painel é dividido em abas — **Atividade**, **Configurações**, **Telemetria**, **Recursos**, **Ferramentas**, **Perfis**, **Modelos**, **Orquestrador**, **Visão**, **Benchmarks** e **Logs** — e cada uma cabe na tela, sem rolagem de página.

A aba **Telemetria** acompanha, por modelo: tokens consumidos (entrada), tokens gerados (saída), total, tokens por prompt, por tool, por skill e por MCP, além do tempo total de geração. A aba **Recursos** consulta `GET /dashboard/resources` a cada dois segundos e detalha CPU e RAM (PSS, RSS, memória privada, compartilhada e swap) tanto da máquina (incluindo uso por núcleo lógico) quanto da árvore do proxy separada por parte (Proxy HTTP em Bun, Driver Playwright, Chromium principal, Renderers/Abas, GPU e serviços de Rede/Armazenamento), além de histórico em tempo real e estado dos contextos por conta. A aba **Ferramentas** traz o índice de uso de tools e de MCPs (com os nomes), as skills carregadas e as execuções recentes com a duração de cada uma.

A telemetria é gravada localmente em `.playground/dashboard.sqlite`. Ela registra contagens, nomes de tools, skills e servidores MCP, e tempos. Os prompts, resultados de ferramentas e respostas trafegam pelo transporte NVIDIA selecionado para executar a geração.

A coleta usa três fontes:

1. **Números do provedor** (`usage`), quando o Playground ou a API da NVIDIA informam o consumo; são a base dos totais.
2. **Classificação da requisição**: nomes de tools (`mcp__servidor__ferramenta` vira servidor MCP, `skill__nome` vira skill), blocos de skill no prompt de sistema e o tamanho das definições e resultados de ferramentas. Quando o provedor não informa tokens, as categorias usam uma estimativa explícita.
3. **Tempo observado**: o proxy guarda a chamada feita pelo modelo e mede o tempo até o resultado chegar na requisição seguinte.

Clientes que conhecem o tempo real de execução podem reportá-lo ao proxy:

```sh
curl -X POST http://127.0.0.1:8788/dashboard/telemetry \
  -H 'content-type: application/json' \
  -d '{"events":[{"kind":"tool","name":"Read","model":"moonshotai/kimi-k3.1-pro","duration_ms":420,"tokens":900}]}'
```

`kind` aceita `tool`, `mcp` e `skill`. Os relatos entram no mesmo índice de uso e na lista de execuções, com a origem indicada como `cliente`.

### Endpoints

| Recurso | Endereço |
| --- | --- |
| OpenAI Chat Completions | `http://127.0.0.1:8788/v1/chat/completions` |
| Anthropic Messages | `http://127.0.0.1:8788/v1/messages` |
| Modelos disponíveis | `http://127.0.0.1:8788/v1/models` |
| Estado das contas | `http://127.0.0.1:8788/v1/accounts` |
| Telemetria do painel | `http://127.0.0.1:8788/dashboard/telemetry` |
| Sistema de visão | `http://127.0.0.1:8788/dashboard/vision` |
| Stream SSE da visão | `http://127.0.0.1:8788/dashboard/vision/stream` |
| Catálogo do Kimi Code | `http://127.0.0.1:8788/api.json` |

Cada entrada em `/v1/models` informa a janela em tokens no campo `context_length`, além de `parameters`, `input_modalities`, `output_modalities` e `supports_vision`, obtidos das especificações da página pública de detalhes do modelo no NVIDIA Build. Clientes com suporte a esse campo podem descobrir o limite automaticamente.

### Sistema de visão em modelos sem suporte nativo

Quando um pedido OpenAI (`/v1/chat/completions`) ou Anthropic (`/v1/messages`) contém blocos de imagem (`image_url`, `input_image` ou `image`) para um modelo sem visão nativa (detectado em `specifications.inputModalities` na página de detalhes da NVIDIA), o proxy traduz as imagens em descrições textuais de baixa latência antes de enviar o prompt ao modelo de destino. Modelos com visão nativa recebem imagens diretamente. Para o MiniMax M3.1 Flash, o proxy envia as oito imagens mais recentes e sinaliza as anteriores com marcadores de texto no pedido encaminhado. Imagens vindas de resultados de ferramentas são encaminhadas ao MiniMax em uma mensagem de usuário após o lote de resultados. A política `bridge` também permite confirmar manualmente a necessidade da ponte quando os metadados são inconclusivos.

- **Modelos de visão**: `google/paligemma` (`https://ai.api.nvidia.com/v1/vlm/google/paligemma`, via `NVIDIA_API_KEY*` para imagens inline de até 180.000 caracteres base64) e `nvidia/nemotron-3-nano-omni-30b-a3b-reasoning` (`https://integrate.api.nvidia.com/v1/chat/completions` e Playground `build.nvidia.com/nvidia/nemotron-3-nano-omni-30b-a3b-reasoning/playground`, para qualquer tamanho ou URL).
- **Rodízio por latência**: mede TTFT e duração EWMA por modelo de visão, escolhe o mais rápido na estratégia `fastest` (ou `balanced` / `round_robin`), realiza sondas periódicas, aplica circuit breaker e faz failover automático. Imagens repetidas em conversas multi-turno são reutilizadas em memória via cache TTL e deduplicação em voo.
- **Painel em tempo real**: a aba **Visão** recebe atualizações instantâneas por SSE (`GET /dashboard/vision/stream`) e permite ligar/desligar o sistema, alternar modelos no rodízio, editar política por modelo de destino (`auto`, `bridge`, `native`), ajustar timeouts/tokens/prompt e testar a latência. As configurações e métricas agregadas (sem armazenar payloads ou bytes das imagens) ficam em `.playground/dashboard.sqlite` (`vision_config` e `vision_outcomes`), e as imagens trafegam apenas pelos endpoints de visão NVIDIA selecionados.

Para poupar orçamento de saída, o GLM-5.3-Flash usa `reasoning_effort: "low"` desde a primeira chamada. Pedidos com `reasoning_effort: "none"` continuam com o raciocínio desligado. Se o GLM terminar com `length` sem texto nem ferramentas, o proxy tenta uma vez com um orçamento maior, até 32.768 tokens. No streaming, o início fica retido até chegar saída utilizável ou atingir dois milhões de caracteres, para que a tentativa sem resposta possa ser descartada.

O GLM-5.3-Flash usa um mínimo de 16.384 tokens de saída por padrão. O proxy envia o maior valor entre esse mínimo e o solicitado pelo harness. Use `--glm-min-output-tokens N` no comando `serve` para alterar o mínimo. O teto da NVIDIA continua valendo.

No Kimi Code, escolha **Custom registry (api.json)** ao adicionar o provedor e use `http://127.0.0.1:8788/api.json`. O catálogo lê os mesmos valores da NVIDIA e informa `limit.context` para cada modelo. O botão **Fetch model list** do formulário manual do Kimi Code preenche 256000 tokens em todas as linhas.

Também é possível importar pelo terminal com `kimi provider add http://127.0.0.1:8788/api.json`. Na primeira inicialização, se o Kimi Code atingir seu timeout, abra o endereço do catálogo e aguarde o JSON antes de repetir a importação.

Use `bun run playground --help` para ver os comandos ou `bun run playground login --help` para ver as opções de um comando.

Exemplo com a API da OpenAI:

```sh
curl http://127.0.0.1:8788/v1/chat/completions \
  -H 'Content-Type: application/json' \
  -d '{
    "model": "moonshotai/kimi-k3.1-pro",
    "messages": [{"role": "user", "content": "Olá"}],
    "stream": true
  }'
```

Exemplo com a API da Anthropic:

```sh
curl http://127.0.0.1:8788/v1/messages \
  -H 'Content-Type: application/json' \
  -d '{
    "model": "moonshotai/kimi-k3.1-pro",
    "max_tokens": 256,
    "messages": [{"role": "user", "content": "Olá"}],
    "stream": true
  }'
```

## Configuração

| Variável | Padrão | Finalidade |
| --- | --- | --- |
| `PLAYGROUND_PORT` | `8788` | Porta do servidor local |
| `PLAYGROUND_ACCOUNTS` | `default` | Perfis a usar, separados por vírgula |
| `PLAYGROUND_CONCURRENCY` | Maior entre `2` e o número de perfis | Concorrência global |
| `PLAYGROUND_MODEL_CONCURRENCY` | `1` | Concorrência por modelo |
| `PLAYGROUND_ACCOUNT_CONCURRENCY` | `1` com várias conexões | Gerações simultâneas por conta ou chave |
| `PLAYGROUND_WARM_PAGES` | `1` | Páginas ociosas mantidas aquecidas por contexto (`0` desativa); requisições simultâneas ainda abrem páginas próprias |
| `PLAYGROUND_WARM_POOL` | Maior entre `2` e `PLAYGROUND_WARM_PAGES` | Teto global de abas aquecidas somando todas as contas ativas no Chromium compartilhado |
| `PLAYGROUND_WARM_TTL` | `120000` | Tempo em ms que uma página ociosa permanece pronta antes de ser fechada |
| `PLAYGROUND_CONTEXT_IDLE_TTL` | `300000` | Tempo de inatividade em ms antes de persistir `storage-state.json` e fechar um contexto ocioso (`0` desativa) |
| `PLAYGROUND_FLIGHT_REUSE` | `30000` | Janela para reaproveitar uma geração recém-concluída com o mesmo pedido (`0` desativa) |
| `PLAYGROUND_FLIGHT_ABANDON` | `120000` | Tempo que uma geração continua viva depois que o cliente desconecta |
| `PLAYGROUND_RESTART_DRAIN_TIMEOUT` | `600000` | Tempo máximo em ms aguardando gerações em andamento antes de trocar o núcleo no reinício |
| `PLAYGROUND_KEYS_FILE` | `.playground/keys.env` | Arquivo `NOME=valor` com chaves da NVIDIA, lido no boot e na sincronização |
| `PLAYGROUND_GLM_STREAM_REASONING` | desligado | Libera o `reasoning_content` do GLM durante o streaming |
| `PLAYGROUND_QUEUE` | `16` | Quantidade máxima de requisições na fila |
| `PLAYGROUND_QUEUE_TIMEOUT` | `60000` | Espera máxima na fila, em milissegundos |
| `PLAYGROUND_FIRST_BYTE_TIMEOUT` | `300000` | Espera máxima pelos cabeçalhos da geração no upstream, em milissegundos |
| `PLAYGROUND_STALL_TIMEOUT` | `300000` | Intervalo máximo sem dados do upstream após os cabeçalhos, em milissegundos |
| `PLAYGROUND_DEVICE_MASK` | `on` | Máscara de dispositivo por conta (`off` desativa) |
| `PLAYGROUND_DEVICE_MASK_ROTATE` | `on` | Troca a máscara após stall local no Playground (`off` desativa) |
| `PLAYGROUND_PROXY` | — | Proxy usado por todas as sessões |
| `PLAYGROUND_PROXIES` | — | Lista de proxies separada por vírgula, distribuída entre as contas |
| `PLAYGROUND_PROXY_<CONTA>` | — | Proxy de uma conta ou chave específica (`PLAYGROUND_PROXY_EQUIPE_B`) |
| `PLAYGROUND_TIMEZONE` / `_<CONTA>` | Sorteado | Fuso da identidade, útil para casar com o IP do proxy |
| `PLAYGROUND_LOCALE` / `_<CONTA>` | Sorteado | Idioma da identidade (`pt-BR`, `en-US`) |
| `CHROMIUM_PATH` | Detecção automática | Caminho opcional do Chromium |
| `PLAYGROUND_STATE_DIR` | `.playground/` na raiz do projeto | Diretório opcional de estado, perfis e configurações |

Exemplo:

```sh
PLAYGROUND_CONCURRENCY=2 \
PLAYGROUND_MODEL_CONCURRENCY=1 \
PLAYGROUND_QUEUE=16 \
PLAYGROUND_QUEUE_TIMEOUT=60000 \
PLAYGROUND_PORT=8788 \
bun run playground serve
```

Aumentar `PLAYGROUND_MODEL_CONCURRENCY` pode elevar a frequência de respostas 429 e 529 e a invalidação de captcha. O padrão prioriza uma sessão estável.

Todas as contas do Playground rodam em um **único processo Chromium compartilhado**, cada uma no seu próprio `BrowserContext` isolado (cookies, storage, proxy e máscara de dispositivo independentes). O pool limita o total de abas aquecidas com `PLAYGROUND_WARM_POOL` e começa a preparar a próxima aba assim que o POST de geração é registrado. A página aquecida é redirecionada quando outro modelo é solicitado. Contextos sem uso são persistidos em `storage-state.json` e fechados após `PLAYGROUND_CONTEXT_IDLE_TTL`. Para manter mais páginas prontas no pool global, aumente `PLAYGROUND_WARM_POOL`. Para liberar memória mais cedo, reduza `PLAYGROUND_WARM_TTL` ou `PLAYGROUND_CONTEXT_IDLE_TTL`.

## Concorrência e limites

Para usar contas autorizadas, autentique cada uma em seu próprio perfil antes de iniciar o proxy. `default` corresponde ao perfil já usado pelo comando `login` sem opções.

```sh
bun run playground login --account equipe-a
bun run playground login --account equipe-b
bun run playground serve --all-accounts
```

Para selecionar perfis específicos, use `bun run playground serve --account default --account equipe-b`. As opções da CLI têm precedência sobre `PLAYGROUND_ACCOUNTS`.

Para combinar o Playground com a API oficial da NVIDIA, execute:

```sh
bun run playground serve --all-accounts --nvidia-api
```

O proxy lê `NVIDIA_API_KEY`, `NVIDIA_API_KEY_2` e outras variáveis no mesmo padrão, desde que exportadas. Cada chave distinta adiciona uma vaga ao rodízio para os modelos anunciados no catálogo da NVIDIA. Em `GET /v1/accounts` e no painel aparece só o nome da variável. O limite global de concorrência vale para os dois transportes. Quando ambas as origens estão habilitadas, o padrão prioriza os perfis do Playground e usa as chaves da API se nenhum perfil puder atender naquele momento.

### Sincronizar chaves em tempo de execução

Ao iniciar, a CLI imprime a configuração efetiva no terminal. Em `serve`, o resumo inclui navegador, contas, nomes das chaves carregadas e limites da fila. O dashboard mostra o mesmo estado na aba **Configurações**.

Em **Origens para novas requisições**, escolha somente chaves da API, somente perfis do Playground ou ambos. Quando ambos estão habilitados, **Prioridade de transporte** define a preferência. Com uma origem exclusiva, modelos indisponíveis nela retornam HTTP 503. A mudança vale para novas requisições assim que é aplicada e as gerações ativas seguem normalmente.

Os parâmetros ficam em `.playground/dashboard.sqlite`, e são lidos nas próximas execuções. Limites e prazos salvos substituem os padrões e as variáveis de ambiente correspondentes. Alterações na máscara de dispositivo aguardam as gerações ativas e trocam o núcleo pelo supervisor, que mantém a porta pública aberta. `ask` e `worker` também leem a preferência de máscara. O caminho das chaves e a porta pública são definidos na inicialização.

O botão **Sincronizar API keys** no painel relê as chaves sem reiniciar o proxy: adiciona as novas, troca as rotacionadas e retira do rodízio as que desapareceram. Gerações em andamento não são interrompidas — uma chave retirada deixa de receber trabalho na hora e só sai do estado quando a última geração dela termina.

Um processo não enxerga variáveis exportadas depois de iniciado. Por isso, além de `process.env`, a sincronização lê um arquivo de chaves, que tem precedência sobre o ambiente e pode ser editado a quente:

```sh
mkdir -p -m 700 .playground
cat > .playground/keys.env <<'EOF'
NVIDIA_API_KEY_3=nvapi-...
NVIDIA_API_KEY_4=nvapi-...
EOF
chmod 600 .playground/keys.env
```

O caminho padrão é `.playground/keys.env`; `PLAYGROUND_KEYS_FILE` aponta outro arquivo. Ele é lido no boot e em cada sincronização, então também serve para rotacionar o valor de uma chave mantendo o nome. Uma chave que falha na validação do catálogo (rede ou credencial inválida) continua configurada, apenas fora do rodízio até a próxima sincronização.

Para sair de uma conta, pare o proxy e execute `bun run playground logout --account equipe-b`. Isso apaga os cookies e demais dados do perfil local. Na próxima inicialização, `serve --all-accounts` deixa de incluir esse perfil. Use `login --account equipe-b` para autenticar novamente.

O rodízio ordena as conexões livres por modelo usando a taxa recente de sucesso, a latência até o primeiro evento e a velocidade de geração em tokens por segundo. Em **Mesma prioridade**, chaves e perfis concorrem no mesmo ranking. Nas outras opções, o ranking é aplicado dentro de cada grupo, respeitando a preferência de transporte e a disponibilidade. O proxy volta a amostrar conexões pouco usadas para detectar mudanças de desempenho. O histórico de roteamento fica em memória.

Com vários perfis, o limite padrão é de uma geração por conexão. Para renovar uma sessão, pare o proxy e rode `login --account NOME` novamente.

Para deixar uma conta conduzir mais de uma geração ao mesmo tempo, defina `PLAYGROUND_ACCOUNT_CONCURRENCY` e ajuste os dois limites que a contêm:

```sh
PLAYGROUND_CONCURRENCY=6 \
PLAYGROUND_MODEL_CONCURRENCY=2 \
PLAYGROUND_ACCOUNT_CONCURRENCY=2 \
bun run playground serve --all-accounts --nvidia-api
```

O total de vagas é o menor entre `PLAYGROUND_CONCURRENCY` e contas × `PLAYGROUND_ACCOUNT_CONCURRENCY`; uma geração por modelo em cada conta continua valendo por `PLAYGROUND_MODEL_CONCURRENCY`. Cada requisição usa a sua própria página, então o gargalo real passa a ser a fila da NVIDIA, não o proxy. O padrão (`1`) mantém o comportamento conservador.

Um 429 ou 529 coloca em cooldown a conexão atingida, seja ela um perfil do Playground ou uma chave da API. As demais conexões elegíveis podem continuar atendendo.

### Gerações compartilhadas

A primeira resposta costuma demorar dezenas de segundos por causa da fila da NVIDIA. Se o cliente desiste antes disso (timeout do harness, por exemplo) e repete o mesmo pedido, a segunda tentativa não abre outra geração: ela se pendura na que já está em voo e recebe o mesmo resultado. Quando o cliente desconecta sozinho, a geração continua por `PLAYGROUND_FLIGHT_ABANDON` ms; se ninguém voltar nesse intervalo, ela é cancelada.

Depois de concluída, a geração fica disponível por `PLAYGROUND_FLIGHT_REUSE` ms para um pedido idêntico (mesmo modelo e mesmo corpo). Isso resolve o caso clássico em que o cliente estoura o timeout, a resposta chega segundos depois e a retentativa recomeçaria do fim da fila. Defina `0` para desativar e sempre gerar de novo; os dois valores só olham para pedidos com o mesmo corpo, então não há cache entre prompts diferentes.

### Roteamento por latência

Dentro do mesmo transporte, o proxy mede o tempo até o primeiro evento de cada conta e manda o próximo pedido para a mais rápida, com exploração ocasional para não abandonar uma conexão nova. O valor aparece em `GET /v1/accounts` como `latency_ms` e não é persistido — reinicia com o processo.

Consulte `GET /v1/accounts` para listar os perfis configurados no processo atual. Cada conta informa se tem vaga para pelo menos um modelo (`available`), quantas requisições estão em andamento (`in_flight`), o tempo até o primeiro evento medido (`latency_ms`) e o estado do Chromium (`browser`). A resposta também inclui o tamanho da fila (`queued`), o tempo restante de cooldown (`cooldown_ms`) e quantas gerações estão em voo (`flights`). A consulta mede o estado local do proxy e não valida a sessão na NVIDIA.

O proxy não aplica atraso fixo entre requisições. Os limites evitam que vários clientes criem páginas e tokens de captcha ao mesmo tempo. Respostas 429 e 529 acionam um cooldown exponencial compartilhado, com jitter e respeito ao cabeçalho `Retry-After`. Páginas pré-hidratadas são reabastecidas em segundo plano para reduzir o custo fixo de cada geração.

## Máscara de dispositivo e IP

Cada conta (perfil do Chromium) e cada chave `NVIDIA_API_KEY*` recebe uma identidade de dispositivo derivada do próprio nome. A identidade é estável entre reinícios, mas contas diferentes parecem máquinas diferentes:

- user agent, plataforma, idioma e `Accept-Language` coerentes entre si;
- tela, viewport, densidade de pixels, threads e memória;
- fuso horário, localização geográfica e esquema de cores;
- fornecedor e modelo da GPU expostos pelo WebGL e pelos Client Hints;
- `navigator.webdriver` desligado e automação do Chromium oculta;
- WebRTC restrito a tráfego proxiado, para não vazar o IP local.

O IP muda com um proxy. Configure um endereço por conta:

```sh
set -x PLAYGROUND_PROXY_EQUIPE_B http://usuario:senha@proxy.exemplo:8080
bun run playground serve --all-accounts --nvidia-api
```

Também é possível usar um proxy único (`PLAYGROUND_PROXY`) ou uma lista (`PLAYGROUND_PROXIES`) distribuída de forma estável entre contas diferentes. Aceita `http://`, `https://`, `socks5://` e `host:porta`. Para o fuso e o idioma acompanharem a região do proxy, defina `PLAYGROUND_TIMEZONE` e `PLAYGROUND_LOCALE` (ou a variante `_<CONTA>`). Use `PLAYGROUND_DEVICE_MASK=off` para manter apenas o proxy e a proteção de WebRTC. A máscara não altera cookies, sessão autenticada nem o conteúdo enviado ao Playground.

### Recuperação de falhas

Após um 503 ou 504 do upstream, o proxy pode tentar uma vez pelo outro transporte se ainda não enviou conteúdo ao cliente. Duas dessas falhas do mesmo modelo em até 15 s suspendem novos envios por 15 s. Depois, uma geração de teste confirma a recuperação. O orquestrador pode recorrer a outro modelo habilitado. Para um 429, o cooldown vale para a conexão atingida e respeita o `Retry-After`.

Dentro da prioridade de transporte configurada, o proxy mede cada conexão por modelo. Após a primeira observação, ele favorece a maior razão entre sucesso recente e latência até o primeiro evento. As medições ficam em memória.

A troca automática de máscara se aplica a stalls locais no Playground. Use `PLAYGROUND_DEVICE_MASK_ROTATE=off` ou o controle em **Configurações** para desativá-la. Contas com gerações simultâneas só trocam o contexto quando a última geração em voo termina.

## Privacidade e segurança

- O proxy não exige uma chave de API local e não deve ser exposto à internet.
- Prompts, resultados de ferramentas e respostas passam pelo NVIDIA Playground ou pela API da NVIDIA, conforme a origem usada.
- Proteja o diretório de estado configurado em `PLAYGROUND_STATE_DIR` (por padrão, `.playground/`). Ele pode conter cookies, IndexedDB, chaves e histórico local. Mantenha-o fora do Git.
- Capturas de diagnóstico podem conter dados da página e devem ser revisadas antes de qualquer compartilhamento.

Consulte [SECURITY.md](SECURITY.md) para relatar vulnerabilidades.

## Testes

Execute os mesmos checks do CI:

```sh
bun run quality
```

Para validar apenas a documentação, rode `bun run quality:docs`.

## Extensão de navegador

A viabilidade e as limitações de usar o navegador principal estão documentadas em [docs/extensao-navegador.md](docs/extensao-navegador.md). Nenhuma extensão é instalada ou carregada por este projeto.

## Contribuição

Leia [CONTRIBUTING.md](CONTRIBUTING.md) e [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md). As mudanças relevantes devem ser registradas em [CHANGELOG.md](CHANGELOG.md).

## Licença

Distribuído sob a licença MIT. Consulte [LICENSE](LICENSE).
