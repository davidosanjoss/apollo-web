# Compatibilidade do alfa

Versão `0.1.0-alpha.1` · Linux x86_64 · Páginas estáticas em ambiente local

| Área | Suporte atual |
| --- | --- |
| HTML | UTF-8, atributos, comentários, entidades básicas, recuperação parcial da árvore e links. Limite de 1 MiB de entrada e 128 elementos abertos. |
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

O subconjunto de Flexbox coloca itens em linha ou coluna com `gap`. Em linhas, o motor distribui espaço por tamanhos de base e `flex-grow`, com suporte a `flex` numérico. O tamanho intrínseco usa a linha mais longa entre as 16 primeiras do item. Distribuição flexível no eixo vertical, alinhamento e quebra em várias linhas pertencem a incrementos posteriores. O navegador oferece foco visível com `Tab` e `Shift+Tab` e formulários GET com campos de texto e busca. O envio acontece na mesma origem.

`window-web` abre sites HTTPS públicos na porta 443, sujeito à validação da sandbox, do DNS e do TLS. Links acionados pelo usuário podem abrir outro domínio HTTPS. CSS, PNG e JPEG podem vir de outros domínios HTTPS públicos, depois do filtro de anúncios e rastreadores, e seguem sem cookies. Downloads, JavaScript público, SVG, WebP e demais formatos de mídia seguem fora do escopo experimental.

### Páginas públicas reais

O teste de referência é a página inicial do O Globo, com cerca de 970 KiB de HTML e 2.700 regras CSS. O leitor de CSS segue blocos aninhados e aplica `@media` conforme a largura da janela, além de `@supports`. `@font-face`, `@keyframes` e as demais regras com `@` são ignoradas. Valores aceitam `!important`, propriedades personalizadas declaradas em `:root`, `html` ou `body` por meio de `var()`, unidades `px`, `rem`, `em`, `pt`, `vw` e `vh`, cores `rgb()`, `hsl()` e hexadecimais de quatro e oito dígitos, `text-decoration`, `flex-basis` e o atalho `flex` com base. Elementos com `visibility: hidden`, `opacity: 0` ou `position: fixed` saem do fluxo, porque sobreposições fixas só abrem com JavaScript. `display: grid` é tratado como bloco e `inline-block` como inline. As regras são indexadas por id, classe ou tag, e o layout da página de teste leva cerca de 15 ms.

O texto aceita negrito por `font-weight` (600 ou mais), `<b>`, `<strong>` e títulos, desenhado com o negrito sintético do SDL_ttf sobre a mesma fonte. `text-align` alinha linhas à esquerda, ao centro ou à direita, e `line-height` define a altura da linha e centraliza o texto nela. Bordas aceitam `border`, os lados, `border-width`, `border-color` e `border-style: none`. Elas ocupam espaço como padding e são desenhadas como linhas sólidas.

Seguem fora: SVG, fontes da página, itálico, bordas arredondadas, estilos tracejados, posicionamento absoluto, grid, pseudoelementos e seletores de atributo ou pseudoclasses além de `:first-child`. Regras com seletores não aceitos são descartadas. O modo local `window-js` executa scripts inline, scripts externos e módulos estáticos da mesma origem com seletores DOM, classes CSS, eventos, microtarefas e temporizadores de disparo único descrita no [README](../README.md#javascript-local-com-quickjs-ng).
