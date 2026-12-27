# 6. Interface nativa em SwiftUI, sem UI em Rust

Data: 2026-10-11 (registrado em 2026-12-27)

## Status

Aceito.

## Decisão

A interface continua em SwiftUI. Um protótipo completo em GPUI, o framework do Zed, foi construído
sobre o mesmo core e reprovou no critério eliminatório combinado antes de medir: o custo com o app
parado. Com a fila carregada e uma faixa pausada, ele gasta de 1,45 a 1,50% de CPU, contra 0,60 a
0,70% do SwiftUI.

O custo é do framework, não do protótipo: no macOS, o GPUI v1.21 mantém o display link ligado
enquanto a janela está visível. Um patch de 149 linhas no `gpui_macos` leva o consumo ao nível do
SwiftUI, mas obriga a manter um fork a cada versão.

## Alternativas descartadas

- **GPUI com o fork.** Além da manutenção, o build limpo é 2,3 vezes mais lento, o `.app` é 7 vezes
  maior, e a acessibilidade ativa tira o cache das views. A favor dele ficaram o visual e a abertura
  a quente (216 ms contra 264 ms).
- **Outras UIs em Rust** (Slint, egui, Iced). Nenhuma iguala o SwiftUI em integração com o macOS e em
  maturidade, segundo a pesquisa que antecedeu o protótipo.
- **Tecnologia web** (webview, Tauri, Electron). Fora por princípio do projeto.

## Consequências

- O core não depende da interface: o protótipo usou só a API pública, sem mudar uma linha de `rust/`.
- Vale reabrir a decisão se o GPUI passar a parar o display link no macOS sem patch.
- O código, a pesquisa e as medições estão na branch `proto/gpui`.
