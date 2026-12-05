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
- Perfil dedicado do Chromium, mantido fora do diretório do projeto.

## Requisitos

- [Bun](https://bun.sh/) 1.4.2, a mesma versão usada no CI.
- Chromium instalado no sistema ou pelo Playwright.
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

## Autenticação

Execute o login em um terminal interativo:

```sh
bun run playground login
```

Clique em **Login** no Chromium e conclua a autenticação da NVIDIA. A janela fecha assim que o Playground mostra o menu de perfil. O perfil fica em `~/.local/state/distill-llm/nvidia-playground` por padrão, ou no diretório equivalente definido por `XDG_STATE_HOME`.

Nunca compartilhe esse diretório. Ele pode conter cookies e outros dados da sessão.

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

O identificador enviado pelo cliente é o mesmo usado pelo upstream; apenas o endereço da página troca os pontos por hífens.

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

O mesmo comando `bun run playground serve` compila o dashboard com Vite e serve a interface em `http://127.0.0.1:8788/`. Pelo painel você pode adicionar ou renovar uma sessão no Chromium local, validar o login, renomear ou remover perfis e personalizar um mascote por conta. Renomear ou remover um perfil carregado exige que ele esteja livre de requisições.

Pelo terminal, com o proxy parado, use `bun run playground rename NOME_ATUAL NOVO_NOME`. A mudança preserva a sessão local e o mascote.

O painel registra gerações concluídas por dia, modelo e conexão. Use **Filtrar uso por conexão** para ver um perfil do Playground, uma chave NVIDIA ou o histórico anterior ao filtro. O total de tokens usa a contagem informada pelo provedor quando disponível. Histórico e mascotes ficam no arquivo local `distill-llm/dashboard.sqlite` dentro de `XDG_STATE_HOME` ou `~/.local/state`.

A seção **Logs** consulta `GET /dashboard/logs` a cada dois segundos. Exibe até 150 operações recentes do processo atual, incluindo gerações, retentativas e mudanças de perfil. O log do painel não registra prompts, respostas nem valores de chaves.

### Endpoints

| Recurso | Endereço |
| --- | --- |
| OpenAI Chat Completions | `http://127.0.0.1:8788/v1/chat/completions` |
| Anthropic Messages | `http://127.0.0.1:8788/v1/messages` |
| Modelos disponíveis | `http://127.0.0.1:8788/v1/models` |
| Estado das contas | `http://127.0.0.1:8788/v1/accounts` |
| Catálogo do Kimi Code | `http://127.0.0.1:8788/api.json` |

Cada entrada em `/v1/models` informa a janela em tokens no campo `context_length`, obtido das especificações da página pública do modelo no NVIDIA Build. Clientes com suporte a esse campo podem descobrir o limite automaticamente.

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
| `PLAYGROUND_MODEL_CONCURRENCY` | `1` | Concorrência por modelo no modo de perfil único |
| `PLAYGROUND_QUEUE` | `16` | Quantidade máxima de requisições na fila |
| `PLAYGROUND_QUEUE_TIMEOUT` | `60000` | Espera máxima na fila, em milissegundos |
| `PLAYGROUND_FIRST_BYTE_TIMEOUT` | `300000` | Espera máxima pelos cabeçalhos da geração no upstream, em milissegundos |
| `PLAYGROUND_STALL_TIMEOUT` | `300000` | Intervalo máximo sem dados do upstream após os cabeçalhos, em milissegundos |
| `CHROMIUM_PATH` | Detecção automática | Caminho opcional do Chromium |
| `XDG_STATE_HOME` | `~/.local/state` | Diretório base para o perfil e o estado local |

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

## Concorrência e limites

Para usar contas autorizadas, autentique cada uma em seu próprio perfil antes de iniciar o proxy. `default` corresponde ao perfil já usado pelo comando `login` sem opções.

```sh
bun run playground login --account equipe-a
bun run playground login --account equipe-b
bun run playground serve --all-accounts
```

Para selecionar perfis específicos, use `bun run playground serve --account default --account equipe-b`. As opções da CLI têm precedência sobre `PLAYGROUND_ACCOUNTS`.

Para combinar o Playground com a API oficial da NVIDIA, execute no Fish:

```sh
bun run playground serve --all-accounts --nvidia-api
```

O proxy lê `NVIDIA_API_KEY`, `NVIDIA_API_KEY_2` e outras variáveis no mesmo padrão, desde que exportadas. Cada chave distinta adiciona uma vaga ao rodízio para os modelos anunciados no catálogo da NVIDIA. Em `GET /v1/accounts` e no painel aparece só o nome da variável. A concorrência global e o cooldown são compartilhados entre os dois transportes.

Para sair de uma conta, pare o proxy e execute `bun run playground logout --account equipe-b`. Isso apaga os cookies e demais dados do perfil local. Na próxima inicialização, `serve --all-accounts` deixa de incluir esse perfil. Use `login --account equipe-b` para autenticar novamente.

Com vários perfis, o proxy roda uma geração por conta, em rodízio entre as contas livres. Cada geração e suas retentativas usam a mesma sessão persistente do Chromium. Para renovar uma sessão, pare o proxy e rode `login --account NOME` novamente.

Consulte `GET /v1/accounts` para listar os perfis configurados no processo atual. Cada conta informa se tem vaga para pelo menos um modelo (`available`), quantas requisições estão em andamento (`in_flight`) e o estado do Chromium (`browser`). A resposta também inclui o tamanho da fila (`queued`) e o tempo restante de cooldown (`cooldown_ms`). A consulta mede o estado local do proxy e não valida a sessão na NVIDIA.

O proxy não aplica atraso fixo entre requisições. Os limites evitam que vários clientes criem páginas e tokens de captcha ao mesmo tempo. Respostas 429 e 529 acionam um cooldown exponencial compartilhado, com jitter e respeito ao cabeçalho `Retry-After`. Páginas pré-hidratadas são reabastecidas em segundo plano para reduzir o custo fixo de cada geração.

## Privacidade e segurança

- O proxy não exige uma chave de API local e não deve ser exposto à internet.
- Prompts e respostas passam pelo NVIDIA Playground e estão sujeitos às políticas desse serviço.
- O perfil do Chromium contém dados sensíveis de autenticação e não deve ser versionado ou enviado a terceiros.
- Capturas de diagnóstico podem conter dados da página e devem ser revisadas antes de qualquer compartilhamento.

Consulte [SECURITY.md](SECURITY.md) para relatar vulnerabilidades.

## Testes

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
