# Apollo Rust 0.1.0 alfa 1

Esta versão reúne o motor próprio, a janela Linux e a navegação isolada em servidores de teste locais. A [matriz de compatibilidade](compatibilidade.md) delimita as funções disponíveis.

## Pacotes

- O arquivo `*-linux-x86_64-*.tar.gz` contém o executável, as páginas de exemplo, a licença e os documentos. Consulte `BUILD.txt` para identificar a distribuição, glibc, SDL2 e toolchain usados.
- O arquivo `*-source.tar.gz` contém o código, a receita de build, o lockfile e as fontes das dependências Rust usadas pelo Cargo. Com a toolchain e as bibliotecas de sistema instaladas, use `cargo build --offline --locked --release -p apollo-cli --features desktop`.
- O arquivo `*.sha256` verifica ambos os pacotes com `sha256sum -c nome-do-arquivo.sha256`.

O executável depende das bibliotecas de sistema da família SDL2 e SDL2_ttf. Para a navegação isolada, instale Bubblewrap, util-linux e DejaVu Sans e execute `./apollo check-sandbox`. Veja os [comandos de teste](../README.md#navegação-de-teste-por-http-e-https) para iniciar o servidor local. Use `./apollo window fixtures/pagina-estilizada.html` para abrir a demonstração local.

## Reproduzir o build

No Linux x86_64 com Rust 1.100.0 e as dependências do [README](../README.md#janela-no-linux), execute:

```sh
scripts/package-alpha.sh dist
```

O script usa as versões do `Cargo.lock` e normaliza metadados dos arquivos empacotados. O build inicial pode baixar dependências. O pacote de fontes pode ser recompilado sem rede. A repetibilidade byte a byte do binário entre distribuições e toolchains não faz parte da verificação deste alfa. [Cargo vendor](https://doc.rust-lang.org/cargo/commands/cargo-vendor.html)

Para preparar os pacotes na base Debian 12 usada neste marco:

```sh
docker build -f packaging/debian.Dockerfile -t apollo-alpha-build .
mkdir -p dist
docker run --rm --user "$(id -u):$(id -g)" \
  -e CARGO_HOME=/tmp/cargo -e APOLLO_BUILD_DIR=/tmp/apollo-target \
  -v "$PWD:/apollo-src:ro" -v "$PWD/dist:/output" \
  apollo-alpha-build bash scripts/package-alpha.sh /output
```

Para verificar os dois arquivos e rodar os testes de uma extração limpa do pacote de fontes, use `scripts/verify-alpha.sh dist/*.sha256`. A receita pode rodar em um contêiner com rede desativada. O diagnóstico da sandbox deve ser executado no ambiente em que a janela será usada.

Relatos sobre a sandbox seguem a [política de segurança](../SECURITY.md).

## Plataformas verificadas

| Ambiente | Verificação |
| --- | --- |
| Debian 12 x86_64, glibc 2.36, kernel 6.1.0-57-amd64, Bubblewrap 0.8.0 | Pacote compilado na base Debian 12. O binário do pacote executou como usuário sem privilégios em uma VM, com demonstração textual e diagnóstico da sandbox. |
| CachyOS x86_64, glibc 2.44, kernel 7.3.5-2-cachyos, Bubblewrap 0.13.1 | O binário do pacote Debian executou a demonstração textual e o diagnóstico da sandbox. |
| Contêiner Debian 12 com rede desabilitada | Checksums conferidos, binário verificado e suíte de 20 testes executada das fontes extraídas com cache Cargo vazio. |

Para repetir a medição de memória no sistema alvo, abra a fixture `pagina-estilizada.html` em uma janela de 900 × 650 e consulte o campo `Pss` em `/proc/<pid>/smaps_rollup` após a primeira pintura. Registre distribuição, backend gráfico, versão e fixture antes de comparar medições. Para a janela em loopback, o painel `F2` exibe a mesma métrica do processo principal.
