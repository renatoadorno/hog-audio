# Orquestra o core Rust, o app Swift e as provas de bit-perfect.
RUST_BIN  := rust/target/release/hog-audio
FFI_DIR   := apps/player/Sources/HogAudioFFI
BIND_DIR  := apps/player/Sources/HogAudioBindings
APP_DIR   := apps/player/HogAudio.app
INSTALL_DIR ?= /Applications
OPEN_APP   ?= 1

.PHONY: all rust fmt fmt-check lint rust-test hw-test bindings swift-test test fixtures \
        icon verify verify-pause verify-volume verify-lossy verify-seek verify-shared info play \
        app install-app \
        update-app run-app clean

all: rust

rust:
	@cd rust && cargo build --release

# Formatação e clippy são gate, não sugestão. O `unsafe` do HAL e do IOProc é onde moram os
# defeitos caros deste projeto, e o clippy é a única ferramenta que os lê antes do usuário
# ouvir o resultado — `not_unsafe_ptr_arg_deref` existe exatamente para esta classe de código.
fmt:
	@cd rust && cargo fmt

fmt-check:
	@cd rust && cargo fmt --check

lint:
	@cd rust && cargo clippy --all-targets -- -D warnings

rust-test:
	@cd rust && cargo test

# Os testes de hardware tomam o device de saída de verdade. Em paralelo eles disputam o mesmo
# device e reprovam sem que haja defeito, então rodam em série.
hw-test:
	@cd rust && cargo test -- --ignored --test-threads=1

# Os bindings são gerados a partir da staticlib, então o .app não precisa embarcar dylib.
bindings: rust
	@mkdir -p $(FFI_DIR)/include $(BIND_DIR)
	@cd rust && cargo run -q --release --bin uniffi-bindgen -- \
	  generate --library target/release/libhog_audio.a \
	  --language swift --out-dir /tmp/hog_bindings
	@cp /tmp/hog_bindings/hog_audioFFI.h $(FFI_DIR)/include/
	@cp /tmp/hog_bindings/hog_audioFFI.modulemap $(FFI_DIR)/include/module.modulemap
	@cp /tmp/hog_bindings/hog_audio.swift $(BIND_DIR)/
	@echo '// um alvo C do SPM exige ao menos um arquivo-fonte' > $(FFI_DIR)/empty.c
	@echo "bindings gerados em $(FFI_DIR) e $(BIND_DIR)"

swift-test: bindings
	@cd apps/player && swift test

test: fmt-check lint rust-test swift-test

# Gera os arquivos de áudio que os testes consomem. Áudio não é versionado neste repo, então
# um clone limpo precisa rodar isto uma vez antes de `make test` — sem as fixtures os testes
# que dependem delas falham, de propósito, em vez de passar sem exercitar nada.
fixtures:
	@./tools/make_fixtures.sh

# make verify FILE=testdata/t96_24.flac BITS=24
# Compara os bytes que o player entregaria ao IOProc com o PCM que o ffmpeg extrai do mesmo
# arquivo. O ffmpeg é o oráculo: é ele que torna a prova independente deste código.
verify: rust
	@test -n "$(FILE)" || { echo "uso: make verify FILE=arquivo.flac BITS=24"; exit 2; }
	@ffmpeg -v error -y -i "$(FILE)" -f s$(BITS)le /tmp/hog_ref.raw
	@./$(RUST_BIN) --dump /tmp/hog_rust.raw "$(FILE)"
	@python3 tools/verify_bitperfect.py /tmp/hog_ref.raw /tmp/hog_rust.raw --bits $(BITS)

# make verify-pause FILE=testdata/t96_24.flac
# O pause não pode descartar nem duplicar bytes do ring buffer: o dump com uma pausa
# injetada no meio tem de sair idêntico ao dump sem pausa.
verify-pause: rust
	@test -n "$(FILE)" || { echo "uso: make verify-pause FILE=arquivo.flac"; exit 2; }
	@./$(RUST_BIN) --dump /tmp/hog_sem_pausa.raw "$(FILE)" >/dev/null
	@./$(RUST_BIN) --dump /tmp/hog_com_pausa.raw --pause-at 100000 "$(FILE)" >/dev/null
	@test -s /tmp/hog_sem_pausa.raw || { echo "FALHOU: dump vazio"; exit 1; }
	@test -s /tmp/hog_com_pausa.raw || { echo "FALHOU: dump vazio"; exit 1; }
	@cmp /tmp/hog_sem_pausa.raw /tmp/hog_com_pausa.raw \
	  && echo "pause: fluxo idêntico com e sem pausa"

# make verify-volume FILE=testdata/t96_24.flac
# O volume é aplicado no device, nunca nas amostras que o dump grava. O modo dump adquire o
# device e aplica o volume de verdade, mas não registra o AudioDeviceIOProc: um ganho aplicado
# dentro do callback de reprodução passaria despercebido por este teste (ver README).
verify-volume: rust
	@test -n "$(FILE)" || { echo "uso: make verify-volume FILE=arquivo.flac"; exit 2; }
	@./$(RUST_BIN) --dump /tmp/hog_vol20.raw --volume 20 "$(FILE)" >/dev/null
	@./$(RUST_BIN) --dump /tmp/hog_vol90.raw --volume 90 "$(FILE)" >/dev/null
	@test -s /tmp/hog_vol20.raw || { echo "FALHOU: dump vazio"; exit 1; }
	@test -s /tmp/hog_vol90.raw || { echo "FALHOU: dump vazio"; exit 1; }
	@cmp /tmp/hog_vol20.raw /tmp/hog_vol90.raw \
	  && echo "volume: amostras idênticas a 20% e 90%"

# make verify-lossy FILE=testdata/t44_aac.m4a
# Na faixa com perda o ffmpeg não serve de oráculo: o decodificador de AAC e MP3 dele difere do
# da Apple nos últimos bits. O afconvert usa o mesmo decodificador da Apple por outra ferramenta,
# então bater byte a byte prova que o app não acrescentou nada depois do decodificador. O ffmpeg
# só tira o cabeçalho do WAV, sem converter (pcm_f32le para f32le).
verify-lossy: rust
	@test -n "$(FILE)" || { echo "uso: make verify-lossy FILE=arquivo.m4a"; exit 2; }
	@afconvert -f WAVE -d LEF32 "$(FILE)" /tmp/hog_lossy_ref.wav
	@ffmpeg -v error -y -i /tmp/hog_lossy_ref.wav -c:a copy -f f32le /tmp/hog_lossy_ref.raw
	@./$(RUST_BIN) --dump /tmp/hog_lossy.raw "$(FILE)" >/dev/null
	@test -s /tmp/hog_lossy.raw || { echo "FALHOU: dump vazio"; exit 1; }
	@cmp /tmp/hog_lossy_ref.raw /tmp/hog_lossy.raw \
	  && echo "com perda: o dump é idêntico ao que o decodificador da Apple entrega"

# make verify-seek FILE=testdata/t96_24.flac BITS=24 [START=100003]
# make verify-seek FILE=testdata/t44_aac.m4a [START=100003]
# O dump que parte de um frame tem de ser a referência inteira cortada no mesmo frame. Sem perda
# (com BITS), o oráculo é o ffmpeg, como no verify; com perda (sem BITS), o afconvert, como no
# verify-lossy. Um seek deslocado diverge até o fim, e a divergência de aquecimento do
# decodificador depois do ponto, se houver, sai medida.
START ?= 100003
verify-seek: rust
	@test -n "$(FILE)" || { echo "uso: make verify-seek FILE=arquivo [BITS=24] [START=frames]"; exit 2; }
	@if [ -n "$(BITS)" ]; then \
	  ffmpeg -v error -y -i "$(FILE)" -f s$(BITS)le /tmp/hog_seek_ref.raw || exit 1; \
	  formato=s$(BITS); \
	else \
	  afconvert -f WAVE -d LEF32 "$(FILE)" /tmp/hog_seek_ref.wav || exit 1; \
	  ffmpeg -v error -y -i /tmp/hog_seek_ref.wav -c:a copy -f f32le /tmp/hog_seek_ref.raw || exit 1; \
	  formato=f32; \
	fi; \
	canais=$$(ffprobe -v error -select_streams a:0 -show_entries stream=channels -of csv=p=0 "$(FILE)"); \
	./$(RUST_BIN) --dump /tmp/hog_seek.raw --start-at $(START) "$(FILE)" >/dev/null || exit 1; \
	python3 tools/verify_seek.py /tmp/hog_seek_ref.raw /tmp/hog_seek.raw \
	  --start $(START) --channels $$canais --reference-format $$formato

# make verify-shared FILE=testdata/t96_24.flac
# O compartilhado usa o mesmo IOProc, ring e produtora do exclusivo, só sem tomar o hog: até o
# callback, os bytes têm de ser os mesmos. A prova para no callback; que o mixer do macOS não
# altere nada depois dele é hipótese (ADR 0003 do core).
verify-shared: rust
	@test -n "$(FILE)" || { echo "uso: make verify-shared FILE=arquivo"; exit 2; }
	@./$(RUST_BIN) --dump /tmp/hog_exclusivo.raw "$(FILE)" >/dev/null
	@./$(RUST_BIN) --dump /tmp/hog_compartilhado.raw --shared "$(FILE)" >/dev/null
	@test -s /tmp/hog_exclusivo.raw || { echo "FALHOU: dump vazio"; exit 1; }
	@test -s /tmp/hog_compartilhado.raw || { echo "FALHOU: dump vazio"; exit 1; }
	@cmp /tmp/hog_exclusivo.raw /tmp/hog_compartilhado.raw \
	  && echo "compartilhado: os mesmos bytes do exclusivo até o callback"

# make info FILE=musicas/faixa.flac — mostra o que seria negociado, sem tocar no device.
info: rust
	@test -n "$(FILE)" || { echo "uso: make info FILE=caminho/do/arquivo.flac"; exit 2; }
	@./$(RUST_BIN) --info "$(FILE)"

# make play FILE=musicas/faixa.flac
play: rust
	@test -n "$(FILE)" || { echo "uso: make play FILE=caminho/do/arquivo.flac"; exit 2; }
	@./$(RUST_BIN) "$(FILE)"

# Monta o .app: sem Info.plist o macOS trata o binário como processo de segundo plano e
# ele nunca abre janela nem recebe foco de teclado.
app: bindings
	@cd apps/player && swift build -c release
	@mkdir -p $(APP_DIR)/Contents/MacOS $(APP_DIR)/Contents/Resources
	@cp apps/player/Resources/Info.plist $(APP_DIR)/Contents/Info.plist
	@cp apps/player/Resources/AppIcon.icns $(APP_DIR)/Contents/Resources/
	@cp apps/player/.build/release/HogPlayer $(APP_DIR)/Contents/MacOS/HogAudio
	@echo "app montado em $(APP_DIR)"

# Builda e instala em /Applications. O mesmo alvo serve para a primeira instalação e para
# atualizações; INSTALL_DIR=$$HOME/Applications instala só para o usuário atual.
install-app:
	@HOG_AUDIO_INSTALL_DIR="$(INSTALL_DIR)" OPEN_APP="$(OPEN_APP)" ./tools/install_app.sh

update-app: install-app

# O .icns é versionado; só rode isto depois de mexer no SVG. Precisa de rsvg-convert.
icon:
	@./tools/make_icon.sh

# make run-app FILE=musicas/faixa.flac
run-app: app
	@test -n "$(FILE)" || { echo "uso: make run-app FILE=caminho/do/arquivo.flac"; exit 2; }
	@$(APP_DIR)/Contents/MacOS/HogAudio "$(FILE)"

clean:
	@rm -rf rust/target apps/player/.build $(APP_DIR)

# --- Protótipo GPUI (apps/gpui): workspace próprio, com lock e target próprios. ---
# O gate reprova se o core mudar ou se a árvore do core no protótipo (nome, versão e features) divergir do rust/Cargo.lock, salvo exceções justificadas.
GPUI_DIR := apps/gpui

.PHONY: gpui gpui-fmt gpui-test gpui-app

gpui:
	@cd $(GPUI_DIR) && cargo build --locked --release -p hog-player-gpui

gpui-fmt:
	@cd $(GPUI_DIR) && cargo fmt --all

gpui-test:
	@$(GPUI_DIR)/tools/check_core_untouched.sh
	@cd $(GPUI_DIR) && cargo fmt --all --check
	@cd $(GPUI_DIR) && cargo clippy --locked --workspace --all-targets -- -D warnings
	@cd $(GPUI_DIR) && cargo test --locked --workspace

gpui-app: gpui
	@$(GPUI_DIR)/tools/make_app.sh
