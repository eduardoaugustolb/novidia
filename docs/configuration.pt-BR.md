# Configuração, Contas, Chaves e Rede

<sub><a href="configuration.md">English</a> · <b>Português (BR)</b></sub>

Esta página lista todas as variáveis de ambiente verificadas no código, o gerenciamento multi-conta, a sincronização a quente de chaves da NVIDIA, o compartilhamento de gerações em voo e as máscaras de dispositivo/IP.

## Variáveis de ambiente

### Proxy, Pool de Navegador e Limites

| Variável | Padrão | Finalidade |
| --- | --- | --- |
| `PLAYGROUND_PORT` | `8788` | Porta do servidor local em `127.0.0.1` |
| `PLAYGROUND_STATE_DIR` | `.playground/` | Diretório de estado, perfis, chaves e `dashboard.sqlite` |
| `PLAYGROUND_ACCOUNTS` | Todos os perfis locais | Perfis a carregar no `serve`, separados por vírgula |
| `PLAYGROUND_CONCURRENCY` | Máx. entre `2` e nº de perfis | Concorrência global entre conexões |
| `PLAYGROUND_MODEL_CONCURRENCY` | `1` | Concorrência por modelo em cada conexão |
| `PLAYGROUND_ACCOUNT_CONCURRENCY` | `1` com várias conexões | Gerações simultâneas por conta ou chave |
| `PLAYGROUND_WARM_PAGES` | `1` (`0`–`6`) | Páginas ociosas pré-hidratadas por contexto (`0` desativa) |
| `PLAYGROUND_WARM_POOL` | `-1` (auto, máx. `16`) | Teto global de abas aquecidas no Chromium compartilhado (`-1` = máx. entre `2` e `PLAYGROUND_WARM_PAGES`) |
| `PLAYGROUND_WARM_TTL` | `120000` | Tempo em ms que uma aba aquecida ociosa permanece pronta |
| `PLAYGROUND_CONTEXT_IDLE_TTL` | `300000` | Tempo em ms antes de salvar `storage-state.json` e fechar contexto ocioso |
| `PLAYGROUND_FLIGHT_REUSE` | `30000` | Janela em ms para reaproveitar geração recém-concluída idêntica (`0` desativa) |
| `PLAYGROUND_FLIGHT_ABANDON` | `120000` | Tempo em ms que uma geração continua ativa após desconexão do cliente |
| `PLAYGROUND_RESTART_DRAIN_TIMEOUT` | `600000` | Tempo máximo em ms aguardando gerações em voo durante `restart` |
| `PLAYGROUND_KEYS_FILE` | `.playground/keys.env` | Arquivo `NOME=valor` com chaves NVIDIA lido no boot e na sincronização |
| `PLAYGROUND_GLM_STREAM_REASONING` | desligado | Libera `reasoning_content` do GLM durante o streaming |
| `PLAYGROUND_QUEUE` | `16` | Quantidade máxima de requisições aguardando na fila |
| `PLAYGROUND_QUEUE_TIMEOUT` | `60000` | Espera máxima na fila, em ms |
| `PLAYGROUND_FIRST_BYTE_TIMEOUT` | `300000` | Espera máxima pelos cabeçalhos da geração no upstream, em ms |
| `PLAYGROUND_STALL_TIMEOUT` | `300000` | Intervalo máximo sem dados do upstream após cabeçalhos, em ms |
| `PLAYGROUND_BLOCK_NOISE` | ativo | Controle do filtro de requisições de ruído no Playground |
| `PLAYGROUND_SLIM_ASSETS` | ativo | Controle de redução de assets pesados no Playground |
| `CHROMIUM_PATH` | Detecção automática | Caminho opcional para executável do Chromium |

### Máscara de dispositivo e Proxies de saída

| Variável | Padrão | Finalidade |
| --- | --- | --- |
| `PLAYGROUND_DEVICE_MASK` | `on` | Máscara de dispositivo por conta (`off` desativa) |
| `PLAYGROUND_DEVICE_MASK_ROTATE` | `on` | Troca a máscara após stall local no Playground (`off` desativa) |
| `PLAYGROUND_PROXY` | — | Proxy único (`http://`, `https://`, `socks5://` ou `host:porta`) |
| `PLAYGROUND_PROXIES` | — | Lista de proxies separada por vírgula distribuída entre contas |
| `PLAYGROUND_PROXY_<CONTA>` | — | Proxy específico por conta ou chave (ex.: `PLAYGROUND_PROXY_EQUIPE_B`) |
| `PLAYGROUND_TIMEZONE` / `_<CONTA>` | Sorteado | Fuso horário da identidade para alinhar com o IP do proxy |
| `PLAYGROUND_LOCALE` / `_<CONTA>` | Sorteado | Idioma da identidade (`pt-BR`, `en-US`) |

### Backend Unificado, CLI e Harness Rust

| Variável | Padrão | Finalidade |
| --- | --- | --- |
| `IVVO_HOME` | `~/.ivvo` (ou `$XDG_STATE_HOME/ivvo` na CLI Rust) | Diretório de `backend.json`, `host.json`, `projects.json`, sessões e spills |
| `IVVO_BACKEND_URL` / `PLAYGROUND_ORIGIN` | `http://127.0.0.1:8788` | URL do backend unificado usada pela CLI TUI |
| `IVVO_HOST_URL` | — | URL explícita de um `ivvo-host` em execução |
| `IVVO_HOST_TOKEN` | — | Token de autenticação do host Rust |
| `IVVO_HOST_BIN` | Autodetectado em `desktop/target/` ou `PATH` | Caminho explícito do binário `ivvo-app` ou `ivvo` |
| `IVVO_MODEL` | `moonshotai/kimi-k3.1-pro` | Modelo padrão repassado pelo script [`run-app.sh`](../run-app.sh) |
| `IVVO_COAUTHOR_NAME` | `Ivvo` | Nome exibido no trailer automático `Co-authored-by` em commits (hook git e middleware do harness) |
| `IVVO_COAUTHOR_EMAIL` | `ivvo@eduardoaugusto.work` | Email usado no trailer `Co-authored-by` |
| `IVVO_COAUTHOR_MODE` | `append` | `append` (preserva outros coautores e atualiza o Ivvo no lugar) ou `replace` (substitui linhas `Co-authored-by` existentes) |
| `IVVO_NO_COAUTHOR` | não definido | Defina como `1` (ou `IVVO_COAUTHOR=0`) para desativar a coautoria automática do Ivvo |
| `NVIDIA_API_KEY`, `NVIDIA_API_KEY_2`, ... | — | Chaves da API oficial da NVIDIA carregadas com `--nvidia-api` |

> Limites e preferências alterados pela aba **Configurações** do dashboard são salvos em `.playground/dashboard.sqlite` e têm precedência sobre os padrões e variáveis de ambiente nas inicializações seguintes. A porta pública e `PLAYGROUND_KEYS_FILE` são definidas na inicialização.

Exemplo de inicialização com limites customizados:

```sh
PLAYGROUND_CONCURRENCY=6 \
PLAYGROUND_MODEL_CONCURRENCY=2 \
PLAYGROUND_ACCOUNT_CONCURRENCY=2 \
PLAYGROUND_PORT=8788 \
bun run playground serve --all-accounts --nvidia-api
```

Aumentar `PLAYGROUND_MODEL_CONCURRENCY` pode elevar a frequência de respostas `429` e `529` e invalidar captchas. O padrão (`1`) prioriza estabilidade.

## Configuração do harness por usuário e projeto

A CLI e o Desktop leem a configuração pelo mesmo host Rust. Em uma instalação padrão, `~/.agents` e `~/.ivvo` são globais. `<workspace>/.agents` e `<workspace>/.ivvo` valem para as sessões daquele workspace. Um `IVVO_HOME` personalizado usa esse diretório e a pasta `.agents` vizinha para isolar o teste ou a instalação.

| Entrada | Comportamento |
| --- | --- |
| `skills/<nome>/SKILL.md` ou `skills/<nome>.md` | Inclui a skill no catálogo. Em colisões, a versão do projeto prevalece. |
| `mcp.json` ou `mcp.yaml` | Configura servidores MCP. A versão do projeto prevalece para um servidor com o mesmo nome. Reinicie o host para recarregar as conexões do workspace inicial. |
| `hooks.json` | Carrega `preTool`, `postTool` e `onStop` globais e depois os do projeto. |
| `AGENTS.md` | Inclui instruções do diretório no contexto do agente. |

No mesmo escopo, `.ivvo` prevalece sobre `.agents` para nomes duplicados de skills e servidores MCP. A leitura de `.dsh/skills` e `.mcp.json` na raiz do projeto segue disponível. Hooks e servidores MCP do tipo stdio podem executar comandos locais. Use configurações de projetos que você confia.

## Multi-conta e ciclo de vida de perfis

Autentique cada perfil antes de subir o servidor:

```sh
bun run playground login --account equipe-a
bun run playground login --account equipe-b
bun run playground serve --all-accounts
```

Para selecionar um subconjunto específico de contas (precede `PLAYGROUND_ACCOUNTS`):

```sh
bun run playground serve --account default --account equipe-b
```

Renomear ou remover uma sessão local (com o proxy parado):

```sh
bun run playground rename equipe-b equipe-c
bun run playground logout --account equipe-c
```

O comando `rename` preserva cookies, `storage-state.json`, o fluxo de login, o email e o mascote no SQLite. O comando `logout` apaga os cookies, o fluxo de login, o email e os dados locais do perfil selecionado. Você também pode adicionar, validar, renomear, remover e personalizar mascotes pela aba **Perfis** do dashboard.

### Login assistido e reprodução automática

O primeiro `login` de uma conta abre o Chromium e grava as ações do usuário em `<conta>/login-flow.json`. As renovações seguintes tentam reproduzir esse fluxo sem interação; se a página mudar e a reprodução falhar, o login assistido abre sozinho e regrava o fluxo. Use `--record` para ignorar o fluxo atual e gravar um novo a partir de uma sessão limpa.

O email da conta é lido do cookie `__ngc_ui` (com fallback para o `localStorage` do Playground) e gravado em `<conta>/account.json`. Ele aparece somente na aba **Perfis**, ao lado do nome da conta, e nunca é enviado a um transporte NVIDIA.

> **Privacidade:** `login-flow.json` contém os valores digitados na gravação, inclusive a senha quando ela foi digitada. `login-flow.json`, `account.json`, `storage-state.json` e `keys.env` ficam com modo `0600` e não devem ser compartilhados nem versionados.

## Sincronização a quente de API Keys

Ao iniciar com `serve`, o Ivvo lê `NVIDIA_API_KEY`, `NVIDIA_API_KEY_2`, etc. do ambiente e também do arquivo apontado por `PLAYGROUND_KEYS_FILE` (padrão `.playground/keys.env`, que tem precedência e pode ser editado sem reiniciar o servidor). O painel controla quais origens atendem novas requisições, e a seleção é preservada após reiniciar. Defina `IVVO_BACKEND_NVIDIA_API=0` para desativar a carga automática de chaves. Use `--nvidia-api` para solicitá-la explicitamente.

```sh
mkdir -p -m 700 .playground
cat > .playground/keys.env <<'EOF'
NVIDIA_API_KEY_3=nvapi-...
NVIDIA_API_KEY_4=nvapi-...
EOF
chmod 600 .playground/keys.env
```

Ao clicar em **Sincronizar API keys** no painel (ou enviar `POST /dashboard/accounts` com `{"action":"sync"}`), o backend relê o arquivo e o ambiente: adiciona chaves novas, atualiza chaves rotacionadas e retira as removidas sem interromper gerações em andamento (uma chave removida só sai do pool após concluir sua última requisição ativa).

Em **Origens para novas requisições** (`transportMode`) e **Prioridade de transporte** (`priority`), você escolhe usar somente perfis do Playground, somente chaves da API ou ambos (com preferência para Playground, API NVIDIA ou mesma prioridade).

## Gerações compartilhadas (In-Flight Reuse)

Como a fila da NVIDIA no Playground pode demorar dezenas de segundos antes do primeiro evento, o proxy deduplica pedidos idênticos (`backend/src/proxy/flights.rs`):

- Se o cliente estourar o timeout e repetir exatamente o mesmo pedido (mesmo modelo e corpo), a segunda tentativa se conecta à geração já em voo sem abrir uma nova página nem voltar ao fim da fila.
- Se todos os clientes desconectarem, a geração continua viva por `PLAYGROUND_FLIGHT_ABANDON` ms (`120.000` ms por padrão) antes de ser cancelada.
- Após concluída, a resposta permanece disponível por `PLAYGROUND_FLIGHT_REUSE` ms (`30.000` ms por padrão; `0` desativa) para retentativas idênticas.

## Máscara de dispositivo, proxies e recuperação de falhas

Cada conta do Playground e cada chave `NVIDIA_API_KEY*` recebe uma identidade determinística derivada do seu nome, coerente entre user agent, plataforma, idioma, `Accept-Language`, tela, viewport, DPR, núcleos/RAM, fuso horário, WebGL/Client Hints, `navigator.webdriver` oculto e WebRTC restrito a tráfego proxiado.

- **Proxy por conta:** defina `PLAYGROUND_PROXY_<CONTA>` (ex.: `PLAYGROUND_PROXY_EQUIPE_B=http://usuario:senha@proxy.exemplo:8080`), `PLAYGROUND_PROXY` ou `PLAYGROUND_PROXIES`.
- **Cooldown de 429/529:** coloca apenas a conexão atingida em cooldown exponencial com jitter e respeito ao cabeçalho `Retry-After`, permitindo que os demais perfis e chaves continuem atendendo.
- **Falha 503/504:** se ainda não houve conteúdo enviado ao cliente, o proxy tenta uma vez no transporte alternativo. Duas falhas desse tipo no mesmo modelo em até `15 s` pausam novos envios por `15 s` até uma geração de teste confirmar recuperação. Ao receber HTTP 503 da origem antes de enviar conteúdo, o Kimi repete na mesma conexão até cinco vezes, com no máximo cinco segundos de espera acumulada. O 503 final conta para o circuito do modelo.
- **Troca automática de máscara:** após stall local no Playground, o contexto é fechado após persistir a sessão e reaberto com outra variante de identidade (desative com `PLAYGROUND_DEVICE_MASK_ROTATE=off`).
