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

- [Bun](https://bun.sh/) recente.
- Chromium instalado no sistema ou pelo Playwright.
- Conta com acesso ao [NVIDIA Playground](https://build.nvidia.com/).
- Terminal interativo para o primeiro login e para eventuais desafios de captcha.

## Instalação

```sh
git clone https://github.com/eduardoaugustolb/nvidia-playground.git
cd nvidia-playground
bun install
bunx playwright install chromium
```

Se já houver um Chromium no sistema, defina `CHROMIUM_PATH` com o caminho do executável quando necessário.

## Autenticação

Execute o login em um terminal interativo:

```sh
bun run playground login
```

Conclua o login e qualquer desafio na janela do Chromium. Depois pressione Enter no terminal. O perfil fica em `~/.local/state/distill-llm/nvidia-playground` por padrão, ou no diretório equivalente definido por `XDG_STATE_HOME`.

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

### Endpoints

| Recurso | Endereço |
| --- | --- |
| OpenAI Chat Completions | `http://127.0.0.1:8788/v1/chat/completions` |
| Anthropic Messages | `http://127.0.0.1:8788/v1/messages` |
| Modelos disponíveis | `http://127.0.0.1:8788/v1/models` |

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
| `PLAYGROUND_CONCURRENCY` | `2` | Concorrência global |
| `PLAYGROUND_MODEL_CONCURRENCY` | `1` | Concorrência por modelo |
| `PLAYGROUND_QUEUE` | `16` | Quantidade máxima de requisições na fila |
| `PLAYGROUND_QUEUE_TIMEOUT` | `60000` | Espera máxima na fila, em milissegundos |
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

O proxy não aplica atraso fixo entre requisições. Os limites evitam que vários clientes criem páginas e tokens de captcha ao mesmo tempo. Respostas 429 e 529 acionam um cooldown exponencial compartilhado, com jitter e respeito ao cabeçalho `Retry-After`. Páginas pré-hidratadas são reabastecidas em segundo plano para reduzir o custo fixo de cada geração.

## Privacidade e segurança

- O proxy não exige uma chave de API local e não deve ser exposto à internet.
- Prompts e respostas passam pelo NVIDIA Playground e estão sujeitos às políticas desse serviço.
- O perfil do Chromium contém dados sensíveis de autenticação e não deve ser versionado ou enviado a terceiros.
- Capturas de diagnóstico podem conter dados da página e devem ser revisadas antes de qualquer compartilhamento.

Consulte [SECURITY.md](SECURITY.md) para relatar vulnerabilidades.

## Testes

```sh
bun test
```

## Extensão de navegador

A viabilidade e as limitações de usar o navegador principal estão documentadas em [docs/extensao-navegador.md](docs/extensao-navegador.md). Nenhuma extensão é instalada ou carregada por este projeto.

## Contribuição

Leia [CONTRIBUTING.md](CONTRIBUTING.md) e [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md). As mudanças relevantes devem ser registradas em [CHANGELOG.md](CHANGELOG.md).

## Licença

Distribuído sob a licença MIT. Consulte [LICENSE](LICENSE).
