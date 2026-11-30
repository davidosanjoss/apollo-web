#!/usr/bin/env bash
# Atualiza as listas de bloqueio embutidas em filters/.
# Mantém as regras de rede e as de ocultação de elementos (##). Remove
# scriptlets e filtros procedurais: o Apollo Web não executa JavaScript na
# Web pública e o motor de CSS aceita só seletores simples.
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/.." && pwd)
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT

fetch() {
    local name=$1 url=$2
    curl --fail --silent --show-error --location --proto '=https' --tlsv1.2 \
        --max-filesize $((8 * 1024 * 1024)) --output "$stage/$name.txt" "$url"
    {
        # Cabeçalho com versão, licença e origem.
        grep -E '^! (Title|Version|Last modified|Homepage|Licence):' "$stage/$name.txt"
        echo "! Source: $url"
        echo '! Apollo Web: regras de rede e de ocultação (comentários, scriptlets e filtros procedurais removidos).'
        grep -vE '^[[:space:]]*($|!|\[)|#[@]?[?$%]#|##\+js\(|#@#\+js\(|:-abp-|:has-text\(' "$stage/$name.txt"
    } >"$root/filters/$3.txt"
}

fetch easylist https://easylist.to/easylist/easylist.txt ads
fetch easyprivacy https://easylist.to/easylist/easyprivacy.txt tracking
wc -l "$root/filters/ads.txt" "$root/filters/tracking.txt"
