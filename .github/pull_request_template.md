## Resumo

Descreva o problema e a alteração proposta.

Se o PR depender de outro, indique a base e a ordem de merge.

## Motivação

Explique por que esta mudança é necessária e inclua o link da issue relacionada, se houver.

## Validação

Liste os testes executados e os cenários verificados.

```sh
bun run quality
bun run quality:scope origin/main HEAD
```

## Documentação

Confirme o que foi atualizado:

- [ ] README ou guia afetado, incluindo exemplos e padrões alterados.
- [ ] Changelog, para mudanças relevantes ao usuário.
- [ ] Testes, para mudanças de comportamento.

Para mudanças só na documentação, registre o resultado de `bun run quality:docs` e a validação dos exemplos alterados.

## Riscos e privacidade

Descreva impactos em autenticação, sessões, compatibilidade ou concorrência. Confirme que nenhum cookie, token, perfil do Chromium ou dado privado foi incluído.
