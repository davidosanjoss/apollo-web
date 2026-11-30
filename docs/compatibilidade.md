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

O alfa inclui testes próprios de geometria, pintura, rede e recursos. Rodar um subconjunto versionado do Web Platform Tests fica para o marco de ampliação da compatibilidade.
