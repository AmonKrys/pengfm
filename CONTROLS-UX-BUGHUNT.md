# PengFM 0.5.2 — controles e revisão UX/UI

Base: PengFM 0.5.1. Referências funcionais e limitações de procedência registradas em [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

| Problema | Alteração |
|---|---|
| F9 necessário para navegar | Removido o navegador, ação e renderização F9. Playlist gerenciada pelo worker de áudio. |
| Acordes RB+A/RB+B | RB/LB simples na roda do PengFM; analógico não alterado. |
| Estação destacada diferente da sintonizada | Preferência por medida recente da roda, com fallback para índice nativo. |
| Repetição indevida e conflito de input | Bordas de botão, máscara mantida até soltar, ambos os bumpers simultâneos são no-op. |
| Avanço preso em duração − 0,5 s | Seek que cruza fim conhecido solicita próxima faixa, inclusive repeat-one. Fallback para duração de metadados. |
| LB após fim do shuffle | Ordem embaralhada reversível até rescan ou mudança de shuffle. |
| Instruções substituindo artista | Metadados separados; painel contextual na roda com progresso e atalhos. |
| X sem fontes alternativas | Capacidade derivada do catálogo; sem prompt de troca quando indisponível. |
| Volume mínimo de 25% | Permite 0% (mute); mantém ganho máximo de 200%. |
| Texto de artista colidindo com tempo | Reserva largura para duração; oculta texto quando não cabe. |
| Instruções divergentes do comportamento | README e descrições atualizados. |

Testes Rust adicionados para bordas RB/LB, consumo até liberação, seleção destacada, travessia do fim e reversibilidade do shuffle. Não executados neste ambiente (sem Cargo/rustc). Testes Python de empacotamento e gerenciador são executados separadamente; Cargo simulado não prova compilação. As coordenadas e o funcionamento da roda, callbacks de controle, busca do codec e áudio efetivo precisam ser testados no jogo. Não há paridade com backends de áudio Windows nem serviços de streaming. Não se instala detour Windows especulativo.
