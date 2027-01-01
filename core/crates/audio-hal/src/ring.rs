//! Fila de bytes de produtor único / consumidor único, sem locks, e a regra de alinhamento
//! de frame que a acompanha.

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Quantos bytes podem ser consumidos sem cortar um frame ao meio.
///
/// O produtor escreve bytes crus e pode parar no meio de um frame quando o buffer enche. Se o
/// consumidor levar esse resto parcial, o índice de leitura sai de fase com a fronteira de
/// frame e não volta mais: amostras passam a ser lidas trocadas entre canais, o que soa como
/// ruído. Deixar o resto no buffer para a próxima rodada preserva a fase.
pub fn aligned_read_size(requested: usize, available: usize, bytes_per_frame: u32) -> usize {
    if bytes_per_frame == 0 {
        return 0;
    }
    let usable = requested.min(available);
    usable - (usable % bytes_per_frame as usize)
}

/// Fila SPSC sem locks. O consumidor é o IOProc, que roda em thread de tempo real: ele não
/// pode alocar, travar nem bloquear.
///
/// Os índices são monotônicos e só recebem a máscara na hora de indexar. Isso distingue
/// "cheio" de "vazio" sem sacrificar um slot: a diferença write - read é o conteúdo real.
///
/// Aqui fica o que qualquer thread pode perguntar. Gravar é só do `RingWriter`, e ler, só do `RingReader`.
#[derive(Debug)]
pub struct RingBuffer {
    /// Uma célula por byte, para nenhuma referência cobrir o buffer inteiro: as duas threads o
    /// acessam ao mesmo tempo, cada uma na sua região e só por ponteiro.
    data: Box<[UnsafeCell<u8>]>,
    capacity: usize,
    write_index: AtomicUsize,
    read_index: AtomicUsize,
}

// SAFETY: só `RingWriter::write` e `RingReader::read` tocam nos bytes. `new` cria um de cada, nenhum dos dois se
// copia, e as duas funções pedem `&mut self`: há no máximo uma escrita e uma leitura ao mesmo tempo. As duas
// nunca se cruzam, porque a escrita fica no espaço livre e a leitura no que já foi publicado. Os índices são
// publicados com `Release` e lidos com `Acquire`.
unsafe impl Sync for RingBuffer {}

/// O lado que grava. É um só por ring.
#[derive(Debug)]
pub struct RingWriter(Arc<RingBuffer>);

/// O lado que lê. É um só por ring.
#[derive(Debug)]
pub struct RingReader(Arc<RingBuffer>);

impl RingBuffer {
    /// O ring, para quem só pergunta, e os dois lados dele.
    pub fn new(capacity_bytes: usize) -> (Arc<Self>, RingWriter, RingReader) {
        let capacity = round_up_to_power_of_two(capacity_bytes);
        let mut data = Vec::new();
        data.resize_with(capacity, || UnsafeCell::new(0));
        let ring = Arc::new(Self {
            data: data.into_boxed_slice(),
            capacity,
            write_index: AtomicUsize::new(0),
            read_index: AtomicUsize::new(0),
        });
        let (writer, reader) = (RingWriter(Arc::clone(&ring)), RingReader(Arc::clone(&ring)));
        (ring, writer, reader)
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn available_to_read(&self) -> usize {
        self.write_index.load(Ordering::Acquire) - self.read_index.load(Ordering::Acquire)
    }

    pub fn available_to_write(&self) -> usize {
        self.capacity - self.available_to_read()
    }

    /// Os bytes que o consumidor levou desde a criação. Diferente dos frames que o IOProc
    /// conta, não inclui o silêncio que ele completa no underrun: é o que de fato saiu do
    /// arquivo para o device.
    pub fn consumed(&self) -> usize {
        self.read_index.load(Ordering::Acquire)
    }

    /// O endereço do byte `offset`, válido até o fim do buffer. Só o endereço: quem o usa responde
    /// por ficar na região do seu lado.
    fn byte(&self, offset: usize) -> *mut u8 {
        UnsafeCell::raw_get(self.data[offset..].as_ptr())
    }
}

impl RingWriter {
    /// Escreve até `src.len()`; devolve quanto coube.
    pub fn write(&mut self, src: &[u8]) -> usize {
        let Self(ring) = self;
        let w = ring.write_index.load(Ordering::Relaxed);
        let r = ring.read_index.load(Ordering::Acquire);
        let n = src.len().min(ring.capacity - (w - r));
        if n == 0 {
            return 0;
        }

        let offset = w & (ring.capacity - 1);
        let until_edge = n.min(ring.capacity - offset);
        let (until_end, from_start) = src[..n].split_at(until_edge);
        // SAFETY: as duas cópias cabem no buffer, porque a primeira para na borda e a segunda leva o
        // resto de `n`, que não passa do espaço livre. Este é o único lado que grava, e esses bytes
        // estão além de `write_index`: o outro não os lê até o store abaixo publicá-los. `src`
        // não se sobrepõe a eles, porque o ring nunca empresta a própria memória.
        unsafe {
            std::ptr::copy_nonoverlapping(until_end.as_ptr(), ring.byte(offset), until_end.len());
            std::ptr::copy_nonoverlapping(from_start.as_ptr(), ring.byte(0), from_start.len());
        }

        ring.write_index.store(w + n, Ordering::Release);
        n
    }
}

impl RingReader {
    /// Lê até `dst.len()`; devolve quanto havia.
    pub fn read(&mut self, dst: &mut [u8]) -> usize {
        let Self(ring) = self;
        let r = ring.read_index.load(Ordering::Relaxed);
        let w = ring.write_index.load(Ordering::Acquire);
        let n = dst.len().min(w - r);
        if n == 0 {
            return 0;
        }

        let offset = r & (ring.capacity - 1);
        let until_edge = n.min(ring.capacity - offset);
        let (until_end, from_start) = dst[..n].split_at_mut(until_edge);
        // SAFETY: as duas cópias cabem no buffer, porque a primeira para na borda e a segunda leva o
        // resto de `n`, que não passa do que o outro lado publicou, nunca mais que a capacidade. Este é o
        // único lado que lê, e o outro não sobrescreve esses bytes enquanto `read_index` não
        // avançar. `dst` não se sobrepõe a eles, porque o ring nunca empresta a própria memória.
        unsafe {
            std::ptr::copy_nonoverlapping(
                ring.byte(offset),
                until_end.as_mut_ptr(),
                until_end.len(),
            );
            std::ptr::copy_nonoverlapping(ring.byte(0), from_start.as_mut_ptr(), from_start.len());
        }

        ring.read_index.store(r + n, Ordering::Release);
        n
    }
}

fn round_up_to_power_of_two(n: usize) -> usize {
    let mut p = 1usize;
    while p < n {
        p <<= 1;
    }
    p
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::cast_possible_truncation,
        reason = "a sequência de bytes dá a volta em 256 de propósito"
    )]

    use super::*;

    fn sequence(n: usize, start: u8) -> Vec<u8> {
        (0..n).map(|i| start.wrapping_add(i as u8)).collect()
    }

    #[test]
    fn buffer_novo_esta_vazio() {
        let (rb, _writer, _reader) = RingBuffer::new(1024);

        assert_eq!(rb.available_to_read(), 0);
        assert_eq!(rb.available_to_write(), rb.capacity());
    }

    #[test]
    fn capacidade_e_arredondada_para_potencia_de_dois() {
        assert_eq!(RingBuffer::new(1000).0.capacity(), 1024);
        assert_eq!(RingBuffer::new(1024).0.capacity(), 1024);
        assert_eq!(RingBuffer::new(1025).0.capacity(), 2048);
    }

    #[test]
    fn o_que_entra_e_o_que_sai() {
        let (rb, mut writer, mut reader) = RingBuffer::new(64);
        let entrada = sequence(10, 0);
        let mut saida = vec![0xFFu8; 10];

        assert_eq!(writer.write(&entrada), 10);
        assert_eq!(rb.available_to_read(), 10);
        assert_eq!(reader.read(&mut saida), 10);

        assert_eq!(saida, entrada);
        assert_eq!(rb.available_to_read(), 0);
    }

    #[test]
    fn o_consumido_soma_so_o_que_a_leitura_levou() {
        let (rb, mut writer, mut reader) = RingBuffer::new(16);
        let mut saida = [0u8; 16];

        writer.write(&sequence(10, 0));
        assert_eq!(rb.consumed(), 0, "escrever não é consumir");
        reader.read(&mut saida[..4]);
        reader.read(&mut saida);
        reader.read(&mut saida);
        writer.write(&sequence(16, 0));
        reader.read(&mut saida[..3]);

        assert_eq!(rb.consumed(), 13);
    }

    #[test]
    fn escrita_nao_ultrapassa_a_capacidade() {
        let (rb, mut writer, _reader) = RingBuffer::new(16);

        assert_eq!(writer.write(&sequence(100, 0)), 16);
        assert_eq!(rb.available_to_write(), 0);
    }

    #[test]
    fn leitura_devolve_so_o_que_existe() {
        let (_rb, mut writer, mut reader) = RingBuffer::new(64);
        let mut saida = vec![0xFFu8; 50];

        writer.write(&sequence(5, 0));

        assert_eq!(reader.read(&mut saida), 5);
        assert_eq!(saida[0], 0);
        assert_eq!(saida[4], 4);
        assert_eq!(saida[5], 0xFF); // não escreveu além do que tinha
    }

    #[test]
    fn wrap_around_preserva_os_dados() {
        let (_rb, mut writer, mut reader) = RingBuffer::new(16);
        let mut descarte = [0u8; 16];

        // Consome quase todo o buffer para empurrar os índices para perto do fim.
        writer.write(&sequence(12, 100));
        reader.read(&mut descarte[..12]);

        // Esta escrita cruza a fronteira física do buffer.
        let segundo = sequence(10, 200);
        assert_eq!(writer.write(&segundo), 10);

        let mut lido = vec![0u8; 10];
        assert_eq!(reader.read(&mut lido), 10);
        assert_eq!(lido, segundo);
    }

    // Uma escrita que cruza a borda, lida em fragmentos de tamanhos diferentes. Se a escrita
    // ignorar a borda e transbordar, a leitura fragmentada usa offsets que não coincidem com
    // os do transbordo e o erro aparece — ao contrário de uma leitura única, que repetiria o
    // mesmo engano e devolveria o dado "certo" lido de fora do buffer.
    #[test]
    fn wrap_around_sobrevive_a_leitura_fragmentada() {
        let (_rb, mut writer, mut reader) = RingBuffer::new(16);
        let mut descarte = vec![0u8; 12];

        writer.write(&sequence(12, 100));
        reader.read(&mut descarte);

        let segundo = sequence(10, 200); // 4 bytes até a borda, 6 voltam ao início
        assert_eq!(writer.write(&segundo), 10);

        let mut inicio = vec![0u8; 4];
        let mut resto = vec![0u8; 6];
        assert_eq!(reader.read(&mut inicio), 4);
        assert_eq!(reader.read(&mut resto), 6);

        assert_eq!(inicio, segundo[..4]);
        assert_eq!(resto, segundo[4..]);
    }

    // O espelho do caso acima: escrita fragmentada cruzando a borda, leitura única.
    #[test]
    fn wrap_around_sobrevive_a_escrita_fragmentada() {
        let (_rb, mut writer, mut reader) = RingBuffer::new(16);
        let mut descarte = vec![0u8; 12];

        writer.write(&sequence(12, 100));
        reader.read(&mut descarte);

        let a = sequence(3, 200);
        let b = sequence(7, 210);
        writer.write(&a);
        writer.write(&b);

        let mut lido = vec![0u8; 10];
        assert_eq!(reader.read(&mut lido), 10);

        let mut esperado = a;
        esperado.extend_from_slice(&b);
        assert_eq!(lido, esperado);
    }

    // Aqui a borda corta o bloco em todas as posições, com pedaços pares e ímpares. Nos testes acima, o que
    // volta ao início tem sempre bytes pares.
    #[test]
    fn a_volta_preserva_blocos_de_tamanho_impar() {
        const BLOCO: usize = 5;
        let (_rb, mut writer, mut reader) = RingBuffer::new(16);
        let mut enviado = Vec::new();
        let mut recebido = Vec::new();
        for i in 0..40 {
            let bloco = sequence(BLOCO, (i * BLOCO) as u8);
            assert_eq!(writer.write(&bloco), BLOCO);
            enviado.extend(bloco);
            let mut lido = [0u8; BLOCO];
            assert_eq!(reader.read(&mut lido), BLOCO);
            recebido.extend(lido);
        }

        assert_eq!(recebido, enviado);
    }

    #[test]
    fn ler_tudo_devolve_o_buffer_ao_estado_vazio() {
        let (rb, mut writer, mut reader) = RingBuffer::new(32);
        let entrada = sequence(32, 0);
        let mut saida = vec![0u8; 32];

        writer.write(&entrada);
        assert_eq!(rb.available_to_write(), 0);
        reader.read(&mut saida);

        assert_eq!(rb.available_to_read(), 0);
        assert_eq!(rb.available_to_write(), 32);
        assert_eq!(saida, entrada);
    }

    /// Bytes sem período. Numa sequência que se repete a cada volta do ring, o byte velho de um
    /// lugar é igual ao novo, e quem lê cedo demais parece ter lido certo.
    fn noise(bytes: usize) -> Vec<u8> {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut out = Vec::with_capacity(bytes);
        while out.len() < bytes {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            out.extend(state.to_le_bytes());
        }
        out
    }

    /// Chama `step` até ele somar `total` bytes. A espera é girando, para pegar o índice no instante
    /// em que ele muda; quem espera demais cede a vez, porque a outra thread pode estar sem núcleo.
    fn until_moved(total: usize, mut step: impl FnMut(usize) -> usize) {
        const SPINS_BEFORE_YIELD: u32 = 10_000;
        let mut moved = 0;
        let mut idle = 0;
        while moved < total {
            let now = step(moved);
            moved += now;
            idle = if now == 0 { idle + 1 } else { 0 };
            if idle > SPINS_BEFORE_YIELD {
                std::thread::yield_now();
            }
        }
    }

    // Produtor e consumidor em threads separadas: a sequência lida tem de sair intacta e na
    // ordem, que é a única garantia da qual o IOProc depende.
    //
    // Fora do Miri, este teste prova a conta dos índices com as duas threads correndo, e não as barreiras.
    // Sem o `Release` de `write` ele reprova só às vezes, conforme a carga do Mac: 1 de 40 execuções numa
    // medição, 25 de 40 noutra. Sem qualquer uma das outras três ele passou, no M4 Pro. Quem prova as
    // quatro é o Miri, em `mise run //core:miri`.
    //
    // As duas threads só copiam, e a conferência fica para o fim: quem lê precisa estar esperando
    // quando o índice é publicado. Blocos pequenos dão muitas publicações.
    #[test]
    fn produtor_e_consumidor_concorrentes_preservam_a_sequencia() {
        const ROUNDS: usize = if cfg!(miri) { 1 } else { 60 };
        // O Miri interpreta cada instrução, e 1 MiB não termina em minutos. O que ele precisa ver é o
        // ring dando a volta, que é quando a produtora escreve onde o consumidor já leu.
        const BYTES: usize = if cfg!(miri) { 2 << 10 } else { 1 << 20 };
        const CASES: &[(usize, usize)] = if cfg!(miri) {
            &[(256, 16), (256, 100)]
        } else {
            &[(4096, 64), (4096, 200), (1 << 16, 128)]
        };
        const LARGEST_READ: usize = 4096;
        let enviado = Arc::new(noise(BYTES));

        for &(capacidade, bloco) in CASES {
            for _ in 0..ROUNDS {
                let (_rb, mut writer, mut reader) = RingBuffer::new(capacidade);
                let produtor = {
                    let enviado = Arc::clone(&enviado);
                    std::thread::spawn(move || {
                        until_moved(enviado.len(), |de| {
                            writer.write(&enviado[de..enviado.len().min(de + bloco)])
                        });
                    })
                };

                let mut lido = vec![0u8; enviado.len()];
                let total = lido.len();
                until_moved(total, |de| {
                    reader.read(&mut lido[de..total.min(de + LARGEST_READ)])
                });
                produtor.join().unwrap();

                assert!(lido == *enviado, "ring de {capacidade}, blocos de {bloco}");
            }
        }
    }

    // --- alinhamento de frame na leitura ---------------------------------------------

    #[test]
    fn leitura_alinhada_descarta_o_frame_parcial() {
        // 20 bytes disponíveis com frames de 6 bytes: só 18 podem ser consumidos.
        assert_eq!(aligned_read_size(24, 20, 6), 18);
    }

    #[test]
    fn leitura_alinhada_respeita_o_que_foi_pedido() {
        assert_eq!(aligned_read_size(24, 100, 6), 24);
        assert_eq!(aligned_read_size(24, 24, 6), 24);
    }

    #[test]
    fn sem_um_frame_completo_nao_se_le_nada() {
        assert_eq!(aligned_read_size(24, 4, 6), 0);
        assert_eq!(aligned_read_size(24, 0, 6), 0);
    }

    #[test]
    fn frames_potencia_de_dois_tambem_sao_alinhados() {
        assert_eq!(aligned_read_size(24, 20, 8), 16);
    }

    #[test]
    fn frame_degenerado_nao_le_nada() {
        assert_eq!(aligned_read_size(24, 20, 0), 0);
    }

    // O caso que o desalinhamento provoca de verdade: depois de um underrun com resto
    // parcial, a leitura seguinte tem de começar exatamente onde um frame começa.
    #[test]
    fn fase_do_frame_sobrevive_a_um_underrun() {
        const FRAME: u32 = 6; // 24 bits, 2 canais — não é potência de dois
        let (rb, mut writer, mut reader) = RingBuffer::new(64);

        writer.write(&sequence(20, 0)); // 3 frames completos + 2 bytes soltos

        let mut saida = [0xFFu8; 24];
        let primeira = aligned_read_size(24, rb.available_to_read(), FRAME);
        assert_eq!(reader.read(&mut saida[..primeira]), 18);

        // Chega o resto do fluxo; a próxima leitura tem de retomar no byte 18.
        writer.write(&sequence(10, 20));

        let mut segunda = [0u8; 12];
        let n = aligned_read_size(12, rb.available_to_read(), FRAME);
        reader.read(&mut segunda[..n]);

        assert_eq!(segunda[0], 18); // e não 20, que seria a fase perdida
        assert_eq!(segunda[1], 19);
    }
}
