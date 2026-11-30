# Como contribuir com o Apollo Rust

O alfa explora o motor e a navegação em servidores locais. O [GDD](GDD.md) explica a arquitetura e as etapas. Consulte a [compatibilidade](docs/compatibilidade.md) para distinguir um defeito de uma função ainda em desenvolvimento.

## Ambiente e verificações

Use Linux x86_64 com Rust 1.100.0, Cargo, rustfmt e Clippy. Para compilar a janela, instale as bibliotecas descritas no [README](README.md#janela-no-linux). Mantenha o `Cargo.lock` no controle de versão.

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-features --all-targets -- -D warnings
cargo test --locked --workspace --all-features
cargo run --locked -p apollo-cli --features desktop -- check-sandbox
```

O motor fica em `engine/`. A janela, a sessão e o processo isolado ficam em `cli/`. As páginas demonstrativas ficam em `fixtures/`. A suíte automatizada usa servidores locais e um driver de vídeo sem janela para testar a rasterização.

## Propor mudanças

Descreva o resultado esperado, a plataforma e o comando que reproduz o problema. Para defeitos de HTML ou CSS, inclua uma página mínima e adicione um teste de regressão quando possível. Para mudanças na rede, use servidor de teste local. Relatos de segurança seguem o [canal privado](SECURITY.md).

Em uma contribuição de código, explique a decisão e como verificou o comportamento. Use as ferramentas de formatação e os testes acima para que outra pessoa possa repetir a verificação. O código do projeto é distribuído sob [GPL-3.0-or-later](LICENSE).
