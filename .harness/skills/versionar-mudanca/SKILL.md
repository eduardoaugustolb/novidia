---
name: versionar-mudanca
description: Recorte trabalho em commits e PRs revisáveis e valide o staging e o intervalo antes de publicar.
---

1. Inspecione `git status --short`, `git diff` e `git diff --cached`. Identifique blocos pertencentes a outros trabalhos.
2. Recorte por comportamento verificável. Mantenha exemplos, guia e changelog com a mudança que os afeta. Quando o trabalho exceder o limite do PR, separe os PRs por dependência e mantenha cada entrega utilizável. Registre a ordem dos PRs dependentes na descrição.
3. Selecione caminhos ou blocos específicos e rode `bun .harness/scope.ts staged`. Revise o patch no índice e use Conventional Commits.
4. Antes de abrir PR, atualize a referência remota e rode `bun run quality:scope origin/main HEAD`. Em PR empilhado, use a base real do PR e rode novamente ao direcioná-lo para `main`.
