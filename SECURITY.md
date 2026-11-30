# Segurança do Apollo Rust

## Versões e escopo

A pré-release `0.1.0-alpha.1` aceita HTTP e HTTPS em loopback. A versão de desenvolvimento oferece `window-web` como modo experimental HTTPS público. A navegação automática conserva a origem e a conexão usa apenas endereços públicos retornados pelo resolvedor. Arquivos abertos pelo modo `window` são tratados no processo principal e fazem parte do fluxo de desenvolvimento com arquivos locais de confiança.

O processo principal verifica se o renderizador isolado inicia antes de buscar um documento. O renderizador tem rede isolada, montagens somente de leitura, ambiente limpo e limites de execução. O processo principal valida as mensagens IPC recebidas. O comando `apollo check-sandbox` verifica a decodificação PNG, a renderização, o transporte e a ausência de acesso a um arquivo privado e a um serviço de loopback do processo principal.

Os testes de sandbox verificam essa política nas plataformas registradas no [roteiro do alfa](docs/alfa-linux.md). Eles cobrem as propriedades verificadas pelo diagnóstico. O modo `window-web` exige que o diagnóstico passe antes da primeira busca. URLs `file:`, protocolos externos, credenciais embutidas e downloads ficam bloqueados no modo em rede. O navegador examina os endereços DNS antes da conexão, desativa proxies e valida o certificado TLS. Downloads e JavaScript ficam fora de `window-web`. O modo `window-js` é exclusivo para loopback. QuickJS-NG roda dentro da sandbox com limites de heap, pilha e tempo. A ponte oferece leitura e escrita de texto e classes CSS, eventos de clique e de documento pronto, temporizadores de disparo único e microtarefas de Promise sob o mesmo orçamento de tempo, e o diagnóstico `check-javascript` verifica cliques e redimensionamento no mesmo processo. O IPC persistente limita o tamanho das mensagens e o tempo de resposta. Falhas de script invalidam o contexto e preservam o último DOM válido. Scripts externos exigem a mesma origem, MIME JavaScript e URL sem redirecionamento. A descoberta de módulos roda por compilação no processo isolado. O carregador QuickJS recebe apenas fontes já entregues pelo processo principal. [Reservas IPv4](https://www.iana.org/assignments/iana-ipv4-special-registry) · [Reservas IPv6](https://www.iana.org/assignments/iana-ipv6-special-registry)

Favoritos e histórico ficam em arquivos locais separados por workspace e modo de navegação. O histórico só começa a gravar depois de ser ativado e omite parâmetros de consulta e fragmentos. Favoritos são gravados por ação explícita e preservam a consulta. Os arquivos são gravados com permissões de leitura e escrita exclusivas do usuário e são manipulados pelo processo principal.

## Relatar uma falha

Use a opção **Report a vulnerability** na aba **Security** para enviar o relato de forma privada. [Canal de segurança do Apollo Web](https://github.com/davidosanjoss/apollo-web/security/advisories/new) Para uma cópia privada, envie a descrição diretamente ao responsável pela distribuição por um canal privado acordado com ele. Inclua a versão, a distribuição e o comportamento observado. Use exemplos mínimos com dados fictícios.

A triagem determina as versões afetadas, prepara um teste de regressão e coordena a divulgação com quem reportou. Nos casos que exigirem uma correção, o aviso acompanhará a versão corrigida e indicará os passos de atualização.

## Dependências

A CI verifica o `Cargo.lock` contra a base [RustSec](https://rustsec.org/) a cada mudança de dependências e toda segunda-feira. Vulnerabilidades, pacotes sem manutenção e versões retiradas falham a verificação. Para repetir localmente, instale `cargo-audit` e rode `cargo audit --deny warnings`. Os decodificadores de imagem e o parser de HTML e CSS recebem dados da Web apenas dentro do renderizador isolado, com limites de memória, CPU e tempo, para que uma falha em uma dependência fique contida na sandbox. As listas de bloqueio são baixadas somente por HTTPS a partir de `easylist.to`, com limite de tamanho, verificação do cabeçalho e gravação atômica no perfil.
