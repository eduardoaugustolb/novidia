# Interface

- No dashboard, use componentes primitivos com visual próprio. Estilize inputs, menus, diálogos, botões e estados de foco. Evite exibir widgets ou menus com a aparência padrão do navegador.
- Preserve a semântica e a navegação por teclado. Prefira opções com prévias quando a escolha tiver um resultado visual.

# Harness de desenvolvimento

- Leia o diff e as regras do diretório antes de editar. Preserve mudanças locais e selecione o staging por arquivo ou bloco.
- Para implementar, leia [entregar-mudanca](.harness/skills/entregar-mudanca/SKILL.md). Para revisar, leia [revisar-mudanca](.harness/skills/revisar-mudanca/SKILL.md). Para preparar commits ou PRs, leia [versionar-mudanca](.harness/skills/versionar-mudanca/SKILL.md). Carregue apenas os módulos aplicáveis.
- Execute `bun run quality` antes de concluir mudanças na aplicação. Registre os comandos executados e os resultados; identifique falhas preexistentes com evidência.
- Quando alterar comandos, opções, endpoints, padrões, persistência ou privacidade, atualize a documentação afetada no mesmo PR. Confira exemplos na ajuda da CLI e padrões no código ou nos testes. Registre mudanças perceptíveis em `CHANGELOG.md`.
- Para alterações só de documentação ou instruções, execute `bun run quality:docs`. Ao mudar um gate, exercite um caso que passa e outro que deve falhar.
- Consulte [o fluxo de contribuição](CONTRIBUTING.md) antes de versionar. Commit, push e abertura de PR seguem a autorização da tarefa.
