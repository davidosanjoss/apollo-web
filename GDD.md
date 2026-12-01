# GDD do Apollo Rust

Versão 0.1 · Proposta para revisão

## Visão do produto

Criar um navegador de código aberto, com motor de renderização e interface próprios, escritos principalmente em Rust. O Apollo Rust deve iniciar rápido, manter a interface responsiva sob pressão de memória, dar ao usuário controle sobre o armazenamento e operar sem telemetria ou envio automático de diagnósticos.

O Apollo original usa Chromium via Electron. As referências de produto são a hibernação de abas, as sessões isoladas por workspace e os controles de privacidade. O repositório original também contém um protótipo local em Rust, `engine-lab`, que lê HTML UTF-8, exibe tokens e árvore e renderiza texto no terminal. O protótipo aceita um subconjunto com tags sem atributos e fechamento explícito. Ele oferece um caso concreto para a primeira demonstração. O eventual reaproveitamento de código fica para a decisão sobre origem e licença.

## O que faremos do zero

O projeto implementará a cadeia HTML → DOM → estilos CSS → layout → lista de pintura, além da política de navegação, gerenciamento de abas, interface, regras de privacidade e gestão de recursos. Chromium, Gecko, WebKit e WebViews ficam fora da implementação do motor. A proposta prevê bibliotecas especializadas para janela, desenho, fontes, codecs, criptografia e protocolos de rede. Cada dependência será escolhida considerando manutenção, licença, superfície de ataque e custo de memória.

A proposta de plataforma inicial é Linux desktop. Um executável de linha de comando exercita o mesmo motor da interface gráfica para facilitar testes e diagnóstico. A interface contém barra de endereço, abas, voltar, avançar, recarregar, parar, indicador de segurança, mensagens de erro e configurações de recursos. Foco visível e navegação por teclado entram junto com a interface.

## Arquitetura

| Componente | Responsabilidade |
| --- | --- |
| Interface e processo principal | Entrada do usuário, abas, histórico de navegação, permissões e recuperação de falhas |
| Motor de documento | Tokenização, construção do DOM, estilos, geometria, hit testing e comandos de pintura |
| Renderizador isolado | Processar conteúdo de página com privilégios mínimos e enviar resultados pelo IPC |
| Rede e armazenamento | Resolver e buscar recursos, validar TLS, aplicar política de origem e manter cache e sessões |
| Gerenciador de recursos | Medir consumo, aplicar orçamentos e coordenar descarte de cache e hibernação |

O processo principal mantém a autoridade sobre acesso a arquivo, rede e armazenamento. O renderizador recebe somente os recursos autorizados. O IPC usa mensagens tipadas com tamanho limitado. A topologia de processos, a tecnologia de janela e o backend gráfico serão escolhidos com protótipos pequenos e medidas no sistema-alvo.

## Privacidade e segurança

- Nenhuma telemetria, relatório automático de falhas, identificador de instalação enviado ou serviço remoto de sugestões. Logs de diagnóstico ficam locais, evitam URLs completas e dados sensíveis e podem ser exportados pelo usuário.
- Navegar, buscar e resolver nomes envolve tráfego necessário com sites, mecanismos de busca e serviços de DNS. Verificações de atualização, se oferecidas, começam manuais. A interface explica cada função que gera conexão fora da navegação solicitada.
- Processos de conteúdo operam em sandbox antes da primeira navegação pública. Se a sandbox falhar ao iniciar, a abertura de páginas remotas fica indisponível. Mensagens IPC, documentos, dimensões de imagens e redirecionamentos têm limites explícitos.
- Validar certificados, distinguir origens, bloquear acesso de páginas remotas a arquivos locais e exigir autorização para permissões. O mesmo site aberto em dois workspaces usa sessões e armazenamento separados.
- Manter inventário de dependências, revisão de código privilegiado e de blocos `unsafe`, canal privado de relato de falhas de segurança e procedimento de correção e atualização. Registrar no modelo de ameaças conteúdo hostil, abuso de recursos e cruzamento entre sessões.

## Controle de cache e RAM

| Controle | Comportamento esperado |
| --- | --- |
| Cache em disco | Limite configurável em MiB e opção de desativar. O limite vale para o cache HTTP contabilizado, com remoção de entradas antigas, recusa de itens acima da cota e ajuste após reduzir o limite. Cookies e dados de sites têm controles próprios. |
| Cache em memória | Orçamento para recursos descartáveis gerenciados pelo motor. A interface mostra o escopo e permite limpar os dados temporários. |
| RAM do navegador | Meta configurável para o conjunto de processos. Sob pressão, liberar caches e hibernar abas elegíveis em segundo plano. Preservar abas ativas e sinalizar quando a meta estiver abaixo do consumo necessário. |
| Teto de RAM do sistema | Investigar cgroup v2 para limitar processos de conteúdo no Linux quando houver suporte e delegação. Exibir disponibilidade e avisar que atingir o teto pode encerrar um processo. |
| Hibernação | Mostrar uso estimado e estado da aba. Guardar URL e posição de rolagem quando possível. Ao reabrir, recarregar a página. Proteger abas com áudio, downloads ou edição quando essas atividades forem detectáveis. |

Medir consumo do conjunto do navegador com uma métrica documentada e usar estimativas identificadas como tal por aba, especialmente quando houver memória compartilhada. Comparar inicialização a frio, memória com uma aba, pressão com várias abas, tempo de retomada e bytes de cache em disco. Fixar máquina de referência, corpus, versões e método em cada comparação. Definir metas numéricas depois das primeiras medições. [Documentação do cgroup v2](https://docs.kernel.org/admin-guide/cgroup-v2.html)

## Etapas e critérios de conclusão

| Etapa | Entrega e motivo | Critério de conclusão |
| --- | --- | --- |
| 0 · Base | Definir licença, plataforma e escopo do motor. Criar workspace Cargo, CI e definição inicial de ameaças. Isso dá uma base reproduzível para medir cada avanço. | Um checkout limpo compila e executa formatação, lint e testes na CI. |
| 1 · HTML local | Criar biblioteca de motor e CLI para inspecionar tokens, DOM e saída textual. Implementar subconjunto documentado com atributos, entidades e recuperação básica de HTML malformado. | Fixtures locais produzem saída determinística. Entradas acima dos limites retornam erro controlado. |
| 2 · CSS e janela | Implementar cascata, layout de blocos e texto, pintura, rolagem e links. Exibir arquivos de teste na janela e ligar a interface ao mesmo motor usado pela CLI. | Uma página local com CSS abre, rola e responde à navegação por link. Testes verificam geometria e saída visual. |
| 3 · Rede e isolamento | Introduzir navegação HTTP/HTTPS, redirecionamentos, política de origens, IPC e sandbox. Começar com servidores de teste locais. | TLS inválido é rejeitado, políticas de isolamento passam em integração e uma falha do renderizador deixa a interface recuperável. Com esses critérios atendidos, habilitar navegação pública no alfa. |
| 4 · Privacidade e leveza | Adicionar sessões por workspace, cache controlável, orçamento de RAM, hibernação e painel local de recursos. | O cache se ajusta após a redução da cota, sessões ficam isoladas e um cenário de pressão libera recursos e permite reabrir a aba. |
| 5 · Alfa aberto | Publicar código e builds experimentais, instruções de contribuição, documentação de compatibilidade e política de segurança. | Um colaborador consegue compilar do zero e repetir os testes e as medições. O release publica o subconjunto web suportado e as limitações conhecidas. |
| 6 · Ampliação da compatibilidade | Priorizar CSS avançado, formulários, acessibilidade de documentos e APIs da Web de acordo com testes e sites escolhidos. Decidir separadamente a estratégia de JavaScript e sua integração ao sandbox. | Cada capacidade tem testes de conformidade e regressão. JavaScript passa por decisão sobre motor próprio ou biblioteca especializada antes da implementação. |

O alfa se destina a páginas estáticas e uso experimental. Aplicações web dependentes de JavaScript, extensões, DRM, sincronização e paridade com o Apollo original ficam para marcos posteriores.

A etapa 3 implementa navegação HTTP/HTTPS em loopback, IPC para um renderizador isolado e recuperação de falhas. A validação para navegação pública fica como condição de lançamento do alfa. O [README](README.md#navegação-de-teste-por-http-e-https) registra o ambiente, as restrições e como reproduzir o teste local.

A etapa 4 entrega os workspaces Pessoal e Trabalho, abas e recuperação por hibernação, caches optativos e um painel local de recursos. O painel mostra o teto do cgroup quando fornecido pelo ambiente. A meta ajustável usa PSS do processo principal e estimativas das abas. Veja os [controles de workspace e recursos](README.md#workspaces-e-limites-de-recursos).

A etapa 5 prepara `0.1.0-alpha.1` para Linux x86_64, com binário, pacote de fontes recompilável sem rede, checksums e documentação de segurança e compatibilidade. O candidato mantém a navegação em loopback. Consulte o [roteiro do alfa](docs/alfa-linux.md).

A etapa 6 começa na versão de desenvolvimento `0.1.0-alpha.2`, com combinadores de filho e descendente, `:first-child` e quatro pares de referência do WPT. O layout passou a calcular largura, altura e espaçamento de caixas com mais precisão, e o modo de teste ganhou edição de endereço por teclado. As próximas entregas dependem da priorização de páginas e recursos do alfa. [Proveniência e método dos testes](engine/tests/wpt/README.md)

O incremento seguinte da etapa 6 acrescenta CSS externo, PNG, Flexbox básico, foco, formulários GET e histórico de avanço. O piloto HTTPS público usa `window-web`, com diagnóstico obrigatório da sandbox e restrições de protocolo, DNS e origem. A primeira integração JavaScript usa QuickJS-NG via `rquickjs`, escolhido após comparar tamanho, partida, memória e execução na sandbox com Boa e V8. O modo de loopback usa scripts inline, DOM mínimo e eventos de clique em um contexto que acompanha o documento de cada aba. O redimensionamento reutiliza o estado e a hibernação libera o processo. `DOMContentLoaded`, microtarefas de Promise e mudanças de classe permitem inicializar e estilizar componentes locais. Temporizadores de disparo único executam callbacks na aba ativa sob os mesmos limites do renderizador. Seletores reutilizam o motor CSS e referências estáveis permitem manipular elementos sem ID. Scripts clássicos externos e módulos são carregados em loopback com validação de origem, MIME e limites de tamanho.

A ampliação seguinte leva o JavaScript à Web pública, ligado por site com `Ctrl+J` e desligado por padrão. A etapa A trouxe os scripts de qualquer origem pública pelo escudo, um DOM mutável completo em Rust com eventos, observadores e laço de tarefas, e redesenho só quando a página muda. A etapa B acrescentou `fetch` e `XMLHttpRequest` pelo processo principal, com CORS e sem cookies entre origens, além de `document.cookie` e `localStorage` na memória do workspace. A etapa C acrescentou geometria sob demanda, `IntersectionObserver`, `transform` por translação, `position: fixed`, recorte por `overflow: hidden` e os combinadores `+` e `~`. O teste de referência continua sendo a capa do O Globo.

## Estratégia de testes

- **Unitários.** Rodar em cada mudança para tokenização, árvore, cascata, layout, regras de origem, contabilização de cache e decisões de hibernação.
- **Integração.** Usar perfis temporários e servidores locais para executar o fluxo completo de navegação, cookies, cache, IPC e recuperação de falhas. Cobrir redução de cota, reinício, abas em pressão de memória e isolamento entre workspaces.
- **Regressão.** Registrar cada falha corrigida com uma entrada mínima e resultado verificável. Usar árvore e geometria como referência padrão e capturas de tela com fontes e ambiente fixados para pintura.
- **Compatibilidade.** Executar um subconjunto versionado do Web Platform Tests conforme as funções forem implementadas. Publicar os casos cobertos e ampliar a cobertura a cada etapa. [HTML Standard](https://html.spec.whatwg.org/multipage/parsing.html) · [Web Platform Tests](https://web-platform-tests.org/)
- **Privacidade, robustez e desempenho.** Verificar ausência de conexões espontâneas em ambiente controlado. Usar testes de propriedades e fuzzing defensivo para parsers e decodificadores com limites de tempo e memória. Registrar linha de base e estabelecer tolerâncias antes de tornar regressões de desempenho bloqueantes.

## Como vamos trabalhar juntos

Você define prioridades e participa das decisões que mudam o produto, como plataforma inicial, licença, quais bibliotecas podem compor o motor e quanta compatibilidade colocar em cada lançamento. Eu conduzo a implementação, testes, investigação de falhas e documentação. Ao fechar cada etapa, mostro uma demonstração reproduzível e explico o que entrou, por que escolhi a abordagem, como verifiquei e qual decisão vem a seguir.

Para decisões com impacto duradouro, registro o problema, opções, impacto e escolha antes de consolidar a implementação. Escolhas internas reversíveis avançam durante o desenvolvimento e aparecem no resumo da etapa. A primeira revisão cobre três pontos.

| Decisão | Proposta inicial | Impacto |
| --- | --- | --- |
| Plataforma | Começar pelo Linux desktop | Concentra o trabalho inicial de sandbox, janela e medição em um ambiente. |
| Limites do motor próprio | Implementar HTML, DOM, CSS, layout e pintura do projeto e usar bibliotecas especializadas de infraestrutura | Preserva o objetivo de criar o motor e evita reimplementar criptografia, fontes e integração com o sistema. |
| Origem do código e licença | Considerar GPL-3.0-or-later, a licença declarada no Apollo original e no manifesto do laboratório. Confirmar a origem dos trechos reaproveitados antes de incorporá-los. | A escolha orienta o reaproveitamento e as condições de contribuição e distribuição. |

A primeira demonstração será a CLI abrindo uma fixture HTML e mostrando tokens, árvore e texto. Ela permite acompanhar cada transformação antes de introduzir CSS, janela ou rede.

A primeira entrega de recursos do Apollo original adiciona favoritos e histórico persistentes por workspace e modo de navegação. A gravação do histórico é opcional e começa desativada. A interface permite abrir e remover endereços, pausar o registro e limpar a lista local.

O escudo segue o modelo do Apollo original, com regras de rede e de ocultação de elementos, com motores separados para anúncios (EasyList) e rastreadores (EasyPrivacy), cookies de terceiros bloqueados e limpeza de parâmetros de rastreio. Para ficar mais leve, o Apollo Web descarta scriptlets e filtros procedurais, compila as listas no build e não atualiza sozinho. A medição registrou cerca de 6 MiB e 2 ms na partida, contra cerca de 18 MiB e 25 ms do motor do Apollo com as listas dele. O processo principal recebe só os nomes de classe e id do documento e envia ao renderizador os seletores que devem sumir. O teste com a página inicial do O Globo orientou o incremento seguinte: imagens JPEG de outros domínios, `srcset` e `data-src`, busca paralela, `@media`, `var()` e mais unidades e cores no CSS. Depois vieram SVG pelo resvg na sandbox, grid, posicionamento absoluto e relativo, carrosséis sem script e famílias de fonte mapeadas para as fontes instaladas. O resvg foi aprovado pelo usuário como dependência; fontes da Web ficaram fora para não interpretar arquivos de fonte da rede. O primeiro bloqueio de rastreadores usa uma lista local controlada pelo usuário. O processo principal verifica domínios e caminhos antes do cache e da rede, inclusive para subrecursos e redirecionamentos. Regras de caminho permitem bloquear pontos de coleta servidos na mesma origem da página.
