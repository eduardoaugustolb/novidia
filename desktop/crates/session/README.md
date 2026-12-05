# novidia-session

Modelo de sessão e persistência do NOVIDIA Harness (equivalente a
`packages/session` e `packages/session-query` do deepseek-harness).

O crate é dono de:

- **Modelo** — `Session`, `Message` (blocos de texto, tool call, tool result e
  raciocínio) e `SessionEvent` (mensagem criada, delta de texto, tool chamada,
  aprovação pedida, estado mudado, erro e término).
- **Store persistente** — SQLite (`rusqlite` com `bundled`), com criação,
  listagem, abertura, renomeação, exclusão, persistência de mensagens e
  eventos, índices de consulta e migrações versionadas.
- **Projeção para a UI** — status derivado, contadores, uso de tokens, última
  atividade e a lista ordenada de sessões (`project`, `project_session` e
  `list_sessions`).
- **Busca textual** — varredura `LIKE` (case-insensitive) sobre o conteúdo das
  mensagens, no espírito do `session-query` original.
- **API assíncrona** — todo acesso ao banco roda em `tokio::task::spawn_blocking`;
  erros via `thiserror`; sem `unwrap` na biblioteca.

## Uso

```rust
use novidia_session::{CreateSessionOptions, Message, MessageBlock, MessageRole, SessionStore};

# async fn example() -> novidia_session::Result<()> {
let store = SessionStore::open("~/.novidia/sessions.db").await?;
let session = store
    .create_session(CreateSessionOptions {
        title: Some("Sessão".to_owned()),
        model: Some("nvidia/model".to_owned()),
        ..Default::default()
    })
    .await?;

store
    .append_message(
        &session.id,
        Message::new(
            "msg-1",
            MessageRole::User,
            vec![MessageBlock::Text { text: "olá".to_owned() }],
        ),
    )
    .await?;

let reopened = store.open_session(&session.id).await?;
let hits = store.search("olá", 20).await?;
# Ok(())
# }
```

## Schema do banco

O banco usa `PRAGMA application_id = 0x4E565345` para impedir a abertura de
arquivos de outra aplicação e `PRAGMA user_version` para versionar o schema.
As migrações são aplicadas em ordem, cada uma dentro de uma transação:

| versão | conteúdo |
| --- | --- |
| 1 | tabelas `sessions`, `messages`, `message_blocks`, `session_events` e índices iniciais |
| 2 | coluna `sessions.model` e índice `idx_sessions_created_at` |

### `sessions`

| coluna | tipo | descrição |
| --- | --- | --- |
| `id` | TEXT PK | identificador da sessão |
| `title` | TEXT | título exibido (nulo quando ainda não existe) |
| `working_directory` | TEXT | diretório de trabalho canônico |
| `model` | TEXT | modelo usado pela sessão (adicionado na migração 2) |
| `state` | TEXT | `active`, `idle`, `awaiting_approval`, `error` ou `terminated` |
| `created_at` | INTEGER | epoch em milissegundos |
| `updated_at` | INTEGER | epoch em milissegundos, muda a cada escrita |

Índices: `idx_sessions_updated_at` (ordem da lista de sessões),
`idx_sessions_created_at`.

### `messages`

| coluna | tipo | descrição |
| --- | --- | --- |
| `id` | TEXT PK | identificador da mensagem |
| `session_id` | TEXT FK → `sessions(id)` | sessão dona, `ON DELETE CASCADE` |
| `role` | TEXT | `user`, `assistant`, `system` ou `tool` |
| `created_at` | INTEGER | epoch em milissegundos |
| `ordinal` | INTEGER | ordem da mensagem dentro da sessão (único por sessão) |
| `input_tokens` | INTEGER | tokens de entrada contabilizados |
| `output_tokens` | INTEGER | tokens de saída contabilizados |

Índice: `idx_messages_session (session_id, created_at)`.

### `message_blocks`

| coluna | tipo | descrição |
| --- | --- | --- |
| `message_id` | TEXT FK → `messages(id)` | mensagem dona, `ON DELETE CASCADE` |
| `ordinal` | INTEGER | ordem do bloco dentro da mensagem |
| `kind` | TEXT | `text`, `tool_call`, `tool_result` ou `reasoning` |
| `content` | TEXT | bloco serializado em JSON |

Chave primária `(message_id, ordinal)`; índice `idx_message_blocks_message`.

### `session_events`

| coluna | tipo | descrição |
| --- | --- | --- |
| `session_id` | TEXT FK → `sessions(id)` | sessão dona, `ON DELETE CASCADE` |
| `seq` | INTEGER | sequência monotônica da sessão, começando em zero |
| `type` | TEXT | tipo do evento (`message_created`, `text_delta`, `tool_called`, `approval_requested`, `state_changed`, `error`, `terminated`) |
| `payload` | TEXT | payload do evento serializado em JSON |
| `created_at` | INTEGER | epoch em milissegundos |

Chave primária `(session_id, seq)`; índice `idx_events_session_time
(session_id, created_at)` para consulta por sessão e por tempo.

## Testes

```bash
cd desktop
cargo test -p novidia-session
cargo clippy -p novidia-session
```

Os testes cobrem criação e uso básico, persistência ao reabrir o banco,
migração de schema (v1 → v2), busca textual e concorrência básica entre tasks
usando o mesmo store.
