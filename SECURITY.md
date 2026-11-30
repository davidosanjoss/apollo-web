# Segurança do Apollo Rust

## Versões e escopo

A versão de referência é a `0.1.0-alpha.1`. O modo em rede aceita exclusivamente HTTP e HTTPS com IP de loopback. Links e redirecionamentos permanecem na mesma origem. Arquivos abertos pelo modo `window` são tratados no processo principal e fazem parte do fluxo de desenvolvimento com arquivos locais de confiança.

O processo principal verifica se o renderizador isolado inicia antes de buscar um documento. O renderizador tem rede isolada, montagens somente de leitura, ambiente limpo e limites de execução. O processo principal valida as mensagens IPC recebidas. O comando `apollo check-sandbox` verifica a renderização, o transporte e a ausência de acesso a um arquivo privado e a um serviço de loopback do processo principal.

Os testes de sandbox verificam essa política nas plataformas registradas no [roteiro do alfa](docs/alfa-linux.md). Eles cobrem as propriedades verificadas pelo diagnóstico. O acesso à Web pública permanece fora do alfa enquanto a política e a compatibilidade do isolamento estiverem em validação.

## Relatar uma falha

Use a opção **Report a vulnerability** na aba **Security** para enviar o relato de forma privada. [Canal de segurança do Apollo Web](https://github.com/davidosanjoss/apollo-web/security/advisories/new) Para uma cópia privada, envie a descrição diretamente ao responsável pela distribuição por um canal privado acordado com ele. Inclua a versão, a distribuição e o comportamento observado. Use exemplos mínimos com dados fictícios.

A triagem determina as versões afetadas, prepara um teste de regressão e coordena a divulgação com quem reportou. Nos casos que exigirem uma correção, o aviso acompanhará a versão corrigida e indicará os passos de atualização.
