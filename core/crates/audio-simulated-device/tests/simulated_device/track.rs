//! As faixas dos testes. O teste sorteia as amostras, grava o WAV à mão e sabe, sem decodificar nada,
//! os bytes que o device tem de receber.

use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::device::Sample;

/// Os formatos em que a faixa pode estar guardada. O `afconvert` do macOS faz os que não são WAV.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Container {
    Wav,
    Flac,
    Alac,
    Aiff,
    Caf,
    /// Com perda: as amostras que saem não são as do teste.
    Aac,
    /// Os códigos de telefonia, também com perda, cada um num container.
    MuLawWav,
    ALawCaf,
    /// Float de 32 bits, cada um com a ordem de bytes do seu container.
    Float32Aifc,
    Float32Caf,
    Float64Wav,
}

#[derive(Clone, Debug)]
enum Samples {
    Integer(Vec<i32>),
    Float32(Vec<f32>),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Spec {
    pub(crate) rate: u32,
    pub(crate) bits: u32,
    pub(crate) channels: u16,
    pub(crate) frames: u32,
}

impl Spec {
    /// Estéreo de 24 bits, com `tenths` décimos de segundo e uns frames a mais, para o fim da faixa
    /// cair no meio de um bloco do device.
    pub(crate) fn stereo24(rate: u32, tenths: u32) -> Self {
        Self {
            rate,
            bits: 24,
            channels: 2,
            frames: rate * tenths / 10 + 37,
        }
    }

    /// O mesmo com as amostras em float de 32 bits, para `Track::float_noise`.
    pub(crate) fn float32(rate: u32, tenths: u32) -> Self {
        Self {
            bits: 32,
            ..Self::stereo24(rate, tenths)
        }
    }
}

/// Uma faixa no disco e as amostras dela. O arquivo some junto com ela.
#[derive(Debug)]
pub(crate) struct Track {
    pub(crate) spec: Spec,
    path: PathBuf,
    samples: Samples,
}

impl Track {
    /// Ruído de ponta a ponta: sem período, um frame perdido ou repetido aparece na hora.
    pub(crate) fn noise(spec: Spec) -> Self {
        let full_scale = 1i32 << (spec.bits - 1);
        let count = spec.frames as usize * usize::from(spec.channels);
        let mut samples = vec![full_scale - 1, -full_scale, 1, -1, 0];
        let mut state = u64::from(next_number()) << 32 | 0x9E37_79B9;
        while samples.len() < count {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let high = (state >> 32) as u32;
            samples.push(high.cast_signed() >> (32 - spec.bits));
        }
        samples.truncate(count);
        Self::with_samples(spec, samples)
    }

    /// Em float32, com o que um inteiro não guarda: picos acima de 0 dB, o zero negativo e valores menores que
    /// o último bit de 24. Também o que não é número: consertar um arquivo ruim não é papel do player. O ruído
    /// vai até o dobro do fundo de escala.
    pub(crate) fn float_noise(spec: Spec) -> Self {
        assert_eq!(spec.bits, 32, "o float daqui é de 32 bits");
        let count = spec.frames as usize * usize::from(spec.channels);
        let mut samples = vec![1.0, -1.0, 1.5, -8.0, -0.0, 1e-9, f32::MIN_POSITIVE, 1e-40];
        samples.extend([f32::INFINITY, f32::NEG_INFINITY]);
        samples.extend([0x7FC0_0000, 0xFFC0_1234, 0x7FA0_0001].map(f32::from_bits));
        let mut state = next_number() | 1;
        while samples.len() < count {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            // Todo o expoente e o sinal ficam na faixa de 1 a 2; a mantissa inteira é sorteada.
            let magnitude = f32::from_bits(0x3F80_0000 | state >> 9);
            samples.push(if state & 1 == 0 {
                magnitude
            } else {
                -magnitude
            });
        }
        Self::new(spec, Samples::Float32(samples))
    }

    pub(crate) fn with_samples(spec: Spec, samples: Vec<i32>) -> Self {
        Self::new(spec, Samples::Integer(samples))
    }

    fn new(spec: Spec, samples: Samples) -> Self {
        let track = Self {
            spec,
            path: new_path("wav"),
            samples,
        };
        std::fs::write(&track.path, track.wav_bytes()).expect("gravar o WAV do teste");
        track
    }

    /// A mesma música noutro formato.
    pub(crate) fn stored_as(&self, container: Container) -> Self {
        let bits = self.spec.bits;
        let (extension, file, data) = match container {
            Container::Wav => ("wav", "WAVE", format!("LEI{bits}")),
            Container::Flac => ("flac", "flac", "flac".to_string()),
            Container::Alac => ("m4a", "m4af", "alac".to_string()),
            Container::Aiff => ("aiff", "AIFF", format!("BEI{bits}")),
            Container::Caf => ("caf", "caff", format!("LEI{bits}")),
            Container::Aac => ("m4a", "m4af", "aac".to_string()),
            Container::MuLawWav => ("wav", "WAVE", "ulaw".to_string()),
            Container::ALawCaf => ("caf", "caff", "alaw".to_string()),
            Container::Float32Aifc => ("aifc", "AIFC", "BEF32".to_string()),
            Container::Float32Caf => ("caf", "caff", "LEF32".to_string()),
            Container::Float64Wav => ("wav", "WAVE", "LEF64".to_string()),
        };
        let path = new_path(extension);
        let converted = Command::new("/usr/bin/afconvert")
            .args(["-f", file, "-d", &data])
            .arg(&self.path)
            .arg(&path)
            .output()
            .expect("o afconvert deveria rodar");
        assert!(converted.status.success(), "{converted:?}");
        Self {
            spec: self.spec,
            path,
            samples: self.samples.clone(),
        }
    }

    pub(crate) fn path(&self) -> &str {
        self.path.to_str().expect("o caminho do teste é UTF-8")
    }

    pub(crate) fn file_name(&self) -> &str {
        let name = self.path.file_name().and_then(|name| name.to_str());
        name.expect("o caminho do teste é UTF-8")
    }

    /// Põe o arquivo de `other` no lugar do desta faixa, sem mudar o caminho.
    pub(crate) fn overwrite_file_with(&self, other: &Track) {
        std::fs::copy(&other.path, &self.path).expect("trocar o arquivo da faixa");
    }

    /// Estraga o arquivo a partir de `part`, de 0 a 1: um defeito de disco ou um download ruim.
    pub(crate) fn damage_file(&self, part: f64, damage: impl FnOnce(&mut Vec<u8>, usize)) {
        let mut bytes = std::fs::read(&self.path).expect("ler a faixa");
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            clippy::cast_sign_loss,
            reason = "o arquivo tem poucos MB, e o ponto não precisa ser exato"
        )]
        let at = (bytes.len() as f64 * part) as usize;
        damage(&mut bytes, at);
        // Sem esvaziar o arquivo antes, como faria o `fs::write`: a produtora pode estar lendo dele.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .open(&self.path)
            .expect("abrir a faixa para danificar");
        file.write_all(&bytes).expect("gravar a faixa danificada");
        file.set_len(bytes.len() as u64)
            .expect("encurtar a faixa danificada");
    }

    /// Zera a duração que o FLAC declara, como faz quem o grava sem saber quando vai acabar.
    pub(crate) fn hide_duration(&self) {
        /// Os 36 bits da contagem de frames no STREAMINFO, que é sempre o primeiro bloco do arquivo.
        const HIGH_BITS: usize = 21;
        const LOW_BYTES: std::ops::Range<usize> = 22..26;
        self.damage_file(0.0, |bytes, _| {
            assert_eq!(&bytes[..5], b"fLaC\0", "o STREAMINFO não vem primeiro");
            bytes[HIGH_BITS] &= 0xF0;
            bytes[LOW_BYTES].fill(0);
        });
    }

    /// Os bytes que um device de `channels` canais tem de receber de uma faixa de inteiros: os canais dela na
    /// mesma ordem, e silêncio nos que sobram.
    pub(crate) fn in_channels(&self, sample: Sample, channels: u32) -> Vec<u8> {
        let Samples::Integer(samples) = &self.samples else {
            panic!("a faixa é de float");
        };
        let frame = (sample.bytes() * channels) as usize;
        let mut out = Vec::with_capacity(self.spec.frames as usize * frame);
        for values in samples.chunks(usize::from(self.spec.channels)) {
            let end = out.len() + frame;
            for &value in values {
                self.push_sample(&mut out, value, sample);
            }
            out.resize(end, 0);
        }
        out
    }

    /// Os bytes que um device estéreo tem de receber, com cada amostra guardada como `sample`. Mono
    /// sai igual nos dois canais.
    pub(crate) fn in_stereo(&self, sample: Sample) -> Vec<u8> {
        let copies = if self.spec.channels == 1 { 2 } else { 1 };
        let samples = match &self.samples {
            Samples::Integer(samples) => samples,
            Samples::Float32(samples) => {
                assert_eq!(sample, Sample::Float32, "só o float32 o guarda exato");
                let mut out = Vec::with_capacity(samples.len() * copies * 4);
                for value in samples {
                    for _ in 0..copies {
                        out.extend(value.to_le_bytes());
                    }
                }
                return out;
            }
        };
        let mut out = Vec::with_capacity(samples.len() * copies * 4);
        for &value in samples {
            for _ in 0..copies {
                self.push_sample(&mut out, value, sample);
            }
        }
        out
    }

    fn push_sample(&self, out: &mut Vec<u8>, value: i32, sample: Sample) {
        match sample {
            Sample::Float32 => {
                let full_scale = f64::from(1u32 << (self.spec.bits - 1));
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "exato: a divisão é por potência de 2, e 24 bits cabem na mantissa do `f32`"
                )]
                let value = (f64::from(value) / full_scale) as f32;
                out.extend(value.to_le_bytes());
            }
            Sample::Int16 | Sample::Int24 | Sample::Int32 => {
                let value = value << (sample.bits() - self.spec.bits);
                out.extend(&value.to_le_bytes()[..sample.bytes() as usize]);
            }
            // O quarto byte é enchimento, que o DAC ignora. O decodificador da Apple o deixa zerado.
            Sample::Int24In32 => {
                let value = value << (sample.bits() - self.spec.bits);
                out.extend(&value.to_le_bytes()[..3]);
                out.push(0);
            }
            Sample::Int20In32 => unreachable!("o player não alimenta um callback de 20 bits"),
        }
    }

    fn wav_bytes(&self) -> Vec<u8> {
        const PCM: u16 = 1;
        const IEEE_FLOAT: u16 = 3;
        const HEADER_AFTER_RIFF_SIZE: u32 = 36;
        let sample_bytes = self.spec.bits / 8;
        let (encoding, data) = match &self.samples {
            Samples::Integer(samples) => {
                let mut data = Vec::with_capacity(samples.len() * sample_bytes as usize);
                for value in samples {
                    data.extend(&value.to_le_bytes()[..sample_bytes as usize]);
                }
                (PCM, data)
            }
            Samples::Float32(samples) => (IEEE_FLOAT, float_bytes(samples)),
        };
        let frame_bytes = sample_bytes * u32::from(self.spec.channels);
        let data_bytes = self.spec.frames * frame_bytes;
        let mut out = Vec::with_capacity(data_bytes as usize + 44);
        out.extend(b"RIFF");
        out.extend((HEADER_AFTER_RIFF_SIZE + data_bytes).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(encoding.to_le_bytes());
        out.extend(self.spec.channels.to_le_bytes());
        out.extend(self.spec.rate.to_le_bytes());
        out.extend((self.spec.rate * frame_bytes).to_le_bytes());
        out.extend(&frame_bytes.to_le_bytes()[..2]);
        out.extend(&self.spec.bits.to_le_bytes()[..2]);
        out.extend(b"data");
        out.extend(data_bytes.to_le_bytes());
        out.extend(data);
        // Todo bloco de um RIFF ocupa um número par de bytes.
        if out.len() % 2 == 1 {
            out.push(0);
        }
        out
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.path) {
            eprintln!("sobrou {}: {error}", self.path.display());
        }
    }
}

fn float_bytes(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 4);
    for sample in samples {
        out.extend(sample.to_le_bytes());
    }
    out
}

fn next_number() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Um caminho novo na pasta que o cargo reserva aos testes. O pid separa os processos do nextest.
pub(crate) fn new_path(extension: &str) -> PathBuf {
    let name = format!("faixa-{}-{}.{extension}", std::process::id(), next_number());
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name)
}
