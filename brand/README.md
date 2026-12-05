# NOVIDIA

*A pocketknife for local AI.*

NOVIDIA é uma bancada local para conectar modelos, administrar contas e acompanhar operações. A pronúncia em inglês americano é “no-VID-ee-uh”. Use **NOVIDIA** como assinatura visual e `novidia` em comandos e identificadores de marca.

## Arquivos

| Arquivo | Aplicação |
| --- | --- |
| [poster.png](poster.png) | Pôster principal para capa do README e apresentação. |
| [engraving.png](engraving.png) | Gravura sem texto para aberturas e composições editoriais. |
| [symbol-v4.png](symbol-v4.png) | Gravura principal do monograma N em ASCII, para capa, README e abertura. |
| [symbol-v3.png](symbol-v3.png) e [symbol-v3.txt](symbol-v3.txt) | Monograma em caracteres ASCII reais, em PNG transparente e texto. |
| [symbol-v2.png](symbol-v2.png) | Monograma sólido para espaços muito pequenos. |
| [favicon-v3.ico](favicon-v3.ico) | Monograma ASCII em 32, 48 e 64 px, com a versão sólida em 16 px. |
| [terminal.txt](terminal.txt) | Assinatura em ASCII puro para terminais e documentação. |
| [prompts.md](prompts.md) | Especificações de geração das três imagens. |

## Ideia e forma

Várias ferramentas abrem a partir de um único pivô. Na gravura, o cabo e as duas ferramentas formam três direções assimétricas. No símbolo pequeno, a lâmina diagonal e o cabo vertical compõem a letra N. O pivô em cinza claro marca a junção. Use o quadrado do pivô como motivo secundário em indicadores de seleção e pontos de ancoragem, acompanhado de texto ou mudança de forma.

Na composição editorial, a gravura ocupa a diagonal superior esquerda até a inferior direita. A assinatura fica em uma área livre à esquerda, apoiada na margem inferior. Use uma margem externa de 5 a 8% e preserve espaço em torno da silhueta. No dashboard, reserve a gravura para superfícies amplas. Use o símbolo compacto junto ao nome na navegação.

## Tipografia

Use Barlow Condensed em peso 800 para reproduzir a direção do lettering em novos materiais. Use maiúsculas na assinatura, com tracking próximo de zero e entrelinha de 0,95 em títulos editoriais. Use a fonte de sistema do dashboard para interface e IBM Plex Mono ou a fonte monoespaçada disponível para comandos, métricas e ASCII. O lettering renderizado no pôster faz parte da imagem.

## Cor

| Papel | Valor |
| --- | --- |
| Fundo carvão | `#171717` |
| Superfície | `#202020` |
| Texto e gravura em branco suave | `#F2F2F2` |
| Texto secundário | `#ABABAB` |
| Pivô e foco em cinza claro | `#C6C6C6` |
| Texto sobre cinza claro | `#1A1A1A` |

Mantenha o carvão dominante, o branco nas áreas de leitura e o cinza claro no pivô e no foco. Diferencie estados com rótulos e ícones.

## Imagem e movimento

Use uma silhueta legível à distância com densidade local de caracteres. Os sinais `#&@` dão massa ao metal, enquanto pontos e dois-pontos deixam a borda se dissolver. Reserve esse tratamento para a arte e preserve os comandos e textos selecionáveis. Evite chuva de caracteres, brilho neon e marcas de fabricantes.

Quando uma abertura animada fizer sentido, mantenha o quadrado fixo e gire os braços em torno dele por 220 ms, com desaceleração. Mostre o símbolo estático quando a preferência de movimento reduzido estiver ativa. Em controles, use foco visível e rótulos acessíveis.

## Avaliação

A gravura sem nome mantém a diagonal, as três direções e o pivô. Na revisão lado a lado, esses elementos se repetem entre o pôster e a gravura, enquanto o ícone condensa a articulação em um monograma N. A articulação do canivete e a pontuação dão à NOVIDIA uma forma própria frente a identidades centradas em chips, redes abstratas e terminais genéricos.

Avaliação interna de 0 a 10. Distinção 8, potencial de reconhecimento 7, coerência 9, forma 8, tipografia 6, composição 8, movimento 6, adaptação entre meios 8, consistência 7, acessibilidade 8 e longevidade 8. O movimento está especificado. Ainda falta medir reconhecimento em cinco segundos com pessoas e validar a disponibilidade do nome.

## Monograma ASCII

A terceira versão é desenhada em texto e renderizada em DejaVu Sans Mono. A diagonal de barras evoca o fio da lâmina, os sinais `#` dão corpo ao cabo e o `@` indica o pivô. Use a versão em texto com espaçamento preservado. Em 16 px, o favicon usa o monograma sólido para manter a leitura do N.
