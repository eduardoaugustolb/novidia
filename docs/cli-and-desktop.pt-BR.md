# CLI Interativa TUI, Desktop gpUI e Integração IDE

<sub><a href="cli-and-desktop.md">English</a> · <b>Português (BR)</b></sub>

O Novidia oferece três interfaces locais conectadas ao mesmo backend em `http://127.0.0.1:8788`: a **CLI interativa TUI** em TypeScript (`bun run cli`), o **App Desktop nativo em Rust/gpUI** (`novidia-app`) e o **launcher Rust `novidia`** com suporte a ACP para IDEs.

## CLI Interativa TUI (`novidia` / `bun run cli`)

Inspirada na experiência de terminal do `MoonshotAI/kimi-code`, a CLI (`tui/src/`) oferece um editor multi-linha, detecção de paste-burst, cards estruturados de tool calls/results, diffs por turno e sincronização em tempo real com o backend. Se instalada via [`install-cli.sh`](../install-cli.sh), use diretamente o comando global `novidia` (ou `novidia-backend` para gerenciar/autenticar o backend compartilhado).

A interface interativa abre em tela cheia, com histórico rolável acima do editor. A CLI e o Desktop são clientes do [harness compartilhado do Novidia](architecture.pt-BR.md#harness-rust-compartilhado-novidia-host--novidia-runtime), que controla as sessões, monta o contexto e executa o loop do agente.

A tela inicial centraliza a gravura do canivete em braille, a marca, a diretriz *A pocketknife for local AI.* e a saudação *What should we build today?*, com o diretório, a branch, o modelo e o modo abaixo. A gravura é revelada linha a linha na abertura; defina `NO_MOTION=1` para abrir já completa. A marca é texto (não depende do protocolo de imagens do terminal), então acompanha o alinhamento do restante da TUI.

O composer tem moldura arredondada em bronze, placeholder e uma linha de atalhos. As mensagens enviadas aparecem em blocos com fundo bronze escuro, margens internas e o rótulo `You` em tom quente. A marca na barra de status tem um brilho periódico, que também respeita `NO_MOTION=1`.

`Ctrl+V` cola texto ou adiciona imagens PNG ao rascunho, com limite total de 1 MiB por envio. No Linux, a TUI usa `wl-paste` no Wayland ou `xclip` no X11. A imagem só sai da TUI ao enviar a mensagem, quando segue em base64 para o backend configurado. O host grava os arquivos em `attachments/` no workspace e disponibiliza ao agente o caminho e os metadados.

`/new` limpa o histórico exibido e volta para a home da nova sessão. `/sessions <id>` faz o mesmo e reidrata as mensagens da sessão escolhida.

### Opções de linha de comando

```sh
bun run cli [opções]
bun run cli --prompt "Explique backend/backend-hub.ts" --model orchestrator
```

| Flag | Descrição |
| --- | --- |
| `-p, --prompt <texto>` | Executa um único prompt em modo não interativo e encerra |
| `-m, --model <id>` | Modelo ou alias: `orchestrator`, `glm`, `minimax`, `inkling`, `kimi` |
| `--mode <modo>` | Modo de aprovação inicial: `normal`, `accept_edits` ou `yolo` |
| `-s, --session <id>` | Conecta a uma sessão existente pelo ID |
| `-r, --resume` | Retoma a sessão mais recente do diretório atual |
| `--backend <url>` | Conecta a uma URL específica do backend (padrão `http://127.0.0.1:8788`) |
| `--no-spawn` | Falha em vez de iniciar o backend local automaticamente |
| `-h, --help` / `-v, --version` | Exibe ajuda ou versão |

### Atalhos de teclado

| Tecla | Ação |
| --- | --- |
| `Shift+Tab` | Alterna o modo de aprovação (`Normal` → `Accept Edits` → `YOLO`) |
| `Y` / `A` / `N` | No painel de aprovação, aprova uma vez, permite na sessão ou nega. As três ações também aceitam clique |
| `Alt+M` | Abre o seletor interativo de modelos. `Ctrl+M` também funciona em terminais com suporte a teclas estendidas |
| `Ctrl+C` | Cancela o turno ativo (pressione novamente ou quando ocioso para sair) |
| `Ctrl+L` | Redesenha a tela |
| `Ctrl+V` | Cola texto ou adiciona uma imagem PNG ao rascunho |
| `Esc` | Remove a última imagem do rascunho, ou fecha o seletor de modelos quando aberto |
| `Shift+Enter` / `Alt+Enter` / `Ctrl+J` | Insere quebra de linha no prompt |
| `Tab` | Autocompleta comandos `/slash`, arquivos com `@` e skills com `$` |

### Comandos `/slash`

| Comando | Aliases | Finalidade |
| --- | --- | --- |
| `/new [título]` | — | Cria uma nova sessão no workspace atual |
| `/sessions [id]` | `/session` | Lista sessões do workspace ou troca para a sessão informada |
| `/model [id]` | `/m` | Troca o modelo ativo ou abre o seletor |
| `/skills` | — | Atualiza e lista as skills que aceitam invocação direta |
| `/skill:<nome> [argumentos]` | — | Envia a invocação à sessão atual com o modelo ativo |
| `/mode [normal\|accept_edits\|yolo]` | `/approval` | Exibe ou altera o modo de aprovação de ferramentas |
| `/btw <pergunta>` | — | Faz uma pergunta lateral sem interromper a sessão principal |
| `/plan [on\|off\|tarefa]` | — | Alterna modo planejamento ou solicita um plano de implementação |
| `/compact` | — | Compacta o histórico de conversa da sessão |
| `/diff` | — | Mostra os diffs de arquivos gravados na sessão atual |
| `/backend` | `/status` | Inspeciona o estado do backend compartilhado e do orquestrador |
| `/update [apply]` | — | Verifica ou aplica atualização da CLI/backend via GitHub Releases |
| `/help` | `/h`, `/?` | Lista comandos `/slash` e atalhos |
| `/quit` | `/exit`, `/q` | Encerra a CLI |

No seletor de modelos, use ↑ e ↓ para navegar, Enter para confirmar e Esc para voltar ao editor. Digite `/` no editor para ver as sugestões de comandos e skills.

Use `@arquivo` para incluir um arquivo do workspace no contexto e `$skill` para carregar uma skill no mesmo turno. As sugestões aparecem enquanto você digita. Para caminhos com espaços, o autocomplete insere a forma `@"pasta com espaços/arquivo.md"`.

O comando `/plan` da CLI e o botão **Plano** do Desktop enviam a mesma opção de planejamento ao harness. A opção acompanha cada envio. Ela orienta o modelo a investigar e propor um plano com ações de leitura. As permissões das ferramentas seguem o modo de aprovação da sessão.

No início de um turno na CLI ou no Desktop, o modelo recebe os nomes e resumos das skills disponíveis para invocação automática no workspace. Quando uma skill se aplica, o modelo pode carregar suas instruções completas pela ferramenta `skill`. Uma skill com `disable-model-invocation: true` fica fora desse catálogo e pode ser invocada pelo usuário se aceitar invocação direta.

O runtime poda saídas grandes de ferramentas na cópia enviada ao modelo e mascara observações antigas quando o histórico estimado passa de 32 mil tokens. O histórico salvo permanece disponível. Use `/compact` para substituir intencionalmente o histórico por uma versão resumida. O proxy usa 32 mil tokens estimados como alvo de redução e, quando conhece a janela do modelo, reserva espaço para a saída e aproveita a capacidade restante do modelo. Os logs do proxy registram tamanho da entrada, fila, primeiro evento e primeira saída após o despacho.

O runtime bloqueia chamadas duplicadas no mesmo lote e limita repetições ao longo do turno. Após duas rodadas sem chamadas bem-sucedidas, orienta o modelo a mudar de abordagem ou explicar o bloqueio. Se a estagnação continuar, encerra o turno como incompleto. Após uma edição ou outro comando de shell bem-sucedido, o agente pode repetir leituras e verificações.

O harness repete uma resposta vazia uma vez. Se ela continuar vazia, o turno termina com erro. Ao atingir o limite de saída do modelo, o agente pede uma continuação concisa até duas vezes seguidas, dentro do orçamento do turno. Itens que o agente criou ou atualizou no turno devem ser concluídos, cancelados ou marcados como bloqueados antes da resposta final em modo de execução. Uma interrupção depois de saída parcial preserva o texto já exibido e descarta chamadas de ferramenta pendentes. Ao atingir o limite de rodadas, a sessão registra que a tarefa ficou incompleta.

## App Desktop Nativo (`desktop/app`, gpUI)

Construído em Rust com **gpUI** (sem Electron, sem navegador embutido) com a [paleta Novidia](../brand/README.pt-BR.md): carvão (`#171717`), superfícies em grafite (`#202020`) e acento cinza-claro (`#C6C6C6`). A variante clara usa a mesma escala neutra com contraste invertido:

- **Imagens no compositor:** `Ctrl+V` coloca imagens PNG, JPEG, GIF ou WebP na fila acima do campo, com limite total de 1,4 MB. Clique na miniatura para abrir a prévia, pressione `Esc` para fechá-la ou use **×** para remover a imagem. A fila fica em memória até o envio. As imagens seguem em base64 para o host, que grava os arquivos em `attachments/` no workspace e fornece ao agente o caminho e os metadados.
- **Conversas em andamento:** a barra lateral exibe três pontos ao lado do nome. Clique em **⋯** ou use o botão direito sobre a conversa para abrir as ações.
- **Barra lateral de pastas de projeto:** gerencia múltiplos diretórios de workspace salvos em `~/.novidia/projects.json` e sincronizados em tempo real via `/api/projects`. Permite alternar rapidamente entre projetos e manter sessões agrupadas por pasta.
- **Aprovações em linguagem natural:** cada chamada pendente exibe título legível, descrição em linguagem natural (`format_tool_natural_summary`), alvo afetado, nível de risco (`read`, `edit`, `command`, `destructive`) e estatísticas de diff, com opções **Aprovar**, **Permitir na sessão** e **Negar**.
- **Modos de aprovação sincronizados:** pill interativa no compositor para alternar entre **Normal** (pergunta em mutações/comandos), **Accept Edits** (aprova edições de arquivo automaticamente, mantendo confirmação para shell/remoção) e **YOLO** (execução automática), sincronizada via `/api/approval-mode` com a CLI.
- **Terminal PTY integrado:** instâncias PTY reais (`novidia-terminal`, até 8 por host) com suporte a redimensionamento, entrada contínua e streaming de saída.
- **Heatmap de atividade estilo GitHub:** grade de `53×7` semanas na aba **Atividade**, com alternância entre **Gerações** e **Tokens**, seleção interativa de dia e escala de intensidade em 5 níveis.
- **Ferramentas do workspace e contexto:** DockKit com navegador real de arquivos, visão **Trajetória**, medidor de uso da janela (`ContextMeter`), popups instantâneos `/` e `@`, renderizador nativo de Markdown e blocos `<think>` colapsáveis, além das abas de monitoramento do proxy NVIDIA.
- **Perfis e chaves no boot:** ao subir o backend compartilhado, o app usa `--all-accounts --nvidia-api`, carregando todos os perfis de `.playground/accounts` e as chaves de `.playground/keys.env`. Desative com `NOVIDIA_BACKEND_ALL_ACCOUNTS=0` e/ou `NOVIDIA_BACKEND_NVIDIA_API=0`.

## Binário `novidia` e Integração IDE (ACP)

O binário Rust `novidia` (`desktop/crates/cli`) expõe subcomandos diretos e o **Agent Client Protocol (ACP)** via JSON-RPC sobre `stdin`/`stdout` para editores e IDEs compatíveis:

```sh
novidia acp [--profile <nome>] [--model <id>] [--base-url <url>]
```

Métodos suportados no loop ACP (`desktop/crates/cli/src/main.rs` + `desktop/crates/sdk/src/acp/`): `initialize`, `authenticate`, `session/new`, `session/list`, `session/resume`, `session/prompt`, `session/cancel`, `session/close` e notificações `session/update`.
