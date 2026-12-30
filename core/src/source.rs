//! Lê frames de um arquivo usando o decodificador do próprio macOS — FLAC, ALAC, WAV, AIFF,
//! CAF, AAC e MP3 sem biblioteca externa. O formato de entrega é configurável para casar
//! exatamente com o que o device espera, de modo que nenhuma conversão aconteça fora daqui.

use coreaudio_sys::*;

use crate::ffi::{os_status_text, size_of_u32};
use crate::format::{FileFormat, Resolution, SampleType};

#[derive(Debug)]
pub struct AudioSource {
    file: ExtAudioFileRef,
    file_name: String,
    format: FileFormat,
    total_frames: i64,
    codec_name: String,
    client_bytes_per_frame: u32,
    /// O frame do arquivo em que a leitura começou.
    start: i64,
    /// O frame do arquivo que a próxima leitura entrega.
    position: i64,
}

// SAFETY: o `ExtAudioFileRef` é um ponteiro opaco, que o Rust trata como não enviável por precaução.
// Este valor é o único dono dele. Pode mudar de thread, mas, sem `Sync`, duas nunca o usam ao mesmo
// tempo.
unsafe impl Send for AudioSource {}

// Formatos comprimidos (FLAC, ALAC) deixam mBitsPerChannel zerado e codificam a profundidade
// da fonte nos format flags, com a mesma convenção do Apple Lossless.
#[expect(
    non_upper_case_globals,
    reason = "os nomes são os da documentação do Core Audio; renomear esconderia a origem"
)]
fn bit_depth_from_source_flags(flags: u32) -> u32 {
    match flags {
        kAppleLosslessFormatFlag_16BitSourceData => 16,
        kAppleLosslessFormatFlag_20BitSourceData => 20,
        kAppleLosslessFormatFlag_24BitSourceData => 24,
        kAppleLosslessFormatFlag_32BitSourceData => 32,
        _ => 0,
    }
}

fn four_cc(value: u32) -> String {
    let chars = value.to_be_bytes();
    if !chars.iter().all(|c| c.is_ascii_graphic() || *c == b' ') {
        return format!("{value}");
    }
    // Os códigos da Apple são `'aac '` e `'.mp3'`; mensagens e tela querem "aac" e "mp3".
    String::from_utf8_lossy(&chars)
        .trim_end()
        .trim_start_matches('.')
        .to_string()
}

/// A profundidade que o arquivo declara, ou 0 quando ele não tem uma. `mBitsPerChannel` só é resolução no
/// PCM linear: no µ-law e no A-law é o tamanho do código. FLAC e ALAC a guardam nos format flags; noutros
/// codecs os flags significam outra coisa (no AAC, o tipo de objeto MPEG-4) e não podem ser lidos assim.
fn declared_bit_depth(format_id: u32, flags: u32, bits_per_channel: u32) -> u32 {
    if format_id == kAudioFormatLinearPCM {
        return bits_per_channel;
    }
    if reads_depth_from_flags(format_id) {
        bit_depth_from_source_flags(flags)
    } else {
        0
    }
}

/// Só no PCM linear o flag diz que a amostra é float. No FLAC e no ALAC o mesmo bit quer dizer "16 bits".
fn declared_sample_type(format_id: u32, flags: u32) -> SampleType {
    if format_id == kAudioFormatLinearPCM && flags & kAudioFormatFlagIsFloat != 0 {
        SampleType::Float
    } else {
        SampleType::Integer
    }
}

fn reads_depth_from_flags(format_id: u32) -> bool {
    format_id == kAudioFormatAppleLossless || format_id == kAudioFormatFLAC
}

/// Os codecs com perda que tocam com a saída do decodificador intacta (ADR 0004). O
/// HE-AAC fica fora: o rate que ele declara pode ser o do núcleo, e o `ExtAudioFile`
/// resamplearia em silêncio.
fn is_supported_lossy(format_id: u32) -> bool {
    format_id == kAudioFormatMPEG4AAC || format_id == kAudioFormatMPEGLayer3
}

#[derive(Debug, PartialEq)]
enum Kind {
    Lossless { sample_type: SampleType, bits: u32 },
    Lossy,
}

/// O que o arquivo é, só pelo que o formato declara. Pura, para cada ramo ter teste sem
/// fixture; o bitrate fica de fora porque exige o arquivo aberto.
fn classify(format_id: u32, flags: u32, bits_per_channel: u32) -> Result<Kind, String> {
    let bits = declared_bit_depth(format_id, flags, bits_per_channel);
    if bits != 0 {
        return Ok(Kind::Lossless {
            sample_type: declared_sample_type(format_id, flags),
            bits,
        });
    }
    if is_supported_lossy(format_id) {
        return Ok(Kind::Lossy);
    }
    let codec_name = four_cc(format_id);
    // FLAC ou ALAC sem profundidade reconhecida (um FLAC de 8 bits, por exemplo) é sem perda: a
    // recusa é a de sempre, não a de codec com perda.
    if reads_depth_from_flags(format_id) {
        return Err(format!(
            "não consegui determinar a profundidade de bits de {codec_name}; sem isso não dá \
             para garantir reprodução sem perda"
        ));
    }
    Err(format!(
        "{codec_name}: sem profundidade de bits e fora dos codecs com perda suportados \
         (AAC-LC e MP3)"
    ))
}

/// Se dá para começar em `frame` na faixa de `total` frames; o fim exato conta. Um FLAC pode não declarar a
/// duração, e ela chega como 0: aí só o decodificador sabe onde a faixa acaba.
pub fn fits_in_track(frame: i64, total: i64) -> bool {
    frame >= 0 && (total <= 0 || frame <= total)
}

/// Quantos frames a leitura que parou em `reached` deixou de entregar. `None` quando nenhum, ou quando
/// a duração declarada não serve de prova.
fn missing_frames(resolution: Resolution, total: i64, reached: i64) -> Option<i64> {
    match resolution {
        Resolution::Lossless { .. } => (reached < total).then_some(total - reached),
        Resolution::Lossy { .. } => None,
    }
}

/// "0,02 s" ou "3:45". Um defeito pode tirar poucos milésimos, e por isso os centésimos.
fn duration_text(seconds: f64) -> String {
    if seconds < 0.01 {
        return "menos de 0,01 s".to_string();
    }
    if seconds < 60.0 {
        return format!("{seconds:.2} s").replace('.', ",");
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "é a duração de uma faixa, e já passou de zero"
    )]
    let seconds = seconds as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Bit/s em kbps, arredondado. Zero vira `None`: a tela mostra só o codec, nunca "0 kbps".
fn to_kbps(bits_per_second: u32) -> Option<u32> {
    let kbps = bits_per_second.saturating_add(500) / 1000;
    (kbps > 0).then_some(kbps)
}

/// O bitrate médio que o `AudioFile` por baixo do `ExtAudioFile` publica. `None` quando a
/// leitura falha: a faixa toca do mesmo jeito.
fn read_bitrate_kbps(file: ExtAudioFileRef) -> Option<u32> {
    // O `AudioFileID` pertence ao `ExtAudioFile`: não se fecha aqui.
    let mut audio_file: AudioFileID = std::ptr::null_mut();
    let mut size = size_of_u32::<AudioFileID>();
    // SAFETY: quem chama passa um arquivo aberto, e `size` é o tamanho de `audio_file`.
    let status = unsafe {
        ExtAudioFileGetProperty(
            file,
            kExtAudioFileProperty_AudioFile,
            &raw mut size,
            (&raw mut audio_file).cast(),
        )
    };
    if status != 0 || audio_file.is_null() {
        return None;
    }

    let mut bits_per_second: u32 = 0;
    let mut size = size_of_u32::<u32>();
    // SAFETY: `audio_file` não é nulo e vale enquanto o `ExtAudioFile` estiver aberto; `size` é o
    // tamanho de `bits_per_second`.
    let status = unsafe {
        AudioFileGetProperty(
            audio_file,
            kAudioFilePropertyBitRate,
            &raw mut size,
            (&raw mut bits_per_second).cast(),
        )
    };
    if status != 0 {
        return None;
    }
    to_kbps(bits_per_second)
}

/// Para o mesmo AAC, o decodificador da Apple dá uma de duas saídas, conforme o endereço da pilha módulo 64 na
/// hora da chamada (medido em 30/12/2026). Uma variável com este alinhamento o fixa em 0, que dá a saída de sempre.
#[repr(align(64))]
struct OnFixedStack(AudioBufferList);

impl AudioSource {
    /// Devolve mensagem de erro; `Ok` em caso de sucesso.
    #[expect(
        clippy::too_many_lines,
        reason = "é uma sequência de chamadas ao Core Audio, cada uma com a própria limpeza"
    )]
    pub fn open(path: &str) -> Result<Self, String> {
        let bytes = path.as_bytes();
        // SAFETY: `bytes` vive até a chamada voltar, e o tamanho passado é o dele. O alocador nulo é o
        // padrão do sistema.
        let url = unsafe {
            CFURLCreateFromFileSystemRepresentation(
                std::ptr::null(),
                bytes.as_ptr(),
                bytes.len().cast_signed() as CFIndex,
                Boolean::from(false),
            )
        };
        if url.is_null() {
            return Err(format!("caminho inválido: {path}"));
        }

        let mut file: ExtAudioFileRef = std::ptr::null_mut();
        // SAFETY: `url` não é nula, e `file` recebe o arquivo aberto.
        let status = unsafe { ExtAudioFileOpenURL(url, &raw mut file) };
        // SAFETY: `url` veio de uma função `Create`, então a posse é nossa, e nada a usa depois.
        unsafe { CFRelease(url.cast()) };
        if status != 0 {
            return Err(format!(
                "não consegui abrir o arquivo: {}",
                os_status_text(status)
            ));
        }

        let mut asbd = AudioStreamBasicDescription::default();
        let mut size = size_of_u32::<AudioStreamBasicDescription>();
        // SAFETY: `file` acabou de ser aberto, e `size` é o tamanho de `asbd`.
        let status = unsafe {
            ExtAudioFileGetProperty(
                file,
                kExtAudioFileProperty_FileDataFormat,
                &raw mut size,
                (&raw mut asbd).cast(),
            )
        };
        if status != 0 {
            // SAFETY: `file` está aberto, e a função volta sem usá-lo de novo.
            unsafe { ExtAudioFileDispose(file) };
            return Err(format!(
                "não consegui ler o formato do arquivo: {}",
                os_status_text(status)
            ));
        }

        let codec_name = four_cc(asbd.mFormatID);
        let resolution = match classify(asbd.mFormatID, asbd.mFormatFlags, asbd.mBitsPerChannel) {
            Ok(Kind::Lossless { sample_type, bits }) => Resolution::Lossless { sample_type, bits },
            Ok(Kind::Lossy) => Resolution::Lossy {
                bitrate_kbps: read_bitrate_kbps(file),
            },
            Err(message) => {
                // SAFETY: `file` está aberto, e a função volta sem usá-lo de novo.
                unsafe { ExtAudioFileDispose(file) };
                return Err(message);
            }
        };

        let mut total_frames: i64 = 0;
        let mut size = size_of_u32::<i64>();
        // SAFETY: `file` está aberto, e `size` é o tamanho de `total_frames`.
        let status = unsafe {
            ExtAudioFileGetProperty(
                file,
                kExtAudioFileProperty_FileLengthFrames,
                &raw mut size,
                (&raw mut total_frames).cast(),
            )
        };
        if status != 0 {
            // SAFETY: `file` está aberto, e a função volta sem usá-lo de novo.
            unsafe { ExtAudioFileDispose(file) };
            return Err(format!(
                "não consegui ler a duração: {}",
                os_status_text(status)
            ));
        }

        let file_name = std::path::Path::new(path).file_name().unwrap_or_default();
        Ok(Self {
            file,
            file_name: file_name.to_string_lossy().into_owned(),
            format: FileFormat {
                sample_rate: asbd.mSampleRate,
                resolution,
                channels: asbd.mChannelsPerFrame,
            },
            total_frames,
            codec_name,
            client_bytes_per_frame: 0,
            start: 0,
            position: 0,
        })
    }

    pub fn format(&self) -> FileFormat {
        self.format
    }

    pub fn total_frames(&self) -> i64 {
        self.total_frames
    }

    pub fn codec_name(&self) -> &str {
        &self.codec_name
    }

    /// Formato em que `read` entregará os frames. Precisa ser PCM.
    pub fn set_client_format(&mut self, asbd: &AudioStreamBasicDescription) -> Result<(), String> {
        // SAFETY: `self.file` fica aberto até o `Drop`, e o tamanho passado é o de `asbd`.
        let status = unsafe {
            ExtAudioFileSetProperty(
                self.file,
                kExtAudioFileProperty_ClientDataFormat,
                size_of_u32::<AudioStreamBasicDescription>(),
                std::ptr::from_ref(asbd).cast(),
            )
        };
        if status != 0 {
            return Err(format!(
                "o decodificador recusou o formato de entrega: {}",
                os_status_text(status)
            ));
        }
        self.client_bytes_per_frame = asbd.mBytesPerFrame;
        Ok(())
    }

    /// O formato que o decodificador de fato assumiu, relido dele. Pode divergir do que foi
    /// pedido, e é esse que descreve os bytes que `read` vai produzir.
    pub fn effective_client_format(&self) -> Result<AudioStreamBasicDescription, String> {
        let mut asbd = AudioStreamBasicDescription::default();
        let mut size = size_of_u32::<AudioStreamBasicDescription>();
        // SAFETY: `self.file` fica aberto até o `Drop`, e `size` é o tamanho de `asbd`.
        let status = unsafe {
            ExtAudioFileGetProperty(
                self.file,
                kExtAudioFileProperty_ClientDataFormat,
                &raw mut size,
                (&raw mut asbd).cast(),
            )
        };
        if status != 0 {
            return Err(format!(
                "não consegui confirmar o formato de entrega: {}",
                os_status_text(status)
            ));
        }
        Ok(asbd)
    }

    /// Posiciona a próxima leitura em `frame`, contado no rate do arquivo. A entrega é sempre
    /// no rate do arquivo, então é também o frame que o device recebe.
    pub fn seek(&mut self, frame: i64) -> Result<(), String> {
        if !fits_in_track(frame, self.total_frames) {
            return Err(format!(
                "a posição {frame} fica fora da faixa, que tem {} frames",
                self.total_frames
            ));
        }
        // SAFETY: `self.file` fica aberto até o `Drop`.
        let status = unsafe { ExtAudioFileSeek(self.file, frame) };
        if status != 0 {
            return Err(format!(
                "o decodificador não posicionou a faixa: {}",
                os_status_text(status)
            ));
        }
        // Confere em vez de confiar no noErr: um seek que cai noutro frame não dá erro nenhum,
        // só desloca a faixa inteira.
        let mut position: i64 = -1;
        // SAFETY: `self.file` fica aberto até o `Drop`, e `position` vive até a chamada voltar.
        let status = unsafe { ExtAudioFileTell(self.file, &raw mut position) };
        if status != 0 || position != frame {
            return Err(format!(
                "o decodificador posicionou a faixa no frame {position}, e não em {frame}"
            ));
        }
        self.start = frame;
        self.position = frame;
        Ok(())
    }

    /// O aviso de que a leitura acabou antes da hora, com o motivo quando ela falhou. `None` quando a
    /// faixa saiu inteira ou quando não há com o que comparar: a duração da faixa com perda pode ser
    /// estimada, e há arquivo que não declara nenhuma. Deste ainda se sabe quando ele já tinha acabado
    /// onde a leitura começou.
    pub fn early_end(mut self, failure: Option<&str>) -> Option<String> {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a contagem de frames fica muito abaixo de 2^53, até onde o `f64` é exato"
        )]
        let time = move |frames: i64| duration_text(frames as f64 / self.format.sample_rate);
        if let Some(failure) = failure {
            return Some(format!(
                "“{}” parou em {}: {failure}",
                self.file_name,
                time(self.position)
            ));
        }
        let (start, reached) = (self.start, self.position);
        if reached == start && self.ends_before(start) {
            return Some(format!(
                "“{}” acaba antes de {}, de onde deveria tocar",
                self.file_name,
                time(start)
            ));
        }
        let missing = missing_frames(self.format.resolution, self.total_frames, reached)?;
        Some(format!(
            "“{}” tocou com {} a menos do que declara: o arquivo pode estar danificado",
            self.file_name,
            time(missing)
        ))
    }

    /// Se a faixa acaba antes de `start`, de onde a leitura partiu e não trouxe nada. Só na que não declara
    /// a duração: nas outras, o `seek` já recusou a posição. Partir do fim exato também não traz nada, mas
    /// aí a música saiu inteira. Quem separa os dois é o frame anterior: se ele não vem, nem que seja por
    /// erro, nada prova que a música saiu.
    fn ends_before(&mut self, start: i64) -> bool {
        if self.total_frames > 0 || start == 0 {
            return false;
        }
        let mut last = vec![0u8; self.client_bytes_per_frame as usize];
        let read = self.seek(start - 1).and_then(|()| self.read(&mut last, 1));
        read != Ok(1)
    }

    /// Lê até `frames` para dentro de `dst`. Devolve quantos frames leu; 0 significa fim.
    pub fn read(&mut self, dst: &mut [u8], frames: u32) -> Result<u32, String> {
        if self.client_bytes_per_frame == 0 {
            return Err("o formato de entrega ainda não foi escolhido".to_string());
        }
        // `mDataByteSize` é `UInt32`: um pedido grande demais transbordaria e descreveria um
        // buffer menor do que o que seria escrito.
        let max_frames = u32::MAX / self.client_bytes_per_frame;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "truncar só diminuiria o pedido, que nunca passa do que cabe em `dst`"
        )]
        let capacity_frames = (dst.len() / self.client_bytes_per_frame as usize) as u32;
        let frames = frames.min(max_frames).min(capacity_frames);
        if frames == 0 {
            return Ok(0);
        }

        let mut list = OnFixedStack(AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: 0, // irrelevante para dados intercalados
                mDataByteSize: frames * self.client_bytes_per_frame,
                mData: dst.as_mut_ptr().cast(),
            }],
        });

        let mut frames_read = frames;
        // SAFETY: `list` descreve `dst`, e `frames` foi limitado ao que cabe nele no formato fixado em
        // `set_client_format`. `self.file` fica aberto até o `Drop`.
        let status = unsafe { ExtAudioFileRead(self.file, &raw mut frames_read, &raw mut list.0) };
        if status != 0 {
            return Err(format!(
                "o decodificador falhou: {}",
                os_status_text(status)
            ));
        }
        self.position += i64::from(frames_read);
        Ok(frames_read)
    }
}

impl Drop for AudioSource {
    fn drop(&mut self) {
        if !self.file.is_null() {
            // SAFETY: `self.file` não é nulo, e o `Drop` roda uma vez só.
            unsafe { ExtAudioFileDispose(self.file) };
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::assert_is_empty,
        clippy::cast_possible_truncation,
        reason = "as contagens são pequenas, e o `assert!` confere só que há dados"
    )]

    use super::*;

    fn integer(bits: u32) -> Resolution {
        Resolution::Lossless {
            sample_type: SampleType::Integer,
            bits,
        }
    }

    #[test]
    fn le_formato_do_flac_de_teste() {
        let path = crate::fixtures::path("t96_24.flac");
        let source = AudioSource::open(&path).expect("deveria abrir o arquivo");
        let f = source.format();

        assert_eq!(f.sample_rate, 96000.0);
        assert_eq!(f.resolution, integer(24));
        assert_eq!(f.channels, 2);
        assert_eq!(source.codec_name(), "flac");
        assert!(source.total_frames() > 0);
    }

    /// O formato de entrega deste Mac: float32 intercalado, no rate do arquivo.
    fn float32_delivery(source: &AudioSource) -> AudioStreamBasicDescription {
        let format = source.format();
        AudioStreamBasicDescription {
            mSampleRate: format.sample_rate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 4 * format.channels,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4 * format.channels,
            mChannelsPerFrame: format.channels,
            mBitsPerChannel: 32,
            mReserved: 0,
        }
    }

    /// Abre o arquivo pronto para ler, posicionado em `start` quando há um.
    fn opened_at(name: &str, start: Option<i64>) -> (AudioSource, usize) {
        let mut source = AudioSource::open(&crate::fixtures::path(name)).expect("abrir");
        let delivery = float32_delivery(&source);
        source.set_client_format(&delivery).expect("formato");
        if let Some(frame) = start {
            source.seek(frame).expect("seek");
        }
        (source, delivery.mBytesPerFrame as usize)
    }

    fn read_to_end(source: &mut AudioSource, bytes_per_frame: usize) -> Vec<u8> {
        let mut all = Vec::new();
        let mut block = vec![0u8; 4096 * bytes_per_frame];
        loop {
            let frames = source.read(&mut block, 4096).expect("ler") as usize;
            if frames == 0 {
                return all;
            }
            all.extend_from_slice(&block[..frames * bytes_per_frame]);
        }
    }

    /// A mesma leitura, com a pilha `N` bytes mais funda.
    #[inline(never)]
    fn read_deeper<const N: usize>(name: &str) -> Vec<u8> {
        let depth = std::hint::black_box([0u8; N]);
        let (mut source, bytes_per_frame) = opened_at(name, None);
        let music = read_to_end(&mut source, bytes_per_frame);
        std::hint::black_box(&depth);
        music
    }

    /// Sem isto, mudar o código de quem lê, ou só movê-lo de crate, trocaria as amostras do AAC.
    #[test]
    fn a_musica_nao_depende_da_pilha_de_quem_le() {
        for name in ["t44_aac.m4a", "t44_mp3.mp3", "t44_16.flac"] {
            let music = read_deeper::<16>(name);
            assert!(!music.is_empty(), "{name}");
            assert!(music == read_deeper::<32>(name), "{name}, 32");
            assert!(music == read_deeper::<48>(name), "{name}, 48");
            assert!(music == read_deeper::<64>(name), "{name}, 64");
        }
    }

    /// Frames de `cut` que diferem do trecho de `whole` a partir de `start`.
    fn diverging_frames(
        whole: &[u8],
        cut: &[u8],
        start: usize,
        bytes_per_frame: usize,
    ) -> Vec<usize> {
        let reference = &whole[start * bytes_per_frame..];
        assert_eq!(reference.len(), cut.len(), "o seek mudou a duração");
        reference
            .chunks(bytes_per_frame)
            .zip(cut.chunks(bytes_per_frame))
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(frame, _)| frame)
            .collect()
    }

    #[test]
    fn seek_no_flac_entrega_o_mesmo_que_ler_do_inicio_e_pular() {
        const INICIO: i64 = 100_003;
        let (mut inteiro, bytes_por_frame) = opened_at("t44_16.flac", None);
        let (mut cortado, _) = opened_at("t44_16.flac", Some(INICIO));

        let tudo = read_to_end(&mut inteiro, bytes_por_frame);
        let resto = read_to_end(&mut cortado, bytes_por_frame);

        assert!(!resto.is_empty());
        assert_eq!(
            diverging_frames(&tudo, &resto, INICIO as usize, bytes_por_frame),
            Vec::<usize>::new()
        );
    }

    /// Com perda, o decodificador precisa de pré-roll para reconstruir o primeiro bloco depois
    /// do ponto, e o `ExtAudioFile` o faz sozinho: medido em 31/10, nenhum frame diverge da
    /// leitura contínua. Um seek deslocado divergiria até o fim.
    #[test]
    fn seek_com_perda_entrega_o_mesmo_que_ler_do_inicio_e_pular() {
        const INICIO: i64 = 100_003;
        for nome in ["t44_aac.m4a", "t44_mp3.mp3"] {
            let (mut inteiro, bytes_por_frame) = opened_at(nome, None);
            let (mut cortado, _) = opened_at(nome, Some(INICIO));

            let tudo = read_to_end(&mut inteiro, bytes_por_frame);
            let resto = read_to_end(&mut cortado, bytes_por_frame);

            assert_eq!(
                diverging_frames(&tudo, &resto, INICIO as usize, bytes_por_frame),
                Vec::<usize>::new(),
                "{nome}"
            );
        }
    }

    #[test]
    fn seek_alem_do_fim_e_recusado() {
        let (mut source, _) = opened_at("t44_16.flac", None);
        let total = source.total_frames();

        assert!(source.seek(total + 1).is_err());
        assert!(source.seek(-1).is_err());
        assert!(
            source.seek(total).is_ok(),
            "o fim exato é uma posição válida"
        );
    }

    /// O total 0 é o de um FLAC que não declara a duração: ali não há fim a comparar.
    #[test]
    fn sem_total_declarado_qualquer_posicao_a_partir_do_inicio_cabe() {
        assert!(fits_in_track(1_000, 1_000));
        assert!(!fits_in_track(1_001, 1_000));
        assert!(!fits_in_track(-1, 1_000));
        assert!(fits_in_track(1_001, 0));
        assert!(!fits_in_track(-1, 0));
    }

    #[test]
    fn so_falta_frame_na_faixa_sem_perda_que_declara_a_duracao() {
        let lossless = integer(16);
        let float = Resolution::Lossless {
            sample_type: SampleType::Float,
            bits: 32,
        };
        let lossy = Resolution::Lossy { bitrate_kbps: None };

        assert_eq!(missing_frames(lossless, 1_000, 1_000), None);
        assert_eq!(missing_frames(lossless, 1_000, 999), Some(1));
        assert_eq!(missing_frames(float, 1_000, 999), Some(1));
        assert_eq!(missing_frames(lossless, 1_000, 0), Some(1_000));
        // Mais do que o declarado: nada faltou.
        assert_eq!(missing_frames(lossless, 1_000, 1_001), None);
        // Um FLAC pode não declarar a duração, e ela chega como 0.
        assert_eq!(missing_frames(lossless, 0, 1_000), None);
        assert_eq!(missing_frames(lossy, 1_000, 10), None);
    }

    #[test]
    fn o_tempo_que_faltou_se_le_do_milesimo_ao_minuto() {
        assert_eq!(duration_text(0.0001), "menos de 0,01 s");
        assert_eq!(duration_text(0.023), "0,02 s");
        assert_eq!(duration_text(4.1), "4,10 s");
        assert_eq!(duration_text(65.9), "1:05");
        assert_eq!(duration_text(3_600.0), "60:00");
    }

    /// Nenhuma fixture íntegra pode ser dada como incompleta, do início ou do meio.
    #[test]
    fn arquivo_integro_nao_tem_o_que_avisar() {
        for name in [
            "t44_16.flac",
            "t48_16_mono.flac",
            "t44_alac.m4a",
            "t44_aac.m4a",
            "t44_mp3.mp3",
        ] {
            for start in [None, Some(100_003)] {
                let (mut source, bytes_per_frame) = opened_at(name, start);
                read_to_end(&mut source, bytes_per_frame);

                assert_eq!(source.early_end(None), None, "{name}, de {start:?}");
            }
        }
    }

    #[test]
    fn ler_antes_de_escolher_o_formato_e_erro_e_nao_fim() {
        let mut source = AudioSource::open(&crate::fixtures::path("t44_16.flac")).expect("abrir");

        assert!(source.read(&mut [0; 64], 8).is_err());
    }

    #[test]
    fn arquivo_inexistente_devolve_erro() {
        assert!(AudioSource::open("/tmp/nao-existe-mesmo.flac").is_err());
    }

    #[test]
    fn codigo_do_codec_sai_sem_espaco_e_sem_ponto() {
        assert_eq!(four_cc(kAudioFormatMPEG4AAC), "aac");
        assert_eq!(four_cc(kAudioFormatMPEGLayer3), "mp3");
        assert_eq!(four_cc(kAudioFormatMPEG4AAC_HE), "aach");
        assert_eq!(four_cc(kAudioFormatFLAC), "flac");
        assert_eq!(four_cc(1), "1");
    }

    // No AAC os format flags guardam o tipo de objeto MPEG-4 (2 = LC), que coincide com o flag
    // de 20 bits do ALAC: lidos como profundidade, um AAC viraria "20 bits sem perda".
    #[test]
    fn flags_do_aac_nao_viram_profundidade_de_bits() {
        assert_eq!(declared_bit_depth(kAudioFormatMPEG4AAC, 2, 0), 0);
        assert_eq!(declared_bit_depth(kAudioFormatMPEGLayer3, 0, 0), 0);
    }

    // O µ-law e o A-law declaram 8 bits por canal, que é o tamanho do código. Lidos como resolução, a tela
    // os mostrava como faixa sem perda de 8 bits.
    #[test]
    fn os_8_bits_do_mu_law_e_do_a_law_nao_sao_resolucao() {
        for (format_id, name) in [(kAudioFormatULaw, "ulaw"), (kAudioFormatALaw, "alaw")] {
            assert_eq!(
                classify(format_id, 0, 8),
                Err(format!(
                    "{name}: sem profundidade de bits e fora dos codecs com perda suportados \
                     (AAC-LC e MP3)"
                ))
            );
        }
        assert_eq!(
            classify(kAudioFormatLinearPCM, 0, 8),
            Ok(Kind::Lossless {
                sample_type: SampleType::Integer,
                bits: 8
            })
        );
    }

    // O flag de float do PCM e o de 16 bits do FLAC e do ALAC são o mesmo bit: lido fora do PCM, todo FLAC
    // de CD viraria float.
    #[test]
    fn so_o_pcm_linear_diz_que_a_amostra_e_float() {
        let lossless = |sample_type, bits| Ok(Kind::Lossless { sample_type, bits });
        let sixteen = kAppleLosslessFormatFlag_16BitSourceData;
        assert_eq!(sixteen, kAudioFormatFlagIsFloat);

        assert_eq!(
            classify(kAudioFormatLinearPCM, kAudioFormatFlagIsFloat, 32),
            lossless(SampleType::Float, 32)
        );
        assert_eq!(
            classify(kAudioFormatLinearPCM, kAudioFormatFlagIsSignedInteger, 32),
            lossless(SampleType::Integer, 32)
        );
        for format_id in [kAudioFormatFLAC, kAudioFormatAppleLossless] {
            assert_eq!(
                classify(format_id, sixteen, 0),
                lossless(SampleType::Integer, 16)
            );
        }
    }

    #[test]
    fn flac_e_alac_leem_a_profundidade_dos_flags() {
        assert_eq!(
            declared_bit_depth(
                kAudioFormatFLAC,
                kAppleLosslessFormatFlag_24BitSourceData,
                0
            ),
            24
        );
        assert_eq!(
            declared_bit_depth(
                kAudioFormatAppleLossless,
                kAppleLosslessFormatFlag_16BitSourceData,
                0
            ),
            16
        );
        assert_eq!(declared_bit_depth(kAudioFormatLinearPCM, 0, 16), 16);
    }

    #[test]
    fn bitrate_que_arredonda_para_zero_vira_ausente() {
        assert_eq!(to_kbps(0), None);
        assert_eq!(to_kbps(499), None);
        assert_eq!(to_kbps(339_163), Some(339));
        assert_eq!(to_kbps(191_998), Some(192));
        assert_eq!(to_kbps(u32::MAX), Some(4_294_967));
    }

    #[test]
    fn aac_lc_abre_como_faixa_com_perda_com_bitrate() {
        let source = AudioSource::open(&crate::fixtures::path("t44_aac.m4a"))
            .expect("deveria abrir o AAC-LC");
        let f = source.format();

        assert_eq!(source.codec_name(), "aac");
        assert_eq!(f.sample_rate, 44100.0);
        assert_eq!(f.channels, 2);
        let Resolution::Lossy {
            bitrate_kbps: Some(kbps),
        } = f.resolution
        else {
            panic!("deveria ser com perda e com bitrate: {:?}", f.resolution);
        };
        // Faixa, e não valor exato: o AAC sai em VBR, e o bitrate depende do encoder da Apple.
        assert!(kbps > 0 && kbps <= 400, "{kbps}");
        // 6 s exatos: o priming do encoder (2112 frames) não entra. Uma tolerância de 0,05 s o
        // aceitaria, porque 2112 frames são 0,048 s.
        assert_eq!(source.total_frames(), 264_600);
    }

    #[test]
    fn mp3_abre_como_faixa_com_perda_com_bitrate() {
        let source =
            AudioSource::open(&crate::fixtures::path("t44_mp3.mp3")).expect("deveria abrir o MP3");

        assert_eq!(source.codec_name(), "mp3");
        let Resolution::Lossy {
            bitrate_kbps: Some(kbps),
        } = source.format().resolution
        else {
            panic!("deveria ser com perda e com bitrate");
        };
        assert!((190..=194).contains(&kbps), "{kbps}");
    }

    #[test]
    fn he_aac_e_recusado_com_o_nome_do_codec() {
        let Err(erro) = AudioSource::open(&crate::fixtures::path("t44_heaac.m4a")) else {
            panic!("o HE-AAC fica fora por enquanto");
        };

        assert_eq!(
            erro,
            "aach: sem profundidade de bits e fora dos codecs com perda suportados \
             (AAC-LC e MP3)"
        );
    }

    #[test]
    fn alac_em_m4a_continua_sem_perda() {
        let source = AudioSource::open(&crate::fixtures::path("t44_alac.m4a"))
            .expect("deveria abrir o ALAC");

        assert_eq!(source.codec_name(), "alac");
        assert_eq!(source.format().resolution, integer(16));
    }

    // Um FLAC de 8 bits chega sem profundidade reconhecida ("from UNKNOWN source bit depth" no
    // afinfo): continua recusado com a mensagem de sempre, sem ser tratado como codec com perda.
    #[test]
    fn flac_sem_profundidade_reconhecida_mantem_a_recusa_de_sempre() {
        assert_eq!(
            classify(kAudioFormatFLAC, 0, 0),
            Err(
                "não consegui determinar a profundidade de bits de flac; sem isso não dá para \
                 garantir reprodução sem perda"
                    .to_string()
            )
        );
        assert_eq!(
            classify(kAudioFormatAppleLossless, 0, 0),
            Err(
                "não consegui determinar a profundidade de bits de alac; sem isso não dá para \
                 garantir reprodução sem perda"
                    .to_string()
            )
        );
    }

    #[test]
    fn classificacao_separa_sem_perda_com_perda_e_recusa() {
        assert_eq!(
            classify(
                kAudioFormatFLAC,
                kAppleLosslessFormatFlag_24BitSourceData,
                0
            ),
            Ok(Kind::Lossless {
                sample_type: SampleType::Integer,
                bits: 24
            })
        );
        assert_eq!(classify(kAudioFormatMPEG4AAC, 0, 0), Ok(Kind::Lossy));
        assert_eq!(classify(kAudioFormatMPEGLayer3, 0, 0), Ok(Kind::Lossy));
        assert_eq!(
            classify(kAudioFormatMPEG4AAC_HE, 0, 0),
            Err(
                "aach: sem profundidade de bits e fora dos codecs com perda suportados \
                 (AAC-LC e MP3)"
                    .to_string()
            )
        );
    }
}
