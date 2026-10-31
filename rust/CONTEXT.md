# Core de áudio

O core que leva o arquivo ao device pelo caminho digital mais curto que o macOS permite, e que
diz na tela, sem exceção, quando esse caminho não é bit-perfect.

## Language

### Qualidade

**Bit-perfect**:
O device recebe exatamente as amostras que o decodificador entregou, sem nada alterado nem
misturado, pelo app ou pelo sistema.
_Avoid_: lossless, sem perda (quando se fala do caminho, não do arquivo)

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
_Avoid_: hog, modo bit-perfect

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

**Teto de volume**:
O limite de segurança que o modo exclusivo aplica ao volume ao começar a tocar, para proteger o
ouvido e o equipamento ligado à saída.
_Avoid_: volume máximo, limite de volume
