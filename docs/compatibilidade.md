# Compatibilidade do alfa

Versão `0.1.0-alpha.1` · Linux x86_64 · Páginas estáticas em ambiente local

| Área | Suporte atual |
| --- | --- |
| HTML | UTF-8, atributos, comentários, entidades básicas, recuperação parcial da árvore e links. Limite de 4 MiB de entrada e 128 elementos abertos. |
| CSS | Regras em `<style>` e atributos, seletores por tag, classe e ID, herança de cor e tamanho do texto e layout básico de blocos. |
| Janela | Rolagem, redimensionamento, navegação por links locais, voltar, abas e painel de recursos. |
| Rede | HTTP e HTTPS em IP de loopback, com até quatro redirecionamentos da mesma origem e validação de certificados TLS. |
| Privacidade | Sessões de cookies em memória por workspace e cache explícito por workspace. |
| Isolamento | Renderizador descartável em sandbox para o modo em rede. A compatibilidade depende dos namespaces de usuário da distribuição. |

Folhas de estilo externas, especificação completa de HTML e CSS, JavaScript, APIs de armazenamento da Web, mídia, extensões, sincronização e páginas na Internet ficam fora deste alfa. Utilize as [páginas de exemplo](../fixtures/) para experimentar as funções implementadas.

O alfa empacotado inclui testes próprios de geometria, pintura, rede e recursos.

## Versão em desenvolvimento

Em `0.1.0-alpha.2`, o motor aceita seletores descendentes, o combinador de filho direto `>` e `:first-child`. O layout de blocos inclui largura em porcentagem, altura em px, largura máxima, `box-sizing`, margens horizontais automáticas e valores de margem e padding por lado. A suíte compara a pintura de quatro pares importados do Web Platform Tests. [Proveniência e método](../engine/tests/wpt/README.md)

### Recursos externos e HTML interativo

Na versão em desenvolvimento, os modos em rede aceitam CSS UTF-8 em `<link rel="stylesheet">` e PNG por `<img>`. O documento conserva o texto alternativo quando uma imagem falha. A política usa MIME estrito, orçamento por documento e mesma origem. Imagens e CSS externos ficam indisponíveis no modo de arquivo local.

O subconjunto de Flexbox coloca itens em linha ou coluna com `gap`. Em linhas, o motor distribui espaço por tamanhos de base e `flex-grow`, com suporte a `flex` numérico. `flex-wrap: wrap` e `flex-flow` levam para a linha seguinte os itens que não cabem, separados por `row-gap`. O tamanho intrínseco usa a linha mais longa entre as 16 primeiras do item. Distribuição flexível no eixo vertical, alinhamento e quebra em várias linhas pertencem a incrementos posteriores. O navegador oferece foco visível com `Tab` e `Shift+Tab` e formulários GET com campos de texto e busca. O envio acontece na mesma origem.

`window-web` abre sites HTTPS públicos na porta 443, sujeito à validação da sandbox, do DNS e do TLS. Links acionados pelo usuário podem abrir outro domínio HTTPS. CSS, PNG, JPEG e SVG podem vir de outros domínios HTTPS públicos, depois do filtro de anúncios e rastreadores, e seguem sem cookies. JavaScript roda nos sites em que o usuário o ligou com `Ctrl+J`, como descrito no [README](../README.md#javascript-com-quickjs-ng). Downloads, WebP, AVIF e demais formatos de mídia seguem fora do escopo experimental.

### Páginas públicas reais

O teste de referência é a página inicial do O Globo, com cerca de 970 KiB de HTML e 2.700 regras CSS. O leitor de CSS segue blocos aninhados e aplica `@media` conforme a largura da janela, além de `@supports`. `@font-face`, `@keyframes` e as demais regras com `@` são ignoradas. Larguras aceitam `calc()` com soma e subtração de porcentagens e comprimentos, como `calc(50% - 20px)`. Valores aceitam `!important`, propriedades personalizadas declaradas em `:root`, `html` ou `body` por meio de `var()`, unidades `px`, `rem`, `em`, `pt`, `vw` e `vh`, cores `rgb()`, `hsl()` e hexadecimais de quatro e oito dígitos, `text-decoration`, `flex-basis` e o atalho `flex` com base. Elementos com `visibility: hidden` ou `opacity: 0` saem do fluxo. Sem JavaScript, `position: fixed` também sai, porque sobreposições fixas só abrem com scripts; com JavaScript, a caixa é posicionada em relação à janela, desenhada por cima do resto e fica parada na rolagem. `opacity` parcial esmaece tudo o que o elemento pinta, inclusive o conteúdo aninhado, e forma um contexto de empilhamento. Fundos `rgba()`, `hsla()` e `#rrggbbaa` são desenhados translúcidos, como a cortina que escurece a página quando o menu abre. A cor do texto com alfa ainda é misturada sobre branco. `text-indent` de -999px ou menos esconde o texto, como fazem os sites para rótulos só de leitores de tela. `inline-block` é tratado como inline. As regras são indexadas por id, classe ou tag, e o layout da página de teste leva cerca de 15 ms.

O texto aceita negrito por `font-weight` (600 ou mais), `<b>`, `<strong>` e títulos, desenhado com o negrito sintético do SDL_ttf sobre a mesma fonte. `text-align` alinha linhas à esquerda, ao centro ou à direita, e `line-height` define a altura da linha e centraliza o texto nela. Bordas aceitam `border`, os lados, `border-width`, `border-color` e `border-style: none`. Elas ocupam espaço como padding e são desenhadas como linhas sólidas.

`display: grid` aceita colunas em `px`, porcentagem, `fr` e `auto`, `repeat()` com número fixo ou `auto-fill`, `minmax()`, `grid-template-areas`, `grid-area` e posicionamento por linha ou `span` em `grid-column` e `grid-row`. As linhas têm a altura do item mais alto. `position: absolute` tira a caixa do fluxo e a posiciona pelo ancestral posicionado mais próximo com `top`, `right`, `bottom` e `left`. Caixas fora da página ou reduzidas a um pixel, os padrões de texto só para leitores de tela, são descartadas. `position: relative` desloca a caixa sem mover o fluxo. Com `top` e `bottom` juntos, a caixa absoluta ocupa a altura entre eles. `transform` aceita `translate`, `translateX`, `translateY` e `translate3d` em px ou porcentagem; uma caixa transladada para fora da página some, como as gavetas laterais fechadas. `overflow: hidden` recorta o que fica inteiramente fora da caixa. Uma linha flex com `overflow: hidden` cujos itens não cabem é tratada como carrossel sem script: só o que cabe aparece, e slides sem largura própria ocupam a linha inteira. Imagens com `width` e `height` que não carregaram mantêm um retângulo cinza do tamanho declarado.

SVG em `<img>` e `<svg>` inline são desenhados pelo resvg dentro do renderizador isolado, sem texto e sem imagens externas, que nunca são carregadas. Ícones de sprite com `<use href="#id">` buscam o `<symbol>` em outro `<svg>` da página. Os SVGs inline usam no máximo um quarto do orçamento de imagens e são desenhados com o dobro do tamanho em CSS. O CSS da página não alcança o interior do SVG, então ícones que dependem de `fill` vindo da folha de estilos aparecem na cor padrão.

`background-image`, o atalho `background` e `mask`/`mask-image` (também com prefixo `-webkit-`) desenham imagens em URLs `data:` (SVG, PNG ou JPEG, em base64 ou com codificação por porcentagem), com `background-size`/`mask-size` em px, `contain` ou `cover` e posição por palavras-chave ou porcentagem. Uma máscara pinta a cor de fundo do elemento onde a imagem é opaca, o jeito usual de colorir ícones, como as setas do menu do O Globo; uma máscara que não carregou esconde o fundo em vez de deixar um quadrado sólido. A imagem é desenhada uma vez, sem repetição, e nunca passa da caixa. Imagens de fundo por endereço HTTPS ainda não são baixadas. Cada página decodifica até 64 imagens assim, com 1 MiB de pixels separado do orçamento das fotos.

`font-family` escolhe o primeiro nome da lista que corresponde a uma família genérica instalada: serifada (DejaVu Serif ou Liberation Serif), sem serifa ou monoespaçada (DejaVu Sans Mono ou Liberation Mono). Fontes da Web (`@font-face`) não são baixadas, porque isso exigiria interpretar arquivos de fonte vindos da rede, e o navegador usa o próximo nome da lista. `font-style: italic`, o atalho `font`, `<em>`, `<i>` e `<cite>` produzem itálico sintético; `<code>`, `<pre>` e `<kbd>` usam a monoespaçada.

Seletores aceitam atributos (`[nome]`, `=`, `^=`, `$=`, `*=`, `~=`, `|=` e o modificador `i`) e os combinadores `+` e `~`. `:not()` aceita uma lista de seletores compostos simples, sem combinadores dentro. `z-index` em caixas posicionadas e em `position: fixed` forma contextos de empilhamento: dentro de cada um, os filhos com valor positivo são pintados por último, do menor para o maior, e recebem os cliques primeiro; valores negativos ficam na ordem do documento. Seguem fora: bordas arredondadas, estilos tracejados, transformações além de translação, texto dentro de SVG, pseudoelementos e pseudoclasses além de `:first-child` e `:not()`. Regras com seletores não aceitos são descartadas.

### JavaScript

Com JavaScript ligado no O Globo, a página carrega os scripts do site (jQuery, o bundle da capa, o carrossel e o login GloboID) e o escudo bloqueia os de anúncios e rastreadores, cerca de 7 anúncios e 11 rastreadores por visita. O menu lateral abre com o clique e os links seguem pelos scripts. O login GloboID inicializa: `crypto.subtle.digest` calcula o PKCE e o `iframe` de verificação recebe um `contentWindow` que descarta mensagens. Os erros que sobram no console vêm de anúncios e rastreadores bloqueados pelo escudo. Rejeições de `Promise` só são relatadas se continuarem sem tratamento ao fim da tarefa, e `console.error` e as rejeições trazem a pilha. Em repouso, a aba usa cerca de 1,5% de CPU.
