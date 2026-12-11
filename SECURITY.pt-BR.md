# Política de segurança

<sub><a href="SECURITY.md">English</a> · <b>Português (BR)</b></sub>

## Versões suportadas

A branch `main` recebe as correções de segurança. Não há versões estáveis publicadas nem suporte garantido para versões anteriores.

## Como relatar uma vulnerabilidade

Não abra issues públicas para relatar vulnerabilidades. Use o recurso **Report a vulnerability** na aba **Security** do repositório para criar um relatório privado por GitHub Security Advisory.

Inclua, quando possível:

- Descrição do problema e do impacto.
- Versão ou commit afetado.
- Passos mínimos para reprodução.
- Comportamento esperado e comportamento observado.
- Sugestão de mitigação, se houver.

Remova cookies, tokens, prompts privados e dados pessoais dos exemplos. Não envie o perfil do Chromium.

O mantenedor analisará o relato, confirmará o recebimento quando possível e informará as próximas etapas. Não há prazo contratual de resposta ou recompensa financeira.

## Escopo

São especialmente relevantes para este projeto:

- Exposição de cookies, tokens ou outros dados da sessão.
- Acesso remoto não autorizado ao proxy local.
- Vazamento de prompts, respostas ou capturas de diagnóstico.
- Execução de código ou navegação fora dos domínios necessários.
- Falhas que permitam contornar limites de concorrência e provocar uso não autorizado.

## Uso seguro

- Mantenha o servidor restrito a `127.0.0.1` e não o exponha à internet.
- Proteja o diretório de estado e nunca o inclua em commits.
- Revise capturas de diagnóstico antes de compartilhá-las.
- Use somente contas e sessões que você está autorizado a utilizar.
- Mantenha Bun, Chromium, Playwright e as dependências atualizados.

## Divulgação

Aguarde a análise e a disponibilização de uma correção antes de divulgar detalhes técnicos que possam facilitar a exploração.
