---
name: revisar-mudanca
description: Revise um diff da aplicação e reporte regressões concretas com evidência e impacto.
---

1. Compare o patch com sua base e percorra os chamadores dos contratos alterados.
2. Em proxy e sessões, examine isolamento entre contas, encerramento de streams e concorrência. Em dashboard, examine semântica, foco e estados vazios ou de erro. Em persistência, exercite a leitura de dados antigos.
3. Confira se README, guias, changelog e instruções continuam coerentes com os contratos alterados. Verifique os comandos contra a ajuda da CLI, os padrões contra código ou testes e as alegações de privacidade contra o fluxo de dados. Rode `bun run quality:docs` para mudanças nesses arquivos.
4. Rode os testes focados nos riscos encontrados. Reporte cada problema com arquivo, linha, cenário que o dispara e consequência. Identifique os exemplos e cenários que dependem de ambiente externo.
