# Segurança do Apollo Rust

## Versões e escopo

A pré-release `0.1.0-alpha.1` aceita HTTP e HTTPS em loopback. A versão de desenvolvimento oferece `window-web` como modo experimental HTTPS público. A navegação automática conserva a origem e a conexão usa apenas endereços públicos retornados pelo resolvedor. Arquivos abertos pelo modo `window` são tratados no processo principal e fazem parte do fluxo de desenvolvimento com arquivos locais de confiança.

O processo principal verifica se o renderizador isolado inicia antes de buscar um documento. O renderizador tem rede isolada, montagens somente de leitura, ambiente limpo e limites de execução. O processo principal valida as mensagens IPC recebidas. O comando `apollo check-sandbox` verifica a decodificação PNG, a renderização, o transporte e a ausência de acesso a um arquivo privado e a um serviço de loopback do processo principal.

Os testes de sandbox verificam essa política nas plataformas registradas no [roteiro do alfa](docs/alfa-linux.md). Eles cobrem as propriedades verificadas pelo diagnóstico. O modo `window-web` exige que o diagnóstico passe antes da primeira busca. URLs `file:`, protocolos externos, credenciais embutidas e downloads ficam bloqueados no modo em rede. O navegador examina os endereços DNS antes da conexão, desativa proxies e valida o certificado TLS. Downloads ficam fora de `window-web`.

### JavaScript

Em `window-web`, JavaScript fica desligado até que o usuário o ligue para um site com `Ctrl+J`. A escolha vale para o host, fica gravada no workspace e pode ser desfeita com o mesmo atalho. O modo `window-js` liga JavaScript em todas as páginas de loopback. Com JavaScript em qualquer modo, `window-web` exige que o diagnóstico `check-javascript` passe antes da primeira busca.

O QuickJS-NG roda dentro do renderizador isolado, que não tem rede, arquivos do usuário nem processos. `crypto.getRandomValues` e `crypto.randomUUID` usam entropia do sistema operacional, e `crypto.subtle.digest` calcula SHA-256, SHA-384 e SHA-512 com a crate `sha2`, porque os sites geram com elas os nonces e verificadores PKCE do login. Um `iframe` nunca carrega: seu `contentWindow` descarta mensagens e `contentDocument` é `null`, como num frame de outra origem. Os scripts só alcançam a página pelas funções da ponte, que editam o DOM do renderizador e enfileiram pedidos para o processo principal. Não há `require`, `process`, `Deno`, WebSocket, Workers, `iframe` com conteúdo nem acesso a arquivos. Cada documento tem 192 MiB de heap, pilha de 1 MiB, 1,5 s por script ao carregar e 6 s para todos, e 400 ms por evento, timer ou resposta. O processo do documento tem 1 GiB de espaço de endereçamento e 120 s de CPU acumulada. Um script que estoura o prazo é interrompido e a página segue com os demais. Esgotar o heap encerra o JavaScript daquele documento. O processo principal valida tamanho e formato de cada resposta do renderizador e trata essas respostas como não confiáveis.

Scripts, imagens, folhas de estilo, `fetch` e `XMLHttpRequest` pedidos por scripts passam pelo processo principal, com as mesmas regras dos sub-recursos da página: HTTPS público, verificação de DNS, lista de bloqueio do usuário e escudo de anúncios e rastreadores. Requisições para outra origem nunca levam cookies, aceitam apenas `GET`, `HEAD` e `POST`, e a resposta só chega ao script quando o servidor autoriza com `Access-Control-Allow-Origin`. Cabeçalhos como `Cookie`, `Origin`, `Referer` e `Host` não podem ser definidos por scripts. Requisições da mesma origem usam os cookies HTTP do workspace. `navigator.sendBeacon` não envia nada.

`document.cookie` e `localStorage` ficam na memória do workspace, separados por origem, e somem ao fechar o navegador ou ao limpar os cookies do workspace (`F11` no painel de recursos). Cookies criados por scripts nunca são enviados a servidores, e scripts não leem cookies HTTP. Cada origem tem até 5 MiB nesses dados. `sessionStorage` vive só enquanto o documento está aberto.

Scripts externos exigem MIME JavaScript e URL sem redirecionamento, com até 1 MiB por arquivo e 6 MiB por página. A descoberta de módulos roda por compilação no processo isolado, e o carregador recebe apenas fontes já entregues pelo processo principal; módulos importam só da origem da página. [Reservas IPv4](https://www.iana.org/assignments/iana-ipv4-special-registry) · [Reservas IPv6](https://www.iana.org/assignments/iana-ipv6-special-registry)

Favoritos e histórico ficam em arquivos locais separados por workspace e modo de navegação. O histórico só começa a gravar depois de ser ativado e omite parâmetros de consulta e fragmentos. Favoritos são gravados por ação explícita e preservam a consulta. Os arquivos são gravados com permissões de leitura e escrita exclusivas do usuário e são manipulados pelo processo principal.

## Relatar uma falha

Use a opção **Report a vulnerability** na aba **Security** para enviar o relato de forma privada. [Canal de segurança do Apollo Web](https://github.com/davidosanjoss/apollo-web/security/advisories/new) Para uma cópia privada, envie a descrição diretamente ao responsável pela distribuição por um canal privado acordado com ele. Inclua a versão, a distribuição e o comportamento observado. Use exemplos mínimos com dados fictícios.

A triagem determina as versões afetadas, prepara um teste de regressão e coordena a divulgação com quem reportou. Nos casos que exigirem uma correção, o aviso acompanhará a versão corrigida e indicará os passos de atualização.

## Dependências

A CI verifica o `Cargo.lock` contra a base [RustSec](https://rustsec.org/) a cada mudança de dependências e toda segunda-feira. Vulnerabilidades, pacotes sem manutenção e versões retiradas falham a verificação. Para repetir localmente, instale `cargo-audit` e rode `cargo audit --deny warnings`. Os decodificadores de imagem, o resvg para SVG e o parser de HTML e CSS recebem dados da Web apenas dentro do renderizador isolado, com limites de memória, CPU e tempo, para que uma falha em uma dependência fique contida na sandbox. O resvg é compilado sem texto e sem decodificadores próprios, e referências externas em SVG não são resolvidas, então um SVG não consegue ler arquivos nem abrir conexões. Fontes da Web não são baixadas: o texto usa só as fontes instaladas, montadas somente leitura na sandbox. As listas de bloqueio são baixadas somente por HTTPS a partir de `easylist.to`, com limite de tamanho, verificação do cabeçalho e gravação atômica no perfil.
