# Listas de bloqueio

| Arquivo | Origem | Uso |
| --- | --- | --- |
| `ads.txt` | [EasyList](https://easylist.to/easylist/easylist.txt) | Anúncios |
| `tracking.txt` | [EasyPrivacy](https://easylist.to/easylist/easyprivacy.txt) | Rastreadores |

As listas são mantidas pelos autores da EasyList e distribuídas sob [GPL-3.0-or-later ou CC BY-SA 3.0](https://easylist.to/pages/licence.html). O cabeçalho de cada arquivo registra a versão. O script `scripts/update-filters.sh` baixa as listas e remove comentários, scriptlets e filtros procedurais. O Apollo Web não executa JavaScript na Web pública, então só as regras de rede e de ocultação de elementos têm efeito.

O `cli/build.rs` compila as listas no formato binário do adblock-rust durante o build. O executável embute esse resultado.
