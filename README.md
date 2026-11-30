# Apollo Rust

Navegador experimental de código aberto com motor próprio em Rust. O protótipo abre HTML local no terminal e em uma janela Linux. O [GDD](GDD.md) descreve a arquitetura proposta e os marcos até o alfa.

O [alfa publicado `0.1.0-alpha.1`](https://github.com/davidosanjoss/apollo-web/releases/tag/v0.1.0-alpha.1) tem um [roteiro de build e pacotes](docs/alfa-linux.md), uma [matriz de compatibilidade](docs/compatibilidade.md), [instruções de contribuição](CONTRIBUTING.md) e uma [política de segurança](SECURITY.md).

## Primeira demonstração

Use uma toolchain Rust estável com Cargo, rustfmt e Clippy. Na raiz do projeto, execute:

```sh
cargo run --locked -p apollo-cli -- tokens fixtures/primeira-pagina.html
cargo run --locked -p apollo-cli -- tree fixtures/primeira-pagina.html
cargo run --locked -p apollo-cli -- text fixtures/primeira-pagina.html
```

`tokens` mostra como a leitura separa tags, atributos e texto. `tree` mostra como o motor organiza esses elementos numa árvore, inclusive com o fechamento implícito dos parágrafos da fixture. `text` percorre a árvore e mostra o conteúdo legível.

A biblioteca em `engine/` concentra o processamento usado pela CLI e pela janela. A CLI em `cli/` lê arquivos UTF-8 de até 1 MiB, aceita BOM inicial e tem limite de 128 elementos abertos no motor. O subconjunto inclui atributos com e sem aspas, comentários, elementos vazios e algumas regras de fechamento implícito para parágrafos e itens de lista. As referências com ponto e vírgula aceitas são `amp`, `lt`, `gt`, `quot`, `apos`, `nbsp` e referências numéricas dentro do limite do analisador. Scripts e estilos ficam fora da saída textual. O modo textual continua disponível para isolar e diagnosticar a etapa de HTML.

## Janela no Linux

Instale SDL2, SDL2_ttf, pkg-config e DejaVu Sans. No Debian ou Ubuntu, os pacotes são `libsdl2-dev`, `libsdl2-ttf-dev`, `pkg-config` e `fonts-dejavu-core`. No Arch, use `sdl2` ou `sdl2-compat`, `sdl2_ttf`, `pkgconf` e `ttf-dejavu`. O caminho da fonte pode ser configurado em `APOLLO_FONT`.

```sh
cargo run --locked -p apollo-cli --features desktop -- window fixtures/pagina-estilizada.html
```

Redimensione a janela para recalcular as quebras de linha. Use a roda, as setas, Page Up, Page Down, Home ou End para rolar. Os links abrem arquivos HTML relativos dentro da pasta inicial. Use Voltar ou Backspace para retornar, F5 para recarregar e Esc para fechar.

O motor calcula a cascata por especificidade, ordem de origem no documento e estilo em atributo. O subconjunto inicial aceita seletores de tag, classe e ID, combinadores de filho direto e descendente, `:first-child`, listas de seletores e regras em `<style>`. As propriedades incluem `display`, `color`, `background-color`, `font-size`, `margin`, `padding`, `width`, `max-width`, `height` e `box-sizing`. O modelo de blocos aceita valores por lado, margens horizontais automáticas e larguras em px ou em porcentagem. As cores são nomes básicos ou valores hexadecimais de três ou seis dígitos. Cor e tamanho do texto são herdados. O layout simplifica margens, fluxo de texto e caixas e usa uma única família de fonte. Folhas externas, regras condicionais e JavaScript ficam para marcos posteriores.

A primeira medição do build release no Linux sob Xvfb, com a fixture e janela de 900 × 650, registrou cerca de 67 MiB de PSS e 121 MiB de RSS após o desenho. A captura usada no teste incluiu sondagem e esperas fixas, então essa execução serve para validar a janela e medir memória, sem estabelecer uma meta de tempo de inicialização.

## Navegação de teste por HTTP e HTTPS

O modo `window-url` aceita endereços IP de loopback, como `127.0.0.1` e `[::1]`. Ele requer Bubblewrap em `/usr/bin/bwrap`, `prlimit` do util-linux e namespaces de usuário disponíveis no Linux. Primeiro, verifique o ambiente:

```sh
cargo run --locked -p apollo-cli --features desktop -- check-sandbox
```

Em outro terminal, sirva as páginas de exemplo:

```sh
python3 -m http.server 8765 --bind 127.0.0.1 --directory fixtures
```

Abra a página e siga o link na janela:

```sh
cargo run --locked -p apollo-cli --features desktop -- window-url http://127.0.0.1:8765/pagina-estilizada.html
```

O Apollo busca o documento HTML solicitado, com corpo UTF-8 de até 1 MiB, até quatro redirecionamentos e prazo de quatro segundos por navegação. No modo de loopback, links e redirecionamentos devem manter esquema, IP e porta. O cliente usa `reqwest` com rustls e as raízes públicas fornecidas pela biblioteca. Certificados não confiáveis são rejeitados e proxies do ambiente ficam desativados. O modo de teste busca o HTML sob demanda e opera sem telemetria. [Documentação do cliente HTTP](https://docs.rs/reqwest/0.12.28/reqwest/blocking/struct.ClientBuilder.html)

### Isolamento experimental

Antes de buscar o documento, o navegador verifica se o renderizador isolado consegue iniciar e responder. O processo principal mantém a rede e a janela. O renderizador recebe HTML por pipe e devolve uma lista tipada de comandos de pintura. Em `window-js`, ele acompanha o documento aberto. O processo tem namespaces separados, inclusive o de rede, ambiente limpo e montagens somente de leitura para o executável, a fonte e os diretórios de bibliotecas do sistema. A configuração dispensa acesso à pasta pessoal, à sessão gráfica e ao perfil do navegador. [Bubblewrap](https://github.com/containers/bubblewrap/blob/main/README.md)

O processo principal valida o tamanho, a versão e os campos da resposta. O renderizador tem prazo de três segundos, dois segundos de CPU, 512 MiB de espaço de endereçamento virtual por processo e resposta de até 16 MiB. A interface continua processando eventos durante a busca e conserva a última página desenhada se a busca ou a renderização falhar. Use F5 para recarregar ou siga de novo o link. O modo `window` de arquivos locais continua usando o motor no processo principal.

Na versão de desenvolvimento, use `Ctrl+L` no modo `window-url` para digitar outro endereço de loopback e `Enter` para abrir. `Esc` cancela a edição. A pré-release `0.1.0-alpha.1` usa navegação em loopback. O modo experimental HTTPS público está na branch de desenvolvimento.

## Recursos externos e navegação experimental

Com o servidor Python de exemplo ativo, abra esta página para testar CSS externo, PNG, Flexbox e um formulário:

```sh
cargo run --locked -p apollo-cli --features desktop -- window-url http://127.0.0.1:8765/recursos-externos.html
```

Use `Tab` e `Shift+Tab` para mover o foco, `Enter` para ativar o controle selecionado, `Backspace` para voltar e `Alt+→` para avançar. No campo do formulário, escreva o valor e confirme com `Enter`. Depois selecione **Enviar** e pressione `Enter` novamente.

O navegador aceita até 64 referências por documento, com 128 KiB por CSS, 512 KiB por imagem comprimida e 6 MiB no total. Até seis buscas rodam ao mesmo tempo, sob um prazo comum de quatro segundos. O renderizador reconhece PNG, JPEG e SVG pelo conteúdo do arquivo e reduz cada imagem a no máximo 256 mil pixels, com 16 MiB de RGBA por página. `<svg>` inline também é desenhado, com no máximo um quarto desse orçamento. Para páginas com carregamento tardio, o motor usa `data-src` ou a opção de `srcset` mais próxima de 640 px quando `src` falta ou é um marcador `data:`. Os atributos `width` e `height` de `<img>` definem o tamanho quando o CSS não define. A página usa o texto alternativo se uma imagem estiver ausente ou for recusada.

Para experimentar a Web pública, use o modo separado:

```sh
cargo run --locked -p apollo-cli --features desktop -- window-web https://example.com/
```

O diagnóstico da sandbox precisa passar antes de abrir a janela pública e verifica também a decodificação PNG no processo isolado. O modo usa HTTPS na porta 443, sem proxy, e recusa nomes locais ou endereços privados e especiais retornados pelo DNS. Links acionados pelo usuário podem abrir outro domínio HTTPS. CSS e imagens podem vir de outros domínios HTTPS públicos e passam pelo [escudo](#escudo-de-anúncios-e-rastreadores). Formulários e redirecionamentos da página mantêm a origem. Os caches do modo público usam um diretório separado dos caches de loopback. [Política de segurança](SECURITY.md)

## Barra de navegação

Use **Voltar**, **Avançar** e **Recarregar** na barra do topo. Os atalhos são `Alt+←`, `Alt+→` e `F5`. Nos modos em rede, clique no campo de endereço ou use `Ctrl+L`. Pressione `Enter` para abrir e `Esc` para cancelar.

No modo `window-web`, digite um domínio como `example.com` para abrir por HTTPS ou escreva palavras-chave para pesquisar no Google. A consulta é enviada ao provedor somente ao confirmar com `Enter`. O Google pode pedir JavaScript para mostrar os resultados. O modo público ainda não executa JavaScript, então essa página pode aparecer no lugar dos resultados. Nos modos `window-url` e `window-js`, o campo aceita endereços de loopback.

## JavaScript local com QuickJS-NG

O modo experimental `window-js` executa JavaScript inline em páginas de loopback. Com o servidor de exemplo em execução, abra o contador e clique no botão ou use `Tab` seguido de `Enter`.

```sh
cargo run --locked -p apollo-cli --features desktop -- check-javascript
cargo run --locked -p apollo-cli --features desktop -- window-js http://127.0.0.1:8765/javascript-local.html
```

O QuickJS-NG roda em um renderizador isolado que mantém um contexto por documento aberto. A ponte oferece `document.getElementById`, `querySelector`, `querySelectorAll`, `textContent`, `className`, `DOMContentLoaded`, `document.readyState` e listeners de clique. Use `<button type="button" id="...">` para receber cliques. Microtarefas de `Promise` são processadas após cada script inline e evento. Texto e classes são aplicados ao DOM Rust antes da pintura quando o trabalho termina dentro dos limites. O runtime tem 32 MiB de heap, pilha de 512 KiB e orçamento de 100 ms por execução inicial ou clique. O sistema mantém o limite acumulado de 2 s de CPU por processo isolado.

Cada clique é entregue uma vez ao contexto existente. Redimensionar recalcula o layout com o DOM atual. Recarregar, navegar, fechar ou hibernar encerra o contexto daquele documento. Uma falha de script preserva o último DOM válido e requer `F5` para retomar os eventos JavaScript. APIs de rede e armazenamento para JavaScript e execução de scripts em páginas públicas ficam fora deste modo.

A [demonstração de seletores e módulos](fixtures/javascript-modules.html) encontra um elemento sem ID e muda sua classe e texto usando um módulo importado. Abra-a com `window-js http://127.0.0.1:8765/javascript-modules.html`. Os seletores do DOM reutilizam o subconjunto CSS do motor, incluindo listas, filho direto, descendente e `:first-child`. O resultado de `querySelectorAll` é um array estático e os objetos mantêm identidade no documento. Referências a elementos removidos passam a ter `isConnected` falso. A ponte indexa até 256 elementos por documento.

O modo local aceita scripts clássicos externos e módulos inline ou externos. O processo principal busca arquivos UTF-8 da mesma origem com MIME JavaScript, até 64 KiB por arquivo, 12 URLs e 512 KiB de JavaScript externo no total. Scripts são buscados pela URL final, sem redirecionamento. O renderizador compila os módulos para descobrir dependências estáticas e executa o código a partir das fontes já recebidas. Importar uma URL nova em tempo de execução não dispara uma requisição. A ordem experimental executa scripts clássicos na ordem do documento e módulos antes de `DOMContentLoaded`.

A [demonstração de temporizadores](fixtures/javascript-timers.html) usa `setTimeout` e `clearTimeout`. Abra-a com `window-js http://127.0.0.1:8765/javascript-timers.html`. A mensagem muda de cor quando o callback dispara. O botão cancela a atualização pendente.

Cada documento aceita até 32 temporizadores de disparo único, com atrasos entre 10 ms e 60 s e callbacks do tipo função. Somente a aba ativa recebe callbacks. Uma aba em segundo plano pode entregar timers vencidos ao voltar a ficar ativa. Recarregar ou hibernar cancela a fila do documento anterior. Cada callback, junto de suas microtarefas, tem o mesmo orçamento de 100 ms dos cliques.

## Escudo de anúncios e rastreadores

No modo `window-web`, o navegador aceita CSS e imagens de outros domínios HTTPS públicos. Antes de cada conexão, dois motores independentes verificam o endereço. O de anúncios usa a [EasyList](https://easylist.to/) e o de rastreadores usa a EasyPrivacy. A página pedida pelo usuário nunca é bloqueada. Requisições a outro domínio registrável seguem sem cookies, e parâmetros de rastreio como `utm_*`, `fbclid` e `gclid` são removidos do endereço antes da navegação.

A barra mostra quantos anúncios e rastreadores foram bloqueados na página. `F12` pausa o escudo na aba atual e recarrega a página. Pressione de novo para reativar.

As listas ficam em [`filters/`](filters/README.md), com regras de rede e de ocultação de elementos. Antes de desenhar, o renderizador informa as classes e os ids da página, e o escudo responde com os seletores de anúncio que devem sumir, como caixas de publicidade vazias. Sem JavaScript na Web pública, scriptlets e filtros procedurais não teriam efeito e ficam de fora. A compilação converte as listas para o formato binário do [adblock-rust](https://github.com/brave/adblock-rust), que o executável embute e carrega em cerca de 2 ms, com cerca de 6 MiB de memória. O motor do Apollo original, com as listas dele, ocupa cerca de 18 MiB e leva 25 ms. Para usar listas mais recentes sem recompilar, execute:

```sh
cargo run --locked -p apollo-cli --features desktop -- update-filters
```

Na janela, o painel de recursos (`F2`) mostra há quantos dias as listas foram atualizadas e tem o botão **Atualizar listas** (ou `Ctrl+U` com o painel aberto). O download roda em segundo plano e a página seguinte já usa as listas novas. As listas ficam em `~/.local/share/apollo-web/filters` e têm prioridade sobre as embutidas.

O navegador não atualiza as listas sozinho, para não abrir conexões que o usuário não pediu. Quando elas passam de 30 dias, um aviso aparece no canto inferior direito, sem bloquear a página, com **Atualizar agora** (`Enter`) e **Ignorar por 14 dias** (`Esc`). Para não incomodar, o aviso aparece no máximo uma vez por sessão, e a escolha de ignorar fica gravada no perfil.

## Bloqueio de rastreadores por lista local

Defina `APOLLO_BLOCKLIST` com o caminho para um arquivo UTF-8 antes de abrir o navegador. A lista vale para todos os workspaces nos modos em rede. Cada linha aceita um domínio ou IP e, opcionalmente, um caminho. Linhas vazias e comentários iniciados por `#` são ignorados.

```text
# Domínio inteiro e seus subdomínios
tracker.example
# /collect e caminhos abaixo, como /collect/pixel
site.example/collect
# Regra para teste local, válida em qualquer porta
127.0.0.1/tracking
```

```sh
APOLLO_BLOCKLIST="$PWD/bloqueios.txt" \
  cargo run --locked -p apollo-cli --features desktop -- window-url http://127.0.0.1:8765/
```

O navegador verifica a lista antes de consultar o cache ou abrir conexão, inclusive para subrecursos e redirecionamentos. A regra de caminho distingue maiúsculas de minúsculas e ignora os parâmetros de consulta. Reinicie o navegador para aplicar mudanças no arquivo. A lista é fornecida pelo usuário, com até 4096 regras e 256 KiB. O bloqueio acompanha somente as regras configuradas.

## Favoritos e histórico local

Nos modos `window-url`, `window-js` e `window-web`, cada workspace tem sua própria lista de favoritos e seu próprio histórico. Os dados ficam em `$XDG_DATA_HOME/apollo-web` ou `~/.local/share/apollo-web`, em diretórios separados por modo.

| Ação | Atalho |
| --- | --- |
| Adicionar ou remover a página atual dos favoritos | `Ctrl+D` |
| Abrir favoritos | `Ctrl+Shift+B` |
| Abrir histórico | `Ctrl+H` |
| Selecionar, abrir, excluir um item ou fechar o painel | `↑` / `↓`, `Enter`, `Delete`, `Esc` |
| Ativar ou desativar o registro de novas visitas | `F8` no painel de histórico |
| Limpar o histórico do workspace atual | `Ctrl+Delete` no painel de histórico |

O histórico começa desativado. Quando ativado, guarda até 256 endereços distintos das navegações concluídas, por ordem da última visita, sem parâmetros de consulta ou fragmentos. Desativar o registro mantém os endereços já gravados até que você os limpe. Cada workspace aceita até 128 favoritos. Salvar um favorito mantém os parâmetros de consulta para abrir o endereço escolhido.

## Workspaces e limites de recursos

Os controles ficam disponíveis no modo `window-url`. A janela começa em **Pessoal**; `Ctrl+2` abre **Trabalho** na URL inicial e `Ctrl+1` retorna. `Ctrl+T` abre a URL atual em outra aba no mesmo workspace. Use `Ctrl+Tab` para alternar entre abas do workspace e `Ctrl+W` para fechar a aba. O protótipo comporta até 12 abas por janela.

As abas do mesmo workspace compartilham cookies em memória. Cada workspace tem sua própria sessão e seus próprios caches. Cookies duram até fechar o navegador ou usar `F11` no painel do workspace. Após limpar, use `F5` para atualizar a página exibida.

Abra o painel com `F2`:

| Controle | Teclas no painel | Configuração inicial |
| --- | --- | --- |
| Cache em disco por workspace | `F3` diminui e `F4` aumenta | `APOLLO_CACHE_MIB`, de 0 a 256. Padrão 0. |
| Cache em RAM por workspace | `F9` diminui, `F10` aumenta e `F8` limpa | `APOLLO_MEMORY_CACHE_MIB`, de 0 a 64. Padrão 0. |
| Meta de memória da janela | `F6` diminui e `F7` aumenta | `APOLLO_RAM_MIB`, de 0 a 4096. Padrão 128. O valor 0 desativa a hibernação automática. |

As teclas alteram os valores da sessão atual. As variáveis de ambiente permitem escolher valores exatos para cada inicialização. Com o servidor de exemplo em execução, use uma meta baixa para exercitar a hibernação:

```sh
APOLLO_RAM_MIB=1 APOLLO_CACHE_MIB=8 APOLLO_MEMORY_CACHE_MIB=4 \
  cargo run --locked -p apollo-cli --features desktop -- window-url http://127.0.0.1:8765/pagina-estilizada.html
```

O cache optativo só guarda respostas HTML HTTP 200 a requisições sem cookies com `Cache-Control: public, max-age=...`. Respostas com `Set-Cookie`, `Vary`, `private`, `no-store` ou `no-cache` ficam fora da política. O cache em disco usa `$XDG_CACHE_HOME/apollo-rust/http` ou `~/.cache/apollo-rust/http`, em subdiretórios por workspace. A cota mede os bytes dos arquivos de resposta. Ao diminuir a cota, o Apollo remove as entradas mais antigas até caber no orçamento. Com zero, esvazia o cache do workspace. `F5` busca uma versão nova na rede. O servidor Python da demonstração serve páginas sem a política explícita de cache, então o contador permanece em zero com essas fixtures.

A meta usa o PSS do processo principal quando disponível, o heap reportado pelos contextos JavaScript e a estimativa da memória retida pelas abas e caches. Sob pressão, o Apollo limpa cache em RAM e hiberna as abas inativas menos recentes. Uma aba hibernada descarta o HTML e os comandos de pintura, conserva URL, histórico e rolagem, e recarrega ao ser selecionada. A aba ativa e aquelas com carregamento em curso ficam fora da hibernação. A meta pode ser excedida pelo consumo da janela ou por trabalho em andamento.

Em um Linux com systemd e controlador de memória disponível para o usuário, o sistema pode aplicar um teto ao navegador e aos seus processos filhos. O painel mostra o teto efetivo detectado no cgroup. Compile antes de abrir o navegador no escopo:

```sh
cargo build --locked -p apollo-cli --features desktop
systemd-run --user --scope -p MemoryMax=256M \
  target/debug/apollo window-url http://127.0.0.1:8765/pagina-estilizada.html
```

Ao atingir o teto, o kernel pode encerrar processos do escopo. Esse controle é independente da meta ajustada no painel.

## Verificação

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-features --all-targets -- -D warnings
cargo test --locked --workspace --all-features
```

A versão em desenvolvimento `0.1.0-alpha.2` inclui quatro pares de referência importados de uma [revisão fixa do Web Platform Tests](engine/tests/wpt/README.md). Cada par compara as listas de pintura com a mesma métrica de texto e largura de janela.

Os testes unitários verificam atributos, entidades, Unicode, recuperação da árvore e limites de entrada. O teste da CLI roda a mesma página nos três modos e compara a saída textual esperada. Com o recurso `desktop`, a suíte também verifica geometria, cores rasterizadas em pixels selecionados e navegação entre as duas páginas locais. A suíte de rede usa servidores loopback e cobre redirecionamentos, limite de resposta, rejeição de certificado e recuperação de falha no transporte do IPC. A suíte também cobre MIME de subrecursos, recusa de anexos, limites do decodificador PNG, política DNS e foco de formulários. Os testes de recursos cobrem separação e limpeza de cookies, cache por workspace, redução de cota entre instâncias e descarte e retomada de abas sob pressão.

Licença [GPL-3.0-or-later](LICENSE).
