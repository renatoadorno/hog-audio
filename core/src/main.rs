#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "é a CLI: o terminal é a interface dela"
)]

use std::io::Write;
use std::sync::atomic::{AtomicI32, Ordering};

use coreaudio_sys::{
    AudioStreamBasicDescription, kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved,
};

use hog_audio::engine::{DEFAULT_CEILING, DeviceReport, Engine, LoadedTrack, VolumeOutcome};
use hog_audio::output_mode::OutputMode;
use hog_audio::ring::aligned_read_size;
use hog_audio::transitions::PlayerState;
use hog_audio::tuning::curve::{Curve, parse as parse_curve};
use hog_audio::volume::{VolumeRequest, VolumeUnit, parse_volume};

const DUMP_BLOCK_FRAMES: usize = 512;

// Declarado à mão em vez de trazer a crate libc: o projeto mantém `coreaudio-sys` como
// dependência única, e o que se precisa daqui é uma função só.
unsafe extern "C" {
    fn signal(sig: i32, handler: usize) -> usize;
}

const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGQUIT: i32 = 3;
const SIGTERM: i32 = 15;

static INTERRUPTED: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_interrupt(_sig: i32) {
    INTERRUPTED.store(1, Ordering::Relaxed); // a limpeza é do main
}

fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed) != 0
}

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
    format!(
        "{} Hz / {} bits {} / {} canais{}",
        f.mSampleRate as i64, f.mBitsPerChannel, kind, f.mChannelsPerFrame, layout
    )
}

/// A ferramenta de diagnóstico do projeto: mostra o que o device oferece e o que foi
/// negociado, mesmo fora de `--info` — é como se responde "por que este arquivo não toca" e
/// "ele escolheu o formato físico certo". Fica fora de `print_track_report` de propósito:
/// não é parte do que a interface gráfica vai consumir, só da CLI.
/// Sem esta linha não há como saber, olhando a saída, se o que tocou passou pelo filtro ou
/// foi entregue byte a byte — e essa é a diferença que o projeto inteiro existe para tornar
/// explícita.
fn print_tuning_report(curve: Option<&Curve>, lossy: bool, mode: OutputMode) {
    println!("{}", tuning_line(curve, lossy, mode));
}

/// A faixa com perda nunca é chamada de bit-perfect, mesmo com o PCM do decodificador intacto
/// (ADR 0004), e o modo compartilhado também não (ADR 0005).
fn tuning_line(curve: Option<&Curve>, lossy: bool, mode: OutputMode) -> String {
    match curve {
        None if mode == OutputMode::Shared => {
            "afinação : desligada — saída idêntica ao decodificador (modo compartilhado)"
                .to_string()
        }
        None if lossy => {
            "afinação : desligada — saída idêntica ao decodificador (arquivo com perda)".to_string()
        }
        None => "afinação : desligada — saída bit-perfect".to_string(),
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

/// No compartilhado o volume é o do sistema, e o teto não existe: quem pediu um precisa saber.
fn ceiling_notice(mode: OutputMode, ceiling_given: bool) -> Option<String> {
    (mode == OutputMode::Shared && ceiling_given)
        .then(|| "aviso    : --max-volume não tem efeito no compartilhado".to_string())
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
    println!("negociado: {}", report.negotiated);
    if report.duplicate_mono_to_stereo {
        println!("aviso    : arquivo mono, será duplicado nos dois canais");
    }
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

fn usage() -> i32 {
    eprint!(
        "uso: hog-audio [--info] [--shared] [--volume V] [--max-volume V] [--tuning CURVA]\n\
         \x20              [--dump ARQUIVO] [--start-at N] <arquivo>\n\n\
         \x20 Reproduz o arquivo tomando o DAC em modo exclusivo, travado no sample\n\
         \x20 rate e no bit depth do próprio arquivo. Ctrl+C interrompe.\n\n\
         \x20 --info          mostra o que seria negociado, sem tocar no device\n\
         \x20 --shared        toca sem tomar o device: os outros apps tocam junto, no\n\
         \x20                 rate da faixa, e a saída nunca é bit-perfect\n\
         \x20 --volume V      volume da reprodução: 35, 35% ou -18dB\n\
         \x20 --max-volume V  teto aplicado quando --volume é omitido (padrão 50%)\n\
         \x20 --tuning CURVA  aplica a curva de afinação; sem isto a saída é bit-perfect\n\
         \x20 --dump ARQUIVO  grava em disco os bytes que iriam ao DAC, sem tocar\n\
         \x20 --pause-at N    no modo dump, simula uma pausa depois de N frames\n\
         \x20 --start-at N    começa no frame N do arquivo, contado no rate dele\n\n\
         \x20 O volume é ajustado depois de tomar o device e antes de sair som, e é\n\
         \x20 devolvido ao valor anterior ao terminar. No compartilhado, o volume é o\n\
         \x20 do sistema: só --volume o muda, e nada é devolvido.\n"
    );
    2
}

struct Options {
    path: String,
    info_only: bool,
    volume: Option<VolumeRequest>,
    ceiling: f64,
    dump: Option<String>,
    pause_at: Option<usize>,
    tuning: Option<Curve>,
    start_at: Option<u64>,
    mode: OutputMode,
    ceiling_given: bool,
}

#[expect(
    clippy::too_many_lines,
    reason = "é um braço por opção da linha de comando"
)]
fn parse_args() -> Result<Options, i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut options = Options {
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
    };

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].clone();
        match arg.as_str() {
            "--info" => options.info_only = true,
            "--shared" => options.mode = OutputMode::Shared,
            "-h" | "--help" => return Err(usage()),
            "--dump" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    eprintln!("erro: --dump exige um caminho de arquivo");
                    return Err(2);
                };
                options.dump = Some(value.clone());
            }
            "--tuning" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    eprintln!("erro: --tuning exige o caminho de uma curva");
                    return Err(2);
                };
                let text = match std::fs::read_to_string(value) {
                    Ok(text) => text,
                    Err(error) => {
                        eprintln!("erro: não consegui ler {value}: {error}");
                        return Err(2);
                    }
                };
                match parse_curve(&text) {
                    Ok(curve) => options.tuning = Some(curve),
                    Err(error) => {
                        eprintln!("erro: {value}: {error}");
                        return Err(2);
                    }
                }
            }
            "--pause-at" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    eprintln!("erro: --pause-at exige um número de frames");
                    return Err(2);
                };
                match value.parse::<usize>() {
                    Ok(frames) => options.pause_at = Some(frames),
                    Err(_) => {
                        eprintln!("erro: --pause-at espera um número inteiro de frames");
                        return Err(2);
                    }
                }
            }
            "--start-at" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    eprintln!("erro: --start-at exige um número de frames");
                    return Err(2);
                };
                match value.parse::<u64>() {
                    Ok(frames) => options.start_at = Some(frames),
                    Err(_) => {
                        eprintln!("erro: --start-at espera um número inteiro de frames");
                        return Err(2);
                    }
                }
            }
            "--volume" | "--max-volume" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    eprintln!("erro: {arg} exige um valor");
                    return Err(2);
                };
                let parsed = parse_volume(value);
                if !parsed.valid {
                    eprintln!("erro: {}", parsed.reason);
                    return Err(2);
                }
                if arg == "--volume" {
                    options.volume = Some(parsed);
                } else if parsed.unit != VolumeUnit::Percent {
                    eprintln!("erro: --max-volume aceita só porcentagem");
                    return Err(2);
                } else {
                    options.ceiling = parsed.value;
                    options.ceiling_given = true;
                }
            }
            _ if options.path.is_empty() => options.path = arg,
            _ => return Err(usage()),
        }
        i += 1;
    }

    if options.path.is_empty() {
        return Err(usage());
    }
    Ok(options)
}

fn main() {
    std::process::exit(run());
}

#[expect(
    clippy::too_many_lines,
    reason = "é a CLI inteira em ordem, do argumento ao código de saída"
)]
#[expect(
    clippy::cast_precision_loss,
    reason = "o frame fica muito abaixo de 2^53, até onde o `f64` é exato"
)]
fn run() -> i32 {
    for sig in [SIGINT, SIGTERM, SIGHUP, SIGQUIT] {
        // SAFETY: `on_interrupt` tem a assinatura que o `signal` espera, existe o programa inteiro e
        // só escreve num atômico, o que um tratador de sinal pode fazer.
        unsafe { signal(sig, on_interrupt as *const () as usize) };
    }

    let options = match parse_args() {
        Ok(options) => options,
        Err(code) => return code,
    };

    let engine = Engine::new();
    engine.set_requested_volume(options.volume.clone(), options.ceiling);
    engine.set_tuning(options.tuning.clone());
    if let Err(error) = engine.set_output_mode(options.mode) {
        eprintln!("erro: {error}");
        return 1;
    }

    let track = match engine.load(&options.path) {
        Ok(track) => track,
        Err(error) => {
            eprintln!("erro: {error}");
            return 1;
        }
    };

    print_track_report(&options.path, &track);
    if options.mode == OutputMode::Shared {
        println!("modo     : compartilhado — os outros apps tocam junto; nunca bit-perfect");
    }
    if let Some(report) = engine.device_report() {
        print_device_report(&report);
    }
    print_tuning_report(
        engine.tuning().as_ref(),
        track.bit_depth.is_none(),
        options.mode,
    );
    if options.info_only {
        return 0;
    }

    if let Some(frame) = options.start_at {
        if let Err(error) = engine.set_start_frame(frame) {
            eprintln!("erro: {error}");
            return 1;
        }
        println!(
            "início   : frame {frame} ({:.3} s)",
            frame as f64 / track.sample_rate
        );
    }

    if let Some(path) = options.dump.as_ref() {
        return run_dump(&engine, path, &options);
    }

    if let Err(error) = engine.play() {
        eprintln!("erro: {error}");
        return 1;
    }
    report_volume(&engine, &options);
    println!(
        "tocando  : {:.1} s — Ctrl+C interrompe",
        track.total_seconds
    );

    let mut lost_device = false;
    let mut output = engine.output_device_name();
    while !interrupted() && engine.state() == PlayerState::Playing {
        std::thread::sleep(std::time::Duration::from_millis(50));
        engine.poll_finished();
        if !engine.status().device_suspect() {
            continue;
        }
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
    let (playback, client) = match engine.start_offline() {
        Ok(pair) => pair,
        Err(error) => {
            eprintln!("erro: {error}");
            return 1;
        }
    };
    // O dump adquire o device e aplica o volume de verdade, igual à reprodução: omitir esta
    // linha esconderia algo que de fato aconteceu no hardware.
    report_volume(engine, options);

    let mut file = match std::fs::File::create(path) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("erro: não consegui criar {path}: {error}");
            return 1;
        }
    };

    let block_bytes = DUMP_BLOCK_FRAMES * client.mBytesPerFrame as usize;
    let mut block = vec![0u8; block_bytes];
    let mut frames_written: u64 = 0;
    let mut already_paused = false;

    loop {
        // Antes de ler o ring, como no `io_proc`: depois, o último bloco poderia se perder.
        let producer_done = playback.producer_done.load(Ordering::Acquire);
        let take = aligned_read_size(
            block_bytes,
            playback.ring.available_to_read(),
            playback.bytes_per_frame,
        );
        let got = playback.ring.read(&mut block[..take]);
        if got > 0 {
            if let Err(error) = file.write_all(&block[..got]) {
                eprintln!("erro: falha ao gravar o dump: {error}");
                return 1;
            }
            frames_written += got as u64 / u64::from(client.mBytesPerFrame);
            // Reproduz o que o pause de verdade faz: o consumidor simplesmente deixa de ser
            // chamado por um tempo. O ring buffer não é tocado, a produtora enche e bloqueia, e
            // ao voltar a leitura continua no byte seguinte. Se algum dia a pausa passar a
            // descartar ou reiniciar o buffer, a saída deixa de bater e este teste reprova.
            if let Some(limit) = options.pause_at
                && !already_paused
                && frames_written >= limit as u64
            {
                already_paused = true;
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
            continue;
        }
        if producer_done || interrupted() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }

    println!("dump     : {frames_written} frames em {path}");
    // Interrompido, o dump é parcial de qualquer jeito, e a produtora pode ter lido adiante dele.
    let early_end = playback.early_end.get().filter(|_| !interrupted());
    if let Some(problem) = early_end {
        eprintln!("erro: {problem}");
    }

    if let Err(error) = engine.shutdown() {
        eprintln!("aviso    : {error}");
        return 1;
    }
    // O dump interrompido sai com 0: quem o pediu ficou com o que já estava gravado.
    exit_code(Ending {
        early_end: early_end.map(String::as_str),
        ..Ending::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sem_afinacao_o_arquivo_sem_perda_sai_bit_perfect() {
        assert_eq!(
            tuning_line(None, false, OutputMode::Exclusive),
            "afinação : desligada — saída bit-perfect"
        );
    }

    // ADR 0004: a faixa com perda nunca é chamada de bit-perfect, mesmo com o PCM do
    // decodificador intacto.
    #[test]
    fn sem_afinacao_a_faixa_com_perda_nao_se_diz_bit_perfect() {
        assert_eq!(
            tuning_line(None, true, OutputMode::Exclusive),
            "afinação : desligada — saída idêntica ao decodificador (arquivo com perda)"
        );
    }

    // ADR 0005: o compartilhado nunca se declara bit-perfect, porque outro som pode
    // entrar a qualquer momento.
    #[test]
    fn no_compartilhado_nenhuma_faixa_se_diz_bit_perfect() {
        for lossy in [false, true] {
            let linha = tuning_line(None, lossy, OutputMode::Shared);
            assert!(!linha.contains("bit-perfect"), "{linha}");
            assert!(linha.contains("compartilhado"), "{linha}");
        }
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
