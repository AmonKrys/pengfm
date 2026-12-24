# PengFM 0.5.1 — Bughunt

## Sintoma relatado
O Cargo não concluía a compilação; a pasta `dist` era criada sem conteúdo. O script 0.5.0 fazia `mkdir -p dist` antes de `cargo test` e `cargo build` e abortava silenciosamente em qualquer erro subsequente. A pasta vazia é compatível com esse comportamento, mas não identifica o erro original do Cargo. O `compile.log` da máquina do usuário não foi fornecido.

## Correções

| Local | Problema | Correção |
|---|---|---|
| compilar.sh | Criação prematura de dist | Estágio temporário; publicação somente após build, testes e ELF válidos |
| compilar.sh | Erro sem identificação da fase | Logs de toolchain, fases, código de saída e resultado explícito |
| compilar.sh | Marcador antigo sobrevivendo a alguns erros | Invalidação antes de checar ferramentas e executar Cargo |
| compilar.sh / instalar.sh | Concorrência | Lock exclusivo compartilhado |
| instalar.sh | Manifesto incompleto podia verificar só parte dos arquivos | Verificação dos seis arquivos obrigatórios e seus hashes, antes e depois da cópia |
| instalar.sh | Preparação de diretório de dados após substituição | Pré-requisito verificado antes de mover mod anterior |
| instalar.sh | Interrupção durante troca de diretórios | Restauração temporária se a troca não concluir; sem backup permanente |
| player.rs | Thread poderia sobreviver ao descarte do PlayerHandle | Drop solicita encerramento e aguarda worker |
| player.rs | Índice do track em snapshot antigo após mudança de catálogo | Atualiza índice junto com catálogo |
| player.rs | Decoder mantido quando arquivo substituído com mesmos metadados musicais | Verifica revisão de arquivo (tamanho e mtime) antes de reutilizar |
| player.rs | Resultado LUFS assíncrono poderia ser atribuído a arquivo substituído | Verifica revisão ao aplicar medição |
| player.rs | Fila de LUFS sem limite e erros omitidos | Fila de 16, envio não bloqueante e diagnóstico de falha |
| player.rs | Prev usava posição decodificada e podia não funcionar sem decoder | Usa posição audível; só reinicia faixa quando há decoder |
| player.rs | Prev cancelava EOF antes de confirmar seek | Mantém estado até seek bem-sucedido |
| player.rs | Seleção obsoleta ignorada | Registra recusa no diagnóstico |
| player.rs | Stream vazio recusando PCM indefinidamente | Watchdog de 3 segundos, fecha e tenta reabrir/retomar |
| library.rs | Fonte selecionada única sem volta a All music | Permite sair do filtro |
| library.rs / config_file.rs | Capas e logos lidos antes de checar tamanho | Checagem prévia de metadata |
| lib.rs | Ganho inicial do host não validado | Rejeita NaN e normaliza faixa válida |

## Validação
12 testes Python aprovados: sete testes do gerenciador e cinco regressões de scripts. O Cargo foi simulado exclusivamente nos testes de empacotamento; um ELF Linux real de teste foi criado com cc para validar os scripts. Não é um binário do PengFM. Dois testes Rust adicionais foram escritos, não executados. Não existe cargo/rustc neste ambiente e não há acesso à rede para instalar a toolchain. O executável do jogo também não está disponível. As mudanças Rust foram revisadas estaticamente, não compiladas. A causa exata do erro de compilação relatado permanece indeterminada.
