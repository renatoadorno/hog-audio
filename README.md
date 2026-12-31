<p align="center">
  <img src="assets/brand/hog-icon-dark.svg" width="128" alt="">
</p>

<h1 align="center">Hog Audio</h1>

<p align="center">
  A hi-res music player, exclusively for macOS.<br>
  It hands your FLAC and ALAC files to macOS exactly as they are stored, at their original resolution,
  with the DAC dedicated to your music alone, and only says "bit-perfect" when nothing it can see alters
  the music.
</p>

<p align="center">
  <strong>v0.1.0</strong> · macOS 14 or later · Apple Silicon · MIT license
</p>

<p align="center">
  <strong>English</strong> · <a href="README.pt-BR.md">Português</a>
</p>

<p align="center">
  <img src="docs/images/player.png" width="860"
       alt="The Hog Audio window with the album Sugar, by Robin Schulz, in 24-bit / 96 kHz FLAC: the cover and transport controls on the left, the 15-track queue on the right">
</p>

> The app's interface and the command-line output are in Brazilian Portuguese.

## Why Hog Audio

- **Free and open source.** MIT-licensed, with no account, no subscription and no telemetry.
- **Bit-perfect you can verify, not just a promise.** The proofs in this repository compare the
  player's output with ffmpeg's, sample by sample, and every change to the audio path has to pass
  them ([How bit-perfect is proven](#how-bit-perfect-is-proven)).
- **Honest on screen.** When something alters the music after the player, such as the headphone volume,
  the screen says what ([When it is bit-perfect](#when-it-is-bit-perfect)).
- **Native and lightweight.** A Rust core and a SwiftUI interface, using only macOS's own Core
  Audio: no web technology, no drivers and no kernel extensions.

## What it does

- **Plays in exclusive mode, by default.** Takes over the output device in hog mode
  (`kAudioDevicePropertyHogMode`): while it plays, no other app can use the converter.
- **Or in shared mode, when you want it.** Other apps play along, and the player hands macOS the same
  bytes as in exclusive mode, except for 32-bit integer files, without ever claiming to be bit-perfect
  ([Shared mode](#shared-mode)).
- **Locks the DAC to the file's sample rate.** The converter physically switches to the track's
  frequency, except on the Mac's speakers, which only run at 48 kHz. If the device does not support that
  rate, the player refuses to play instead of silently resampling.
- **No other sound gets mixed in.** In exclusive mode, the player feeds an `AudioDeviceIOProc` directly
  with the bytes the decoder produced, and no other app plays along.
- **Never applies volume to the music.** The player asks the device for the volume, the same one as the
  system volume, and hands over the samples whole. On the Mac's headphone output, macOS itself multiplies
  them by the volume afterwards: that is why, there, only 100% is bit-perfect. A safety ceiling protects
  your ears and whatever is connected to the output, be it headphones, speakers or an external DAC.
- **Plays AAC and MP3 without adding loss.** The player hands macOS, untouched, the float32 that comes out
  of Apple's decoder; the file's only loss is the one from compression
  ([ADR 0004](docs/adr/0004-arquivo-com-perda-sem-perda-do-app.md), in Portuguese).
- **Keeps a queue.** Each track shows its cover, title, artist, album, duration and a quality
  badge ("24/96", "16/44.1", "AAC 256"). When a track ends, the next one starts.
- **Says when a track ends early.** If the file is damaged and the sound stops before it should, the
  screen warns you, the track is marked in the queue and the next one starts
  ([ADR 0007](docs/adr/0007-faixa-que-acaba-antes-da-hora-e-ultimo-trecho.md), in Portuguese).
- **Gives the device back as it found it.** In exclusive mode, when it finishes, it restores the
  sample rate, format and volume and releases exclusive mode, even when interrupted with Ctrl+C.
  In shared mode, it restores the sample rate.

## When it is bit-perfect

While it plays, the technical line says what the player delivers and whether anything alters the music
after it ("hog ativo" means hog mode is on, and "compartilhado" means shared mode):

- **"96 kHz · 24 bit · flac · hog ativo · bit-perfect":** nothing the player can see alters the samples. It
  takes a lossless track, exclusive mode, at most 2 channels and full volume. On the Mac's headphone
  output, full volume is 100%; on an external DAC, it is 100% without gain, or having no volume control.
- **"… · volume < 100%", "… · com perda" (lossy), "… · caixas do Mac" (Mac speakers):** it is not
  bit-perfect, and the line says why. Neither are Bluetooth, AirPlay, tuning, shared mode, a playback that
  stuttered and a track that ended early.
- **"… · volume do DAC < 100%" (DAC volume), "… · 100% não é 0 dB" (100% is not 0 dB), "… · saída
  desconhecida" (unknown output):** the player cannot tell. On an external DAC, for example, it does not
  know where the volume is applied.

With the pointer over the padlock, the screen explains the reason in a sentence. It changes at once when
you move the volume.

**100% on headphones is loud.** With headphones plugged straight into the Mac, it can hurt your ears: it
only makes sense with an external amplifier controlling the sound.

**The limit:** not even at 100% can everything macOS does after receiving the samples be proven, because
part of that path is not public. The whole rule is in
[ADR 0008](docs/adr/0008-veredito-do-core-e-conferencia-do-device.md) (in Portuguese).

## Why "hog"

Hog Audio plays through macOS's own audio system, Core Audio, with no third-party driver or
library. Sound goes out through the Mac's converter, which drives the headphone jack and the
speakers, or through any external DAC that macOS recognizes. It is tested on the built-in output of
a MacBook Air M1 and of a MacBook Pro M4 Pro; external DACs, only on a simulated device.

And it plays exclusively. The name comes from *hog mode* (`kAudioDevicePropertyHogMode`), Core
Audio's exclusive mode: to hog something is to keep it all to yourself. That is what the player
does with the DAC while it plays, so no other app can interfere with the sound that reaches it.

## Formats

- **Lossless, at any sample rate the device accepts:**
  - FLAC, ALAC, WAV, AIFF and CAF up to 24 bits;
  - 32-bit float WAV, AIFF and CAF, when the device accepts float32, as the Mac's built-in outputs
    do.
- **Lossy, with only the compression loss:** AAC-LC and MP3, when the device accepts float32 at
  the file's sample rate, as the Mac's built-in outputs do.
- **Refused, with the reason shown on screen:**
  - a sample rate the device does not support, such as a 192 kHz FLAC or a 22.05 kHz MP3 on the
    Mac's headphone output;
  - HE-AAC, Opus, µ-law, A-law and other lossy codecs;
  - 32-bit integer files when macOS only hands the device float32, because float32 holds 24 bits: always
    on the Mac's outputs; on 32-bit DACs that only have mixable formats, only in exclusive mode, and in
    shared mode the track plays rounded;
  - 32-bit float files on an integer device, which would round them;
  - 64-bit float files, on any device;
  - files with more channels than the device's formats carry.

## Install

There is no prebuilt download: the app is built from source.

Requirements:
- macOS 14 or later, on Apple Silicon;
- [mise](https://mise.jdx.dev) (`brew install mise`), which runs the project's commands and
  installs the pinned Rust, 1.100.0, and the test and lint tools;
- Xcode with Swift 6.2 or later, tested with 6.4.4 (the Command Line Tools alone cannot build the
  app);
- ffmpeg, only for the tests and the proofs (`brew install ffmpeg`).

In the repository folder:

```
mise run install-app
```

This builds the app, installs it in `/Applications` (closing a running copy first) and opens it.
`INSTALL_DIR="$HOME/Applications" mise run install-app` installs it for the current user only,
and `OPEN_APP=0` skips opening it at the end. The install is refused while there are uncommitted
changes, so the installed app always comes from a commit.

The app is not sandboxed, on purpose: hog mode does not work inside the sandbox. That rules out
the App Store, which is not a goal of this project.

## Usage

- **Adding music:** ⌘O (files or folders, including subfolders), dragging from the Finder onto the
  window, or "Open With → HogAudio" in the Finder.
- **Opening with a double click:** in the Finder, use "Get Info" on a file → "Open with" →
  HogAudio → "Change All…", once for each file type.
- **Queue:** music is added to the end of the queue. If the queue was empty, the first track is
  loaded and ready to play. Delete removes the selected track, and "Limpar" (Clear) empties the
  queue.

In exclusive mode, while the player holds the device, **other apps cannot play through it**, even
when the music is paused. If there is another output, macOS sends their sound there: on a MacBook
with headphones plugged in, for example, other apps play through the speakers. Pausing keeps the
device reserved, so playback resumes instantly without another app taking it. Quitting the app
puts everything back. To play along with other apps, use shared mode.

## Shared mode

The padlock button, next to the technical line, switches between the two modes, and the app
remembers the choice between sessions. Exclusive is the default. In shared mode, the player plays
without taking the device, and macOS mixes its sound with the other apps'
([ADR 0005](docs/adr/0005-modo-compartilhado-ao-lado-do-exclusivo.md), in Portuguese).

- **The same bytes as exclusive mode, up to the callback, except for 32-bit integers.** The decoder, the
  ring buffer and the IOProc are the same, and `mise run verify-shared` proves the dumps of both modes are
  identical. A 32-bit integer file goes out as float32, which holds 24. That the macOS mixer changes
  nothing after the callback is an assumption.
- **Never bit-perfect on screen.** Another sound may come in at any moment.
- **The file's sample rate.** The player switches the device to the track's rate, without
  touching the physical format, and refuses a rate the device does not support. When it finishes,
  it restores the previous rate, unless someone changed it since.
- **The system volume,** with no safety ceiling and no restore at the end, like any other app.
- **Another app changed the rate:** the player pauses and warns. Play goes back to the track's
  rate, from the same position.
- **It follows the default output.** Plugging in headphones or picking another output in the macOS
  menu takes the sound along, from the same position. Unplugging the headphones pauses, without
  playing through the speakers.
- **Switching modes takes effect at once.** While playing, the music continues from the same
  position at the same volume. While paused, switching to shared releases the device right away;
  switching to exclusive waits for the next Play.

## Command line

The same core also runs in the terminal, without a window:

```
mise run build
./core/target/release/hog-audio musicas/faixa.flac
./core/target/release/hog-audio --info musicas/faixa.flac
```

`--info` shows what would be negotiated, without taking the device:

```
$ ./core/target/release/hog-audio --info core/testdata/t96_24.flac
arquivo  : core/testdata/t96_24.flac
fonte    : flac 96000 Hz / 24 bits / 2 canais / 6.0 s
device   : Fones de Ouvido Externos
rate atual: 44100 Hz
rates    : 44100, 48000, 88200, 96000
formatos : 4 físicos disponíveis
           96000 Hz / 32 bits float / 2 canais
           88200 Hz / 32 bits float / 2 canais
           48000 Hz / 32 bits float / 2 canais
           44100 Hz / 32 bits float / 2 canais
volume   : 30%
negociado: 96000 Hz / 32 bits float / 2 canais
afinação : desligada
```

It does not say whether the sound would be bit-perfect, because that is only known once the device is
taken and checked. When playing, the answer comes on a line of its own, and again whenever it changes; with
`--dump`, it comes once, at the start. This one says it is not bit-perfect, because below 100% macOS
applies the headphone volume to the samples:

```
veredito : não é bit-perfect: abaixo de 100%, o macOS aplica o volume do fone nas amostras
```

Other options:
- `--volume 35` or `--volume -18dB`: the playback volume, as a percentage or as an exact
  attenuation;
- `--max-volume 60`: changes the safety ceiling, which defaults to 50%;
- `--shared`: plays in shared mode, where `--max-volume` has no effect;
- `--start-at 100000`: starts the track at a frame, counted at the file's sample rate;
- `--tuning curve.txt`: turns on tuning, which is experimental (see below);
- `--dump file.raw`: writes the bytes the player would hand to macOS to a file, without playing.

## Volume and safety

Full volume can hurt your ears and damage whatever is connected to the output, be it headphones,
speakers or an amplifier; the Mac's headphone output, for example, delivers enough voltage to do
so. That is why the volume is set **after the player takes the device and before any sound comes
out**, and restored to its previous value at the end. Without `--volume`, it is only changed when
it is above the ceiling. This applies to exclusive mode; in shared mode, the volume is the
system's.

The decibels are those of the device's volume control, not of a formula: asking for `-30dB` gives exactly
−30.0 dB on it. The value shown is always read back from the device, because the conversion the HAL
reports does not match the curve it actually applies.

The code works around two Core Audio pitfalls:
- **The first volume change after a format reconfiguration is silently dropped.** The HAL returns
  `noErr`, and the next read returns the requested value, served from a cache. The player checks
  again with a delayed read; if an explicitly requested volume cannot be confirmed, it aborts
  playback instead of playing at the wrong volume.
- **While the device is held, macOS points the "default output" to another device.** Anything
  that reads the default output during playback, including `system_profiler`, sees the volume of
  the wrong device. That is why the player never relies on the default output while it holds a
  device.

## Tuning (`--tuning`), experimental

> Available only from the command line. Bringing it to the app is tracked in
> [#3](https://github.com/renatoadorno/hog-audio/issues/3).

A second playback mode that applies a frequency-response curve of your choice. **With tuning on,
the output is no longer bit-perfect**, because applying a filter means changing every sample. Hog
mode and the locked sample rate still apply.

The curve is a text file with one frequency and one gain per line. A CSV exported from a
measurement works as is, and `#` starts a comment:

```
# frequency (Hz)   gain (dB)
20      12.5
1000    -0.6
3200    10.0
20000  -10.6
```

- The filter is a 4096-tap minimum-phase FIR, designed from the curve's real cepstrum. The
  resulting response stays within 0.02 dB of the requested one across the whole audible band.
- The preamp is not optional: the whole curve is lowered until its peak touches 0 dBFS, because
  positive gain in the digital domain clips.
- On an integer-format device, the conversion back from float uses TPDF dither.
- Without a curve, the music does not go through a single line of the tuning code
  ([ADR 0003](docs/adr/0003-modo-afinado-ao-lado-do-bit-perfect.md), in Portuguese).

## How bit-perfect is proven

This is what sets the project apart from an ordinary player: any change to the audio path has to
keep passing these proofs.

```
mise run verify core/testdata/t96_24.flac --bits 24
mise run verify core/testdata/t96_24_ruido.flac --bits 24
mise run verify-pause core/testdata/t96_24.flac
mise run verify-volume core/testdata/t96_24.flac
mise run verify-lossy core/testdata/t44_aac.m4a
mise run verify-seek core/testdata/t96_24.flac --bits 24
mise run verify-shared core/testdata/t96_24.flac
```

- **`verify`:** compares, sample by sample, the bytes the player would hand to macOS with the
  PCM that ffmpeg extracts from the same file. ffmpeg is the oracle, an independent
  implementation. It applies to stereo files at a rate the device supports. `t96_24_ruido.flac` is
  noise over the whole 24-bit range; the proof is silent, but playing it is playing full-scale noise.
- **`verify-pause`:** the stream in which reading from the ring buffer stops for 400 ms comes out
  identical to the uninterrupted one; no byte is lost or repeated. The pause command itself is proven
  in `mise run check`.
- **`verify-volume`:** the recorded samples are identical with the volume at 20% and at 90%: the player
  applies no volume to them. What macOS does afterwards is outside this proof.
- **`verify-lossy`:** for AAC and MP3, the player's output matches, byte for byte, the same file
  decoded by `afconvert`, which uses the same Apple decoder. It proves the app adds nothing after
  the decoder. For the same AAC, that decoder yields one of two results; the whole dump has to be
  one of them. It applies to stereo files.
- **`verify-seek`:** the dump that starts at a frame (`--start-at`) is identical to the whole
  reference cut at the same frame, with ffmpeg for FLAC and with `afconvert` for AAC and MP3
  (without `--bits`).
- **`verify-shared`:** the dump in shared mode is identical to the one in exclusive mode.

Their limit: all of them run in `--dump` mode, which goes through the decoder, the ring buffer and
frame alignment, but does not run the real-time callback. `mise run check` covers it, without taking
the audio device:
- **`core/crates/audio-hal/src/playback.rs`** calls `io_proc` directly, with a synthetic
  `AudioBufferList`.
- **`core/crates/audio-simulated-device/`** plays whole tracks on a simulated device and checks every
  byte that leaves the callback, with pause, volume, mode switches and track changes along the way.

None of them reaches what macOS does with the samples after the callback. That is why the screen does not
promise bit-perfect because of them, but by the rule in [When it is bit-perfect](#when-it-is-bit-perfect).

The test audio files are not in the repository: `mise run fixtures` generates them with ffmpeg
and `afconvert`.

## Protection against noise

If the format the decoder produces is not exactly what the DAC expects, the result is not a mild
distortion: it is white noise at full volume. Four safeguards prevent it:
1. The frame size comes from the device itself, never from `bitsPerChannel / 8`, because 24-bit
   samples may sit in 32-bit containers.
2. After setting up delivery, the player reads back the format the decoder actually adopted and
   compares it with the device's. If they differ, it stops before playing.
3. In exclusive mode, before any sound, the player checks what the device adopted. If the rate, the bits
   or the channels cannot hold the whole track, it refuses and says why.
4. In the callback, every byte sent is either file data or zero. A short buffer, an extra channel
   or a larger request than expected becomes silence, never uninitialized memory.

## Why float32 is still bit-perfect

The built-in outputs of Apple Silicon Macs only accept float32. That does not compromise
integrity: float32 has a 24-bit mantissa, so every integer up to 24 bits is represented exactly,
and the round trip returns the same value. Integer files above 24 bits are refused on a float32
device. A 32-bit float file, and what the decoder delivers for AAC and MP3, are already float32, and the
player hands them over unconverted.

## If the process dies

Exclusive mode belongs to the process, and `coreaudiod` releases it when the process ends, even
with `kill -9`. The Mac never goes silent:
- **End of track, Ctrl+C, `SIGTERM`, `SIGHUP` or `SIGQUIT`:** the player releases exclusive mode
  and restores the sample rate.
- **`SIGKILL` or a crash:** the system releases exclusive mode, but the sample rate stays at the
  last one used. To fix it, play anything else or adjust it in Audio MIDI Setup.

## Known limitations

- **No resampling:** a track at a rate the device does not support is refused, by choice.
- **No gapless playback:** on every track change, the player releases and retakes the device, and
  may switch the DAC's sample rate.
- **Basic queue:** no seeking within a track, shuffle, repeat or reordering.
- **Output changes in exclusive mode:** plugging in headphones mid-track does not move the sound
  to them; unplugging them stops playback and shows a warning. Shared mode follows the default
  output.
- **Truncated WAV and CAF files** play what is left of them without a warning: macOS adjusts the
  declared duration to the shortened file.
- **High-impedance headphones:** the output that raises the voltage for them exists on the
  MacBook Pro 14"/16" (2021) and later, the MacBook Air M2 and the Mac Studio. The MacBook Air M1
  does not have it.

What comes next is in the [ROADMAP](docs/ROADMAP.md) (in Portuguese).

## Structure

Two languages, each with one role
([ADR 0002](docs/adr/0002-consolidar-o-core-em-rust.md)), split into crates and layers
([ADR 0009](docs/adr/0009-monorepo-cinco-crates-e-app-em-camadas.md)), both in Portuguese:

```
core/      the whole core, in crates: pure rules, HAL, engine, the app's API and the CLI
bindings/  the generated Swift package that brings the core into the app, through uniffi
apps/      the SwiftUI app (apps/macos)
tools/     the scripts behind the commands: proofs, test files, bindings, app and install
assets/    the logo and icon as SVG (brand/) and the reference tuning curve (curves/)
docs/      ROADMAP, decisions (ADRs) and the approved screen design
```

The decision "can this play without loss?" is kept apart from the hardware, in pure code: it is
the rule that matters most and the only one that can be checked without plugging in headphones.

## Development

In a fresh clone, run these in order; audio is not stored in the repository, so the test files are
generated:

```
mise install --monorepo    # Rust and the test, lint and git hook tools
mise run setup             # installs the git hooks in this clone
mise run fixtures          # generates core/testdata/ with ffmpeg and afconvert
mise run check             # formatting, lint and tests, for the core and the app
```

And when needed:

```
mise run hw-test    # the tests that take the real device, one at a time (they play tones)
mise run app        # builds apps/macos/HogAudio.app without installing it
```

`mise tasks --all` lists every command.

`mise run check` treats `clippy -D warnings` as a hard rule, not a suggestion: the `unsafe` code
in the HAL and the IOProc is where this project's most expensive bugs live. A test that depends
on a missing test file fails and says which command to run.

The hooks refuse a commit with a secret, bad formatting, a lint warning or a message crediting an AI,
and a push that fails `mise run check` or has a dependency problem. None of them touches the audio
device.

The IOProc runs on a real-time thread: inside it there is only memory copying and atomic
operations, never allocation, locking or printing. Anyone changing that path should start with
the comment at the top of `core/crates/audio-hal/src/playback.rs`.

The rules for changing the code are in [CLAUDE.md](CLAUDE.md), and the project's vocabulary is in
[GLOSSARY.md](GLOSSARY.md). Code comments, docs and commit messages are in Brazilian Portuguese.

## License

[MIT](LICENSE).
