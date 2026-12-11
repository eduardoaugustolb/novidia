# Usar o navegador principal por meio de uma extensão

<sub><a href="extensao-navegador.md">English</a> · <b>Português (BR)</b></sub>

## Resumo

É tecnicamente possível criar uma extensão auxiliar, mas ela **não é uma substituição simples nem necessariamente mais rápida** para o Chromium controlado pelo backend via CDP. A geração precisa de um documento do Playground autenticado e de um token hCaptcha novo por requisição. Uma extensão em segundo plano, por si só, não elimina esses requisitos.

A opção recomendada continua sendo o perfil dedicado atual. Se for indispensável reutilizar o navegador principal, uma extensão pode ser avaliada como experimento separado, com fallback para o modo atual.

## O que uma extensão conseguiria fazer

Uma arquitetura possível teria três partes:

1. **Extensão**: recebe pedidos do proxy e conversa com uma página do Playground.
2. **Native messaging host**: processo local pequeno que conecta a extensão ao proxy, pois uma extensão não deve abrir um servidor TCP arbitrário. WebSocket para `127.0.0.1` também pode ser considerado, com validação rigorosa da origem.
3. **Proxy atual**: mantém os endpoints OpenAI/Anthropic, a fila, a conversão de ferramentas e o streaming.

O navegador real já teria cookies, cache, hCaptcha carregado e um ambiente menos artificial. Isso poderia reduzir navegação e hidratação, mas não removeria o tempo de geração nem o rate limit da NVIDIA.

## Restrições importantes

### Segundo plano não significa página invisível

Manifest V3 limita service workers e documentos em segundo plano. Firefox e Chromium têm diferenças de ciclo de vida e APIs. Um service worker pode ser suspenso e não oferece o DOM completo do Playground.

Uma aba real continua sendo a alternativa mais compatível para manter o aplicativo oficial hidratado. A aba pode ser dedicada e reutilizada, mas não há garantia multi-navegador de criar uma aba completamente invisível. Minimizar uma janela, ocultar uma aba ou manter um worker ativo indefinidamente não deve ser requisito do projeto.

### hCaptcha não é automático por estar no navegador principal

O token é de uso único e precisa ser obtido para cada tentativa. O navegador real pode reduzir atrito, mas desafios interativos continuam possíveis. A extensão não deve tentar contornar o captcha: quando houver desafio, precisa sinalizar que é necessária uma ação do usuário.

### Offscreen document não é solução universal

Chromium oferece documentos offscreen para alguns casos de uso, mas isso não garante que o aplicativo do Playground, seus iframes e o hCaptcha funcionem nesse contexto. Firefox não oferece a mesma API. Essa alternativa exigiria um protótipo antes de qualquer compromisso de compatibilidade.

### Navegação e privacidade

A extensão não deve ler outras abas, alterar a navegação ou enviar cookies ao proxy. Permissões devem ficar restritas a `build.nvidia.com`, aos endpoints necessários da NVIDIA e ao canal local. O usuário precisa instalar e habilitar a integração explicitamente.

## Comportamento aceitável para um experimento

- nenhuma aba aberta em segundo plano de forma repetida;
- uma única aba dedicada, criada somente por ação do usuário;
- nenhuma alteração nas abas existentes;
- reconexão e fila no proxy, sem múltiplas gerações simultâneas;
- botão para desconectar e apagar o estado local da integração;
- falha explícita quando a aba dedicada não existir ou houver captcha interativo;
- fallback automático para o perfil Chromium dedicado controlado pelo backend;
- nenhum cookie ou token persistido pela extensão.

## Decisão

Não implementar agora. O ganho esperado é principalmente a reutilização de uma página quente, benefício que o pool de páginas já busca oferecer sem modificar o navegador pessoal. Uma extensão passa a valer um protótipo se o modo headless apresentar captchas frequentes ou se a sessão dedicada se mostrar instável.

Se isso acontecer, o primeiro protótipo deve medir separadamente:

1. tempo até o token hCaptcha;
2. frequência de desafio interativo;
3. tempo até o primeiro token;
4. frequência de 429/529;
5. impacto visível na navegação.

Sem essas medições, trocar o driver atual por uma extensão adicionaria complexidade sem evidência de melhoria.
