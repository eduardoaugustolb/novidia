---
name: entregar-mudanca
description: Implemente uma mudança na aplicação e comprove o comportamento na entrada usada pelos clientes.
---

1. Confirme o comportamento atual e a mudança esperada na CLI, nas rotas ou no dashboard. Localize consumidores e fixtures do contrato afetado.
2. Para rotas, prefira os pontos de injeção de `createHandler` e as fontes NVIDIA simuladas. Para interação com a página, siga os testes de Chromium com respostas simuladas. Mantenha sessões e credenciais reais fora das fixtures.
3. Ao alterar streaming ou fallback, cubra cancelamento e o que acontece após o cliente receber o primeiro evento. Ao mudar persistência, verifique registros existentes. Em UI, valide o fluxo afetado com teclado.
4. Atualize exemplos e padrões junto com o contrato que mudou. Derive comandos da ajuda da CLI e confirme endpoints, valores padrão e persistência no código ou nos testes. Em privacidade, indique quais dados são gravados, onde ficam e quais trafegam pelo transporte. Registre mudanças observáveis no changelog.
5. Rode o teste focado e depois `bun run quality`. Para mudanças só em documentação, rode `bun run quality:docs` e valide os exemplos alterados que puder executar.
