# Documentação

- **[ROADMAP.md](ROADMAP.md):** o que vem a seguir, por fase, e o que está fora do projeto.
- **[adr/](adr/):** as decisões que valem para o futuro, com as alternativas descartadas.
- **[design/](design/README.md):** o design aprovado das telas, da marca e dos componentes.
- **[agents/](agents/):** como os agentes usam as issues e os labels deste repositório.
- **[../GLOSSARY.md](../GLOSSARY.md):** os termos do domínio.

## ADRs

1. [Arquitetura em hub: C++, Rust e Swift](adr/0001-arquitetura-cpp-rust-swift.md), substituída pela
   0002.
2. [Consolidar o core em Rust](adr/0002-consolidar-o-core-em-rust.md)
3. [Modo afinado ao lado do bit-perfect](adr/0003-modo-afinado-ao-lado-do-bit-perfect.md)
4. [Arquivo com perda, sem perda do app](adr/0004-arquivo-com-perda-sem-perda-do-app.md)
5. [Modo compartilhado ao lado do exclusivo](adr/0005-modo-compartilhado-ao-lado-do-exclusivo.md)
6. [Interface nativa em SwiftUI](adr/0006-interface-nativa-swiftui.md)
7. [Faixa que acaba antes da hora e último trecho](adr/0007-faixa-que-acaba-antes-da-hora-e-ultimo-trecho.md)
8. [Veredito do core e conferência do device](adr/0008-veredito-do-core-e-conferencia-do-device.md)
9. [Monorepo, cinco crates e app em camadas](adr/0009-monorepo-cinco-crates-e-app-em-camadas.md)

Uma ADR que deixou de valer não é apagada: ganha `Superseded` no Status, com link para a que a
substituiu.

## Specs e planos

Ficam em `plans/` só enquanto o trabalho está aberto. Os que já foram concluídos estão no
histórico do git:

```
git ls-tree -r --name-only 399743b docs/superpowers
git show 399743b:<caminho>
```
