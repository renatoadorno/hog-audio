# Hog Audio

Player de música para macOS que leva o arquivo ao device pelo caminho digital mais curto que o
sistema permite, e que diz na tela, sem exceção, quando esse caminho não é bit-perfect.

## Language

### Qualidade

**Bit-perfect**:
O device recebe exatamente as amostras de uma faixa sem perda, sem nada alterado nem misturado, pelo app
ou pelo sistema. Só o veredito diz se é o caso. No fone do Mac, só com o volume em 100%; nas caixas do
Mac, nunca.
_Avoid_: lossless, sem perda (quando se fala do caminho, não do arquivo)

**Veredito**:
A resposta do player sobre o som que sai agora: é bit-perfect, não é, ou não dá para afirmar. As duas
últimas trazem o motivo. Só existe enquanto o player usa o device, nos dois modos, e pode mudar no meio
da faixa, como quando o ouvinte mexe no volume.
_Avoid_: status, garantia, selo bit-perfect

**Motivo**:
O que impede o veredito de ser bit-perfect: algo que altera as amostras, como o volume do fone abaixo de
100%, ou algo que o player não sabe se altera, como o volume de um DAC externo. Havendo vários, o que se sabe
vence a dúvida, e depois vale o primeiro no caminho do som.
_Avoid_: causa, erro, aviso

**Faixa com perda**:
Faixa cujo arquivo já perdeu informação na compressão (AAC-LC, MP3). A única perda aceita é a
do arquivo; o app não acrescenta nenhuma.
_Avoid_: lossy, faixa comprimida

**Modo afinado**:
Reprodução com uma curva de resposta em frequência escolhida pelo ouvinte aplicada às amostras.
Nunca é bit-perfect, e a tela diz isso.
_Avoid_: tuning, EQ, equalizador

### Uso do device

**Modo exclusivo**:
O player toma o device só para si: nenhum outro app toca nele enquanto isso, e o macOS manda o
som dos outros para outra saída. É o padrão.
_Avoid_: modo hog, modo bit-perfect

**Hog**:
O mecanismo do macOS (hog mode) que dá a posse do device a um processo só. É como o modo
exclusivo se realiza, e não o nome do modo; na tela, aparece só no selo do modo.
_Avoid_: hog como sinônimo de modo exclusivo

**Modo compartilhado**:
O player toca no device sem tomá-lo, e o macOS mistura o som dele com o dos outros apps. Nunca
se declara bit-perfect, porque outro som pode entrar a qualquer momento.
_Avoid_: modo normal, modo sistema, não exclusivo

**Saída padrão**:
O device que o macOS escolhe para o som dos apps. O modo compartilhado a segue; o exclusivo
não, porque enquanto ele segura o device o macOS aponta a saída padrão para outro.
_Avoid_: default output, saída do sistema

**Device perdido**:
O device deixou de servir à reprodução: sumiu, ou outro app o tomou em modo exclusivo. O player
solta o que restou dele; no modo exclusivo para, e no compartilhado pausa na mesma posição.
_Avoid_: device desconectado, erro de device

**Conferência**:
A leitura do que o device assumiu, no modo exclusivo, depois de configurá-lo e antes de qualquer som. Se ele
não guarda a faixa inteira ou deixou de ser do player, o player recusa e diz a causa.
_Avoid_: validação, checagem

**Teto de volume**:
O limite de segurança que o modo exclusivo aplica ao volume ao começar a tocar, para proteger o
ouvido e o equipamento ligado à saída.
_Avoid_: volume máximo, limite de volume

### Tela

**Fila**:
As faixas que o player vai tocar, em ordem. A mesma faixa pode entrar mais de uma vez.
_Avoid_: playlist, lista de reprodução

**Tela de reprodução**:
A tela da faixa atual, com a capa grande, os controles e a fila ao lado.
_Avoid_: player, now playing

**Barra de reprodução**:
A faixa fixa no rodapé da biblioteca, com a faixa atual e os controles. Abre a tela de reprodução.
_Avoid_: mini player

**Linha técnica**:
O texto que diz o que chega ao device: rate, bits ou bitrate, codec, o selo do modo e o veredito, que ali é
"bit-perfect" ou o motivo em poucas palavras, como "volume < 100%".
_Avoid_: status, rodapé

**Selo do modo**:
O texto curto que diz como o player usa o device: "hog ativo" no modo exclusivo, "compartilhado"
no modo compartilhado. Não diz se o som é bit-perfect: isso é do veredito.
_Avoid_: badge, selo hog

**Selo de qualidade**:
O texto curto com a resolução da faixa: "24/96" na faixa sem perda, "AAC 339" na faixa com perda. Fala do
arquivo, e não do som que sai.
_Avoid_: badge, tag de formato

**Marca de problema**:
O triângulo na linha da fila que diz que a faixa não toca ou que acabou antes da hora. O motivo
aparece com o ponteiro sobre a linha.
_Avoid_: erro, falha, alerta
