# Guia de contribuição

Obrigado por contribuir com o NVIDIA Playground Proxy. Antes de começar, leia o [Código de conduta](CODE_OF_CONDUCT.md).

## Como contribuir

Você pode relatar falhas, propor melhorias, aprimorar a documentação e enviar alterações de código. Para mudanças grandes, abra primeiro uma issue explicando o problema, a solução proposta e os possíveis impactos.

Não envie cookies, tokens, perfis do Chromium, capturas com dados pessoais ou conteúdo privado de conversas.

## Preparação do ambiente

Requisitos:

- Bun recente.
- Chromium instalado no sistema ou pelo Playwright.
- Acesso autorizado ao NVIDIA Playground para testes de integração.

Instalação:

```sh
git clone https://github.com/eduardoaugustolb/nvidia-playground.git
cd nvidia-playground
bun install
bunx playwright install chromium
```

## Fluxo de trabalho

1. Crie um fork e uma branch a partir de `main`.
2. Faça alterações pequenas e focadas em um único objetivo.
3. Adicione ou atualize testes quando alterar comportamento.
4. Atualize a documentação afetada e registre mudanças relevantes no changelog.
5. Execute os testes antes de abrir o pull request.
6. Preencha o modelo de pull request e descreva claramente como validou a alteração.

## Testes

Execute toda a suíte:

```sh
bun test
```

Testes que exigem uma sessão real devem ser identificados no pull request. Não inclua credenciais nem dados de sessão nos testes.

## Estilo

- Use TypeScript e os módulos nativos do ECMAScript.
- Siga os nomes, a organização e os padrões já presentes no código.
- Evite dependências novas quando a implementação atual for suficiente.
- Prefira mensagens de erro claras e acionáveis.
- Não altere formatação de arquivos que não fazem parte da mudança.

## Commits e pull requests

Use mensagens curtas que descrevam o resultado da alteração. Cada pull request deve explicar o motivo da mudança, o comportamento esperado e os testes executados. Relacione a issue correspondente quando houver.

## Relatos de segurança

Não abra issues públicas para vulnerabilidades. Siga as orientações em [SECURITY.md](SECURITY.md).
