//! A CLI. Fica numa biblioteca para os testes do device simulado a executarem no próprio processo; o `main.rs` só
//! instala o tratador de sinal e sai com o código que vem daqui.

#![forbid(unsafe_code)]
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "é a CLI: o terminal é a interface dela"
)]

use std::io::Write;

use audio_domain::bit_perfect::Verdict;
use audio_domain::output_mode::OutputMode;
use audio_domain::transitions::PlayerState;
use audio_domain::tuning::curve::{Curve, parse as parse_curve};
use audio_domain::volume::{VolumeRequest, VolumeUnit, parse_volume};
use audio_engine::engine::{DEFAULT_CEILING, DeviceReport, Engine, LoadedTrack, VolumeOutcome};
use audio_hal::ffi::{
    AudioStreamBasicDescription, kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved,
    kAudioFormatFlagIsNonMixable,
};
use audio_hal::interrupt::interrupted;
use audio_hal::playback::PlaybackReader;

const DUMP_BLOCK_FRAMES: usize = 512;

fn print_track_report(path: &str, track: &LoadedTrack) {
    println!("arquivo  : {path}");
    println!(
        "fonte    : {} {} Hz / {} / {} canais / {:.1} s",
        track.codec,
        track.sample_rate,
        resolution_text(track),
        track.channels,
        track.total_seconds
    );
    println!("device   : {}", track.device_name);
}

/// "24 bits" no arquivo sem perda; "339 kbps" no com perda, que não tem bits a mostrar.
fn resolution_text(track: &LoadedTrack) -> String {
    match (track.bit_depth, track.bitrate_kbps) {
        (Some(bits), _) => format!("{bits} bits"),
        (None, Some(kbps)) => format!("{kbps} kbps"),
        (None, None) => "com perda".to_string(),
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "um rate cabe de sobra num `i64`"
)]
fn describe_format(f: &AudioStreamBasicDescription) -> String {
    let kind = if f.mFormatFlags & kAudioFormatFlagIsFloat != 0 {
        "float"
    } else {
        "inteiro"
    };
    let layout = if f.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0 {
        ", não intercalado"
    } else {
        ""
    };
    // Num formato misturável, o macOS só chega ao device por float32.
    let mixing = if f.mFormatFlags & kAudioFormatFlagIsNonMixable != 0 {
        ", não misturável"
    } else {
        ""
    };
    format!(
        "{} Hz / {} bits {} / {} canais{}{}",
        f.mSampleRate as i64, f.mBitsPerChannel, kind, f.mChannelsPerFrame, layout, mixing
    )
}

/// Sem esta linha não há como saber, olhando a saída, se o que tocou passou pelo filtro.
fn tuning_line(curve: Option<&Curve>) -> String {
    match curve {
        None => "afinação : desligada".to_string(),
        Some(curve) => {
            let points = curve.points();
            format!(
                "afinação : {} pontos, {:.0}-{:.0} Hz, preamp {:.1} dB",
                points.len(),
                points[0].hz,
                points[points.len() - 1].hz,
                curve.preamp_db()
            )
        }
    }
}

/// O que dizer do som, se mudou desde `last`. `None` em `now` é o device já solto, e aí não há o que dizer.
fn verdict_line(now: Option<Verdict>, last: Option<Verdict>) -> Option<String> {
    let now = now.filter(|_| now != last)?;
    Some(format!("veredito : {now}"))
}

/// Imprime o veredito, se mudou desde `last`, e devolve o que vale agora.
fn report_verdict(engine: &Engine, last: Option<Verdict>) -> Option<Verdict> {
    let now = engine.status().verdict();
    if let Some(line) = verdict_line(now, last) {
        println!("{line}");
    }
    now
}

/// Num formato de mais de dois canais, o decodificador põe o mono só no primeiro.
fn mono_notice(file_channels: u32, report: &DeviceReport) -> Option<String> {
    if report.duplicate_mono_to_stereo {
        return Some("aviso    : arquivo mono, será duplicado nos dois canais".to_string());
    }
    let channels = report.negotiated.mChannelsPerFrame;
    (file_channels == 1 && channels > 2).then(|| {
        format!("aviso    : arquivo mono num formato de {channels} canais: sai só no primeiro")
    })
}

/// No compartilhado o volume é o do sistema, e o teto não existe: quem pediu um precisa saber.
fn ceiling_notice(mode: OutputMode, ceiling_given: bool) -> Option<String> {
    (mode == OutputMode::Shared && ceiling_given)
        .then(|| "aviso    : --max-volume não tem efeito no compartilhado".to_string())
}

/// O arquivo, o device e o que foi negociado entre os dois: é como se responde "por que este arquivo não
/// toca" e "ele escolheu o formato físico certo". Depois da partida, é o que ela abriu e negociou; se ela
/// falhou antes de negociar, ainda é o da carga. Aqui nada se diz do som: isso é do veredito, e só com o
/// device conferido.
#[expect(
    clippy::cast_precision_loss,
    reason = "o frame fica muito abaixo de 2^53, até onde o `f64` é exato"
)]
fn print_report(engine: &Engine, options: &Options) {
    let track = engine.loaded_track();
    if let Some(track) = &track {
        print_track_report(&options.path, track);
        if let Some(frame) = options.start_at {
            println!(
                "início   : frame {frame} ({:.3} s)",
                frame as f64 / track.sample_rate
            );
        }
    }
    if options.mode == OutputMode::Shared {
        println!("modo     : compartilhado — os outros apps tocam junto");
    }
    if let Some(report) = engine.device_report() {
        print_device_report(&report);
        if let Some(notice) = track.and_then(|track| mono_notice(track.channels, &report)) {
            println!("{notice}");
        }
    }
    println!("{}", tuning_line(options.tuning.as_ref()));
}

/// Relata uma partida que já aconteceu, e devolve o que ela deu com o primeiro veredito. A que falhou também
/// tem relatório, que ajuda a entender o erro; `None` é ela.
fn report_start<T>(
    engine: &Engine,
    options: &Options,
    started: Result<T, String>,
) -> Option<(T, Option<Verdict>)> {
    print_report(engine, options);
    match started {
        Ok(started) => {
            report_volume(engine, options);
            Some((started, report_verdict(engine, None)))
        }
        Err(error) => {
            eprintln!("erro: {error}");
            None
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "um rate cabe de sobra num `i64`"
)]
fn print_device_report(report: &DeviceReport) {
    println!("rate atual: {} Hz", report.nominal_rate as i64);

    let rates: Vec<String> = report
        .supported_rates
        .iter()
        .map(|r| {
            if (r.maximum - r.minimum).abs() < 0.5 {
                format!("{}", r.minimum as i64)
            } else {
                format!("{}-{}", r.minimum as i64, r.maximum as i64)
            }
        })
        .collect();
    println!("rates    : {}", rates.join(", "));
    println!(
        "formatos : {} físicos disponíveis",
        report.physical_formats.len()
    );
    for f in &report.physical_formats {
        println!("           {}", describe_format(f));
    }
    if report.volume >= 0.0 {
        println!("volume   : {:.0}%", report.volume * 100.0);
    }
    println!("negociado: {}", describe_format(&report.negotiated));
}

/// Formata o volume aplicado a partir do que foi de fato lido do hardware. `decibels` como
/// NaN é o sinal de que a leitura falhou — mesma situação que o antigo "desconhecido".
fn describe_volume_outcome(outcome: &VolumeOutcome) -> String {
    if outcome.decibels.is_nan() {
        "desconhecido".to_string()
    } else {
        format!(
            "{:.0}% ({:.1} dB)",
            outcome.scalar * 100.0,
            outcome.decibels
        )
    }
}

/// Espelha as linhas que a CLI sempre imprimiu para o volume: pedido explícito, teto que não
/// precisou agir, teto que baixou o volume, teto que falhou ao baixar (não-fatal, mas o
/// motivo não pode se perder), ou device sem controle algum.
fn print_volume_outcome(outcome: &VolumeOutcome, explicit_request: bool, ceiling: f64) {
    if let Some(warning) = &outcome.warning {
        println!("aviso    : {warning}");
        return;
    }

    if !explicit_request && outcome.previous_scalar < 0.0 {
        println!("volume   : device sem controle de volume; teto não aplicável");
        return;
    }

    let applied = describe_volume_outcome(outcome);
    if explicit_request {
        print!("volume   : {applied}");
        if outcome.previous_scalar >= 0.0 {
            print!(" [era {:.0}%]", outcome.previous_scalar * 100.0);
        }
        println!();
    } else if outcome.lowered_by_ceiling {
        println!(
            "volume   : {applied} [baixado do teto: estava em {:.0}%]",
            outcome.previous_scalar * 100.0
        );
    } else {
        println!(
            "volume   : {applied} (abaixo do teto de {:.0}%)",
            ceiling * 100.0
        );
    }
}

/// O que a aquisição fez com o volume. No compartilhado sem `--volume`, nada foi escrito: o
/// volume é o do sistema.
fn report_volume(engine: &Engine, options: &Options) {
    let Some(outcome) = engine.volume_outcome() else {
        return;
    };
    let explicit_request = options.volume.is_some();
    if options.mode == OutputMode::Shared && !explicit_request {
        if outcome.scalar < 0.0 {
            println!("volume   : device sem controle de volume");
        } else {
            println!(
                "volume   : {} (o do sistema; sem teto no compartilhado)",
                describe_volume_outcome(&outcome)
            );
        }
    } else {
        print_volume_outcome(&outcome, explicit_request, options.ceiling);
    }
    if let Some(notice) = ceiling_notice(options.mode, options.ceiling_given) {
        println!("{notice}");
    }
}

fn print_usage() {
    eprint!(
        "uso: hog-audio [--info] [--shared] [--volume V] [--max-volume V] [--tuning CURVA]\n\
         \x20              [--dump ARQUIVO] [--start-at N] <arquivo>\n\n\
         \x20 Reproduz o arquivo tomando o DAC em modo exclusivo, travado no sample\n\
         \x20 rate e no bit depth do próprio arquivo. Ctrl+C interrompe.\n\n\
         \x20 --info          mostra o que seria negociado, sem tocar no device\n\
         \x20 --shared        toca sem tomar o device: os outros apps tocam junto, no\n\
         \x20                 rate da faixa\n\
         \x20 --volume V      volume da reprodução: 35, 35% ou -18dB\n\
         \x20 --max-volume V  teto aplicado quando --volume é omitido (padrão 50%)\n\
         \x20 --tuning CURVA  aplica a curva de afinação às amostras\n\
         \x20 --dump ARQUIVO  grava em disco os bytes que o player entregaria ao\n\
         \x20                 macOS, sem tocar\n\
         \x20 --pause-at N    no modo dump, para de ler por 400 ms depois de N frames;\n\
         \x20                 não chama a pausa do player\n\
         \x20 --start-at N    começa no frame N do arquivo, contado no rate dele\n\n\
         \x20 O veredito diz se o som sai intacto e, se não, por quê. Ele aparece depois\n\
         \x20 de o device ser tomado e conferido e, tocando, de novo quando muda.\n\n\
         \x20 O volume é ajustado depois de tomar o device e antes de sair som, e é\n\
         \x20 devolvido ao valor anterior ao terminar. No compartilhado, o volume é o\n\
         \x20 do sistema: só --volume o muda, e nada é devolvido.\n"
    );
}

struct Options {
    path: String,
    info_only: bool,
    volume: Option<VolumeRequest>,
    ceiling: f64,
    dump: Option<String>,
    pause_at: Option<u64>,
    tuning: Option<Curve>,
    start_at: Option<u64>,
    mode: OutputMode,
    ceiling_given: bool,
}

impl Options {
    fn new() -> Self {
        Self {
            path: String::new(),
            info_only: false,
            volume: None,
            ceiling: DEFAULT_CEILING,
            dump: None,
            pause_at: None,
            tuning: None,
            start_at: None,
            mode: OutputMode::Exclusive,
            ceiling_given: false,
        }
    }
}

/// Por que a linha de comando não chega a abrir a faixa.
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    /// Pediram a ajuda, ou não deu para entender o que foi pedido.
    Usage,
    Invalid(String),
}

impl Refusal {
    /// Diz o motivo no terminal e devolve o código de saída.
    fn report(&self) -> i32 {
        match self {
            Self::Usage => print_usage(),
            Self::Invalid(reason) => eprintln!("erro: {reason}"),
        }
        2
    }
}

/// As opções vêm em qualquer ordem, e o que não é opção é a faixa, uma só.
fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Options, Refusal> {
    let mut args = args.into_iter();
    let mut options = Options::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--info" => options.info_only = true,
            "--shared" => options.mode = OutputMode::Shared,
            "-h" | "--help" => return Err(Refusal::Usage),
            "--dump" => {
                options.dump = Some(value_of(&mut args, &arg, "um caminho de arquivo")?);
            }
            "--tuning" => {
                let path = value_of(&mut args, &arg, "o caminho de uma curva")?;
                options.tuning = Some(read_curve(&path)?);
            }
            "--pause-at" => options.pause_at = Some(frames_of(&mut args, &arg)?),
            "--start-at" => options.start_at = Some(frames_of(&mut args, &arg)?),
            "--volume" => options.volume = Some(volume_of(&mut args, &arg)?),
            "--max-volume" => {
                options.ceiling = ceiling_of(&volume_of(&mut args, &arg)?)?;
                options.ceiling_given = true;
            }
            _ if options.path.is_empty() => options.path = arg,
            _ => return Err(Refusal::Usage),
        }
    }
    if options.path.is_empty() {
        return Err(Refusal::Usage);
    }
    Ok(options)
}

/// O argumento que vem depois da opção; `what` é o que ela pede.
fn value_of(
    args: &mut impl Iterator<Item = String>,
    option: &str,
    what: &str,
) -> Result<String, Refusal> {
    args.next()
        .ok_or_else(|| Refusal::Invalid(format!("{option} exige {what}")))
}

fn frames_of(args: &mut impl Iterator<Item = String>, option: &str) -> Result<u64, Refusal> {
    let value = value_of(args, option, "um número de frames")?;
    value
        .parse()
        .map_err(|_| Refusal::Invalid(format!("{option} espera um número inteiro de frames")))
}

fn volume_of(
    args: &mut impl Iterator<Item = String>,
    option: &str,
) -> Result<VolumeRequest, Refusal> {
    let volume = parse_volume(&value_of(args, option, "um valor")?);
    if volume.valid {
        Ok(volume)
    } else {
        Err(Refusal::Invalid(volume.reason))
    }
}

fn ceiling_of(volume: &VolumeRequest) -> Result<f64, Refusal> {
    match volume.unit {
        VolumeUnit::Percent => Ok(volume.value),
        VolumeUnit::Decibels => Err(Refusal::Invalid(
            "--max-volume aceita só porcentagem".to_string(),
        )),
    }
}

fn read_curve(path: &str) -> Result<Curve, Refusal> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| Refusal::Invalid(format!("não consegui ler {path}: {error}")))?;
    parse_curve(&text).map_err(|error| Refusal::Invalid(format!("{path}: {error}")))
}

/// A CLI inteira, dos argumentos ao código de saída.
pub fn run(args: impl IntoIterator<Item = String>) -> i32 {
    let options = match parse_args(args) {
        Ok(options) => options,
        Err(refusal) => return refusal.report(),
    };
    let engine = Engine::new();
    if let Err(error) = load(&engine, &options) {
        eprintln!("erro: {error}");
        return 1;
    }
    if options.info_only {
        print_report(&engine, &options);
        return 0;
    }
    if let Some(frame) = options.start_at
        && let Err(error) = engine.set_start_frame(frame)
    {
        eprintln!("erro: {error}");
        return 1;
    }
    match &options.dump {
        Some(path) => run_dump(&engine, path, &options),
        None => play(&engine, &options),
    }
}

/// Negocia a faixa com o que foi pedido, sem tomar o device.
fn load(engine: &Engine, options: &Options) -> Result<(), String> {
    engine.set_requested_volume(options.volume.clone(), options.ceiling);
    engine.set_tuning(options.tuning.clone());
    engine.set_output_mode(options.mode)?;
    engine.load(&options.path)?;
    Ok(())
}

/// Toca a faixa até o fim ou até o ouvinte interromper, e devolve o código de saída.
fn play(engine: &Engine, options: &Options) -> i32 {
    let Some(((), verdict)) = report_start(engine, options, engine.play()) else {
        return 1;
    };
    println!(
        "tocando  : {:.1} s — Ctrl+C interrompe",
        engine.status().total_seconds()
    );
    let lost_device = follow_playback(engine, verdict);

    // Antes do aviso: um Ctrl+C que chega com a música já acabada não a interrompeu.
    let interrupted = interrupted();
    let early_end = engine.early_end();
    let ending = Ending {
        early_end: early_end.as_deref(),
        lost_device,
        interrupted,
    };
    if let Some(problem) = ending.early_end {
        eprintln!("erro: {problem}");
    }
    let underruns = engine.status().underruns();
    if underruns > 0 {
        println!("aviso    : {underruns} falhas de alimentação do buffer");
    }

    if let Err(error) = engine.shutdown() {
        eprintln!(
            "aviso    : {error}\n\
             \x20          o device pode ter ficado com outra configuração; tocar\n\
             \x20          qualquer outro som ou abrir Configuração de Áudio e MIDI ajusta"
        );
        return 1;
    }

    if !ending.lost_device {
        match options.mode {
            OutputMode::Exclusive => println!("fim      : device restaurado"),
            // O rate só volta se o device ainda estiver no que o player pôs.
            OutputMode::Shared => println!("fim      : device solto"),
        }
    }
    exit_code(ending)
}

/// Acompanha a música até ela parar ou o ouvinte interromper, e diz o que mudar no caminho. Devolve se o
/// device se perdeu.
fn follow_playback(engine: &Engine, mut verdict: Option<Verdict>) -> bool {
    let mut lost_device = false;
    let mut output = engine.output_device_name();
    while !interrupted() && engine.state() == PlayerState::Playing {
        std::thread::sleep(std::time::Duration::from_millis(50));
        engine.poll_finished();
        if engine.status().device_suspect() {
            // Confirmada a perda, o engine já parou e soltou o device: o laço sai porque o estado
            // deixa de ser Playing.
            if let Some(problem) = engine.recover() {
                eprintln!("erro: {problem}");
                lost_device = true;
            }
            // Só o compartilhado segue a saída padrão.
            let now = engine.output_device_name();
            if now.is_some() && now != output {
                println!(
                    "saída    : seguiu para {}",
                    now.as_deref().unwrap_or_default()
                );
                output = now;
            }
        }
        // Depois do `recover`: a suspeita que não se confirmou não chega a mudar o que se diz.
        verdict = report_verdict(engine, verdict);
    }
    lost_device
}

/// Como a música parou.
#[derive(Clone, Copy, Debug, Default)]
struct Ending<'a> {
    /// O aviso da faixa que acabou antes da hora.
    early_end: Option<&'a str>,
    lost_device: bool,
    interrupted: bool,
}

/// Com que código a CLI sai depois de tocar. Faixa incompleta e device perdido são erro mesmo que o
/// ouvinte interrompa logo em seguida.
fn exit_code(ending: Ending<'_>) -> i32 {
    /// 128 mais o número do SIGINT, como o shell relata quem morre por Ctrl+C.
    const INTERRUPTED: i32 = 130;
    let Ending {
        early_end,
        lost_device,
        interrupted,
    } = ending;
    if early_end.is_some() || lost_device {
        1
    } else if interrupted {
        INTERRUPTED
    } else {
        0
    }
}

/// Consome o ring exatamente como o IOProc faria, mas grava em disco. O pipeline é o mesmo —
/// decodificador, ring buffer, alinhamento de frame — porque um atalho que apenas
/// decodificasse pularia justamente as partes onde estiveram os bugs mais caros.
fn run_dump(engine: &Engine, path: &str, options: &Options) -> i32 {
    // O dump adquire o device e aplica o volume de verdade, igual à reprodução: omitir o relato
    // esconderia algo que de fato aconteceu no hardware.
    let started = engine.start_offline();
    let Some(((mut reader, client), _)) = report_start(engine, options, started) else {
        return 1;
    };

    let mut file = match std::fs::File::create(path) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("erro: não consegui criar {path}: {error}");
            return 1;
        }
    };

    let frame = client.mBytesPerFrame;
    let frames_written = match copy_music(&mut reader, &mut file, frame, options.pause_at) {
        Ok(frames) => frames,
        Err(error) => {
            eprintln!("erro: falha ao gravar o dump: {error}");
            return 1;
        }
    };

    println!("dump     : {frames_written} frames em {path}");
    // Interrompido, o dump é parcial de qualquer jeito, e a produtora pode ter lido adiante dele.
    let early_end = reader.playback().early_end().filter(|_| !interrupted());
    if let Some(problem) = early_end {
        eprintln!("erro: {problem}");
    }

    if let Err(error) = engine.shutdown() {
        eprintln!("aviso    : {error}");
        return 1;
    }
    // O dump interrompido sai com 0: quem o pediu ficou com o que já estava gravado.
    exit_code(Ending {
        early_end,
        ..Ending::default()
    })
}

/// De onde o dump tira a música. É um trait para o teste escolher o que a produtora faz entre as duas perguntas.
trait MusicSource {
    fn producer_is_done(&self) -> bool;
    /// Leva os frames inteiros que houver; devolve quantos bytes.
    fn read(&mut self, block: &mut [u8]) -> usize;
}

impl MusicSource for PlaybackReader {
    fn producer_is_done(&self) -> bool {
        self.playback().producer_is_done()
    }

    fn read(&mut self, block: &mut [u8]) -> usize {
        PlaybackReader::read(self, block)
    }
}

/// Grava a música em `file` até ela acabar ou o ouvinte interromper; devolve quantos frames saíram.
fn copy_music(
    music: &mut impl MusicSource,
    file: &mut impl Write,
    bytes_per_frame: u32,
    pause_at: Option<u64>,
) -> std::io::Result<u64> {
    let mut block = vec![0u8; DUMP_BLOCK_FRAMES * bytes_per_frame as usize];
    let mut frames_written = 0;
    let mut pause_at = pause_at;
    loop {
        // Antes de ler o ring, como no `io_proc`: depois, o último bloco poderia se perder.
        let producer_done = music.producer_is_done();
        let got = music.read(&mut block);
        if got > 0 {
            file.write_all(&block[..got])?;
            frames_written += got as u64 / u64::from(bytes_per_frame);
            // Prova que a produtora enche o ring, bloqueia e continua do byte seguinte. A pausa do
            // player não passa por aqui: quem a prova são os testes no device simulado.
            if pause_at.is_some_and(|limit| frames_written >= limit) {
                pause_at = None;
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
            continue;
        }
        if producer_done || interrupted() {
            return Ok(frames_written);
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[cfg(test)]
mod tests {
    use audio_domain::bit_perfect::Alteration;

    use super::*;

    fn format_with(channels: u32, flags: u32) -> AudioStreamBasicDescription {
        AudioStreamBasicDescription {
            mSampleRate: 96_000.0,
            mFormatFlags: flags,
            mBitsPerChannel: 24,
            mChannelsPerFrame: channels,
            ..AudioStreamBasicDescription::default()
        }
    }

    /// Ela sai antes de o device ser conferido, e só fala da curva.
    #[test]
    fn a_linha_da_afinacao_nao_afirma_nada_sobre_a_saida() {
        assert_eq!(tuning_line(None), "afinação : desligada");
    }

    #[test]
    fn o_veredito_sai_na_partida_e_a_cada_mudanca() {
        let quiet = Some(Verdict::Altered {
            cause: Alteration::HeadphonesVolume,
        });
        let full = Some(Verdict::BitPerfect);

        assert_eq!(
            verdict_line(quiet, None).as_deref(),
            Some(
                "veredito : não é bit-perfect: abaixo de 100%, o macOS aplica o volume do fone nas amostras"
            )
        );
        assert_eq!(verdict_line(quiet, quiet), None);
        assert_eq!(
            verdict_line(full, quiet).as_deref(),
            Some("veredito : bit-perfect")
        );
        assert_eq!(verdict_line(None, full), None, "o device já foi solto");
    }

    #[test]
    fn o_formato_diz_os_canais_e_se_nao_e_misturavel() {
        assert_eq!(
            describe_format(&format_with(8, 0)),
            "96000 Hz / 24 bits inteiro / 8 canais"
        );
        assert_eq!(
            describe_format(&format_with(2, kAudioFormatFlagIsNonMixable)),
            "96000 Hz / 24 bits inteiro / 2 canais, não misturável"
        );
    }

    #[test]
    fn o_mono_avisa_em_que_canais_sai() {
        let negotiated_with = |channels, duplicate_mono_to_stereo| DeviceReport {
            nominal_rate: 96_000.0,
            supported_rates: Vec::new(),
            physical_formats: Vec::new(),
            volume: 0.5,
            negotiated: format_with(channels, 0),
            duplicate_mono_to_stereo,
        };
        assert_eq!(
            mono_notice(1, &negotiated_with(2, true)).as_deref(),
            Some("aviso    : arquivo mono, será duplicado nos dois canais")
        );
        assert_eq!(
            mono_notice(1, &negotiated_with(8, false)).as_deref(),
            Some("aviso    : arquivo mono num formato de 8 canais: sai só no primeiro")
        );
        assert_eq!(mono_notice(1, &negotiated_with(1, false)), None);
        assert_eq!(mono_notice(2, &negotiated_with(8, false)), None);
    }

    fn options_of(line: &str) -> Result<Options, Refusal> {
        parse_args(line.split_whitespace().map(str::to_string))
    }

    #[test]
    fn cada_opcao_chega_ao_que_ela_pede_em_qualquer_ordem() {
        for line in [
            "--info --shared --dump saida.raw --pause-at 7 --start-at 9 --volume 35% --max-volume 80 faixa.flac",
            "faixa.flac --max-volume 80 --volume 35% --start-at 9 --pause-at 7 --dump saida.raw --shared --info",
        ] {
            let options = options_of(line).expect("a linha é válida");
            assert_eq!(options.path, "faixa.flac");
            assert!(options.info_only);
            assert_eq!(options.mode, OutputMode::Shared);
            assert_eq!(options.dump.as_deref(), Some("saida.raw"));
            assert_eq!((options.pause_at, options.start_at), (Some(7), Some(9)));
            assert_eq!(
                options.volume.map(|volume| (volume.unit, volume.value)),
                Some((VolumeUnit::Percent, 0.35))
            );
            assert_eq!((options.ceiling, options.ceiling_given), (0.8, true));
        }
    }

    #[test]
    fn sem_opcao_nenhuma_e_o_exclusivo_com_o_teto_padrao() {
        let options = options_of("faixa.flac").expect("a linha é válida");
        assert_eq!(options.mode, OutputMode::Exclusive);
        assert_eq!(
            (options.ceiling, options.ceiling_given),
            (DEFAULT_CEILING, false)
        );
        assert!(!options.info_only);
        assert!(options.volume.is_none() && options.dump.is_none() && options.tuning.is_none());
        assert_eq!((options.pause_at, options.start_at), (None, None));
    }

    /// A produtora que grava o último bloco e acaba logo depois de o dump achar o ring vazio.
    #[derive(Default)]
    struct LateLastBlock {
        ring: Vec<u8>,
        done: bool,
    }

    impl LateLastBlock {
        const MUSIC: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
    }

    impl MusicSource for LateLastBlock {
        fn producer_is_done(&self) -> bool {
            self.done
        }

        fn read(&mut self, block: &mut [u8]) -> usize {
            let music = std::mem::take(&mut self.ring);
            if !self.done {
                self.ring = Self::MUSIC.to_vec();
                self.done = true;
            }
            block[..music.len()].copy_from_slice(&music);
            music.len()
        }
    }

    #[test]
    fn o_ultimo_bloco_gravado_com_o_ring_vazio_chega_ao_dump() {
        let mut dump = Vec::new();
        let frames = copy_music(&mut LateLastBlock::default(), &mut dump, 4, None);
        assert_eq!(frames.expect("gravar na memória não falha"), 2);
        assert_eq!(dump, LateLastBlock::MUSIC);
    }

    /// Quem chama a CLI num script só tem o código para saber se a música saiu inteira.
    #[test]
    fn o_codigo_de_saida_diz_se_a_musica_saiu_inteira() {
        let short = Some("veio curta");
        for (early_end, lost_device, interrupted, code) in [
            (None, false, false, 0),
            (None, false, true, 130),
            (short, false, false, 1),
            (short, false, true, 1),
            (None, true, false, 1),
            (None, true, true, 1),
            (short, true, true, 1),
        ] {
            let ending = Ending {
                early_end,
                lost_device,
                interrupted,
            };
            assert_eq!(exit_code(ending), code, "{ending:?}");
        }
    }

    #[test]
    fn o_teto_so_e_aviso_no_compartilhado_quando_foi_pedido() {
        assert_eq!(ceiling_notice(OutputMode::Exclusive, true), None);
        assert_eq!(ceiling_notice(OutputMode::Shared, false), None);
        assert!(
            ceiling_notice(OutputMode::Shared, true)
                .is_some_and(|aviso| aviso.contains("--max-volume"))
        );
    }
}
