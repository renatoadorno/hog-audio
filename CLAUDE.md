# Hog Audio

Player de música para macOS. O core em Rust (`core/`) toca o áudio e segura o device; o app em
SwiftUI (`apps/macos/`) mostra e comanda. Os dois se falam por uniffi, pelo pacote gerado em
`bindings/swift/`. O core e o app têm cada um o próprio `CLAUDE.md`, com as regras da stack.

## Onde ler

- `GLOSSARY.md`: os termos do domínio. Leia antes de nomear um conceito em código, tela ou doc.
- `docs/adr/`: as decisões e as alternativas descartadas. Leia as do assunto antes de mudar o desenho.
  Se a mudança contradiz uma ADR, diga isso ao usuário antes de seguir.
- `docs/ROADMAP.md`: o que vem a seguir e o que está fora do projeto. Leia antes de propor feature.
- `docs/design/`: o design aprovado das telas. Leia antes de mexer na interface.

## Invariantes

- **O app nunca altera uma amostra do que o decodificador entrega.** A única exceção é o modo
  afinado, ligado pelo ouvinte (ADR 0003 e 0004).
- **O player nunca aplica volume nas amostras:** ele o pede ao device. No fone do Mac, quem o aplica é o
  macOS, nas amostras, depois do callback.
- **A tela e a CLI só dizem bit-perfect quando o veredito do core diz** (ADR 0008). Faixa com perda, modo
  compartilhado, modo afinado, caixas do Mac e fone abaixo de 100% nunca são.
- **O IOProc roda em tempo real:** só copia memória e usa atômicos. Alocar, travar ou imprimir ali
  falha no ouvido, não no teste.
- **Pela fronteira uniffi passam só controle e estado,** nunca áudio.
- **O app fica fora da sandbox,** porque o hog mode não funciona dentro dela.

## Idioma

- **Em inglês:** os identificadores de produção e dos helpers de teste, com seus campos, parâmetros e
  variáveis.
- **Em pt-BR:** os comentários, os textos da tela e o nome da função de teste, que é uma frase sobre o
  comportamento (`volume_mudado_por_fora_e_adotado_para_a_proxima_faixa`).
- **Livre:** as variáveis locais do corpo de um teste.

## Comandos

As tasks são do `mise`, em `mise.toml`, `core/mise.toml`, `bindings/swift/mise.toml` e
`apps/macos/mise.toml`. `mise tasks --all` lista todas.

- `mise run setup`: instala os hooks do git, de `lefthook.yml`. Rode uma vez num clone novo. Se um hook
  recusar, corrija a causa em vez de usar `--no-verify`.
- `mise run fixtures`: gera os áudios de teste. Rode uma vez num clone novo, antes dos testes.
- `mise run check`: o gate de toda mudança. Junta formatação, lint e testes, no Rust e no Swift.
- `mise run verify*`: as provas de bit-perfect. Rode todas quando a mudança toca o caminho do áudio; o
  uso e o porquê de cada uma estão no topo do script dela, em `tools/`.
- `mise run hw-test`: os testes no device de verdade. Leva uns 4 minutos.
- `mise run app`: monta o `.app` sem instalar.

**`mise run verify*`, `mise run hw-test` e a CLI tocando tomam a saída de áudio do Mac.** Peça ao usuário
antes de rodar, com o fone plugado, o volume baixo e o app fechado. O `--info` da CLI não toma nada.

## Testes

Um teste novo só vale depois de visto reprovando: contra um stub ou com o código sabotado de
propósito. Neste projeto, testes que não conseguiam reprovar já esconderam defeito.

## Documentação

- **Decisão que vale para o futuro:** ADR em `docs/adr/`, com o próximo número da sequência.
- **Spec e plano:** ficam em `docs/plans/` só enquanto o trabalho está aberto. O PR que o conclui
  leva a decisão para uma ADR, a pendência para uma issue, e apaga a spec e o plano.
- **ROADMAP:** o PR que entrega um item o atualiza.
- **READMEs:** `README.md` (inglês) e `README.pt-BR.md` mudam juntos.

## Agent skills

- **Issues:** GitHub Issues, pela CLI `gh`. Veja `docs/agents/issue-tracker.md`.
- **Labels de triagem:** os cinco canônicos. Veja `docs/agents/triage-labels.md`.
- **Domínio:** contexto único, com `GLOSSARY.md` na raiz e ADRs em `docs/adr/`.
