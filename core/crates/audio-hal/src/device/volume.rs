//! O volume, o mudo e o balanço do device: ler, escrever e conferir a escrita.

use coreaudio_sys::*;
use std::time::{Duration, Instant};

use super::{HoggedDevice, SCOPE_OUTPUT, device_gone};
use crate::ffi::{
    get_property, has_property, is_property_settable, property_address, set_property, size_of_u32,
};

/// Quanto uma escrita de volume feita logo depois de reconfigurar o formato precisa esperar
/// antes de ser conferida. Ver `write_volume_confirmed`.
const VOLUME_SETTLE: Duration = Duration::from_millis(30);

/// O que falta dos `VOLUME_SETTLE` desde a escrita. Zero se o trabalho feito nesse meio-tempo
/// já cobriu a espera.
fn settle_remaining(written_at: Instant, now: Instant) -> Duration {
    VOLUME_SETTLE.saturating_sub(now.saturating_duration_since(written_at))
}

/// Uma escrita de volume da aquisição à espera da conferência.
#[derive(Debug)]
pub struct PendingVolume {
    target: f32,
    written_at: Instant,
}

impl PendingVolume {
    pub fn target(&self) -> f32 {
        self.target
    }
}

/// Volume e mudo do device agora. `None` onde ele não tem o controle ou a leitura falhou.
pub fn live_volume(device: AudioObjectID) -> (Option<f32>, Option<bool>) {
    let scalar = get_property::<f32>(
        device,
        &property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT),
    )
    .ok();
    let muted = get_property::<u32>(
        device,
        &property_address(kAudioDevicePropertyMute, SCOPE_OUTPUT),
    )
    .ok()
    .map(|muted| muted != 0);
    (scalar, muted)
}

/// O device tem um volume, o que o player lê e ajusta.
pub fn has_volume_control(device: AudioObjectID) -> bool {
    let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
    has_property(device, &address)
}

/// O player consegue escrever o volume do device. Há DAC em que ele só se ajusta no próprio aparelho.
pub fn has_adjustable_volume(device: AudioObjectID) -> bool {
    let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
    has_property(device, &address) && is_property_settable(device, &address)
}

pub fn has_mute_control(device: AudioObjectID) -> bool {
    let address = property_address(kAudioDevicePropertyMute, SCOPE_OUTPUT);
    has_property(device, &address)
}

/// O device tem volume, mudo ou balanço: alguém pode mudar a força do som sem passar pelo player.
pub fn has_level_control(device: AudioObjectID) -> bool {
    let balance = property_address(kAudioDevicePropertyStereoPan, SCOPE_OUTPUT);
    has_volume_control(device) || has_mute_control(device) || has_property(device, &balance)
}

/// Cada canal tem o próprio volume ou o próprio mudo, que podem ser os únicos do device. O player não os lê
/// nem acompanha.
pub fn has_level_per_channel(device: AudioObjectID, channels: u32) -> bool {
    for channel in 1..=channels {
        for selector in [kAudioDevicePropertyVolumeScalar, kAudioDevicePropertyMute] {
            let address = AudioObjectPropertyAddress {
                mElement: channel,
                ..property_address(selector, SCOPE_OUTPUT)
            };
            if has_property(device, &address) {
                return true;
            }
        }
    }
    false
}

/// O volume do device em decibéis. `None` se ele não os publica ou se a leitura falhou.
pub fn live_decibels(device: AudioObjectID) -> Option<f32> {
    let address = property_address(kAudioDevicePropertyVolumeDecibels, SCOPE_OUTPUT);
    get_property(device, &address).ok()
}

/// O balanço do device, de 0 a 1 e com o centro em 0,5. `None` se ele não tem, e NaN se a leitura falhou.
pub fn live_balance(device: AudioObjectID) -> Option<f32> {
    let address = property_address(kAudioDevicePropertyStereoPan, SCOPE_OUTPUT);
    has_property(device, &address).then(|| get_property(device, &address).unwrap_or(f32::NAN))
}

impl HoggedDevice {
    /// Converte pela curva de volume do device. Só existe neste sentido: a conversão
    /// inversa publicada pelo HAL não corresponde ao que o device de fato aplica.
    pub fn decibels_to_scalar(&self, decibels: f64) -> Option<f32> {
        let address = property_address(kAudioDevicePropertyVolumeDecibelsToScalar, SCOPE_OUTPUT);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "o HAL recebe e devolve volume em `f32`"
        )]
        let mut value = decibels as f32;
        let mut size = size_of_u32::<f32>();
        // SAFETY: `address`, `size` e `value` vivem até a chamada voltar, e `size` é o tamanho de
        // `value`, que entra em decibéis e sai em escalar.
        let status = unsafe {
            AudioObjectGetPropertyData(
                self.device_id,
                &raw const address,
                0,
                std::ptr::null(),
                &raw mut size,
                (&raw mut value).cast(),
            )
        };
        (status == 0).then_some(value)
    }

    /// Estado real do volume depois de aplicado: escalar e decibéis lidos do hardware. Os decibéis são NaN no
    /// device que não os diz: o escalar dele continua valendo.
    pub fn read_volume(&self) -> Option<(f32, f64)> {
        let scalar = get_property::<f32>(
            self.device_id,
            &property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT),
        )
        .ok()?;
        let decibels = live_decibels(self.device_id).map_or(f64::NAN, f64::from);
        Some((scalar, decibels))
    }

    /// Escreve o volume e confirma lendo de volta. O HAL descarta a primeira escrita logo
    /// após uma reconfiguração de formato — devolvendo noErr e, pior, um valor de cache que
    /// faz a conferência imediata passar. Sem isto, o volume pedido pode simplesmente não
    /// valer, e o som sai no volume anterior.
    ///
    /// Por isso a espera de 30 ms antes de cada conferência: é o que torna a leitura capaz de
    /// discordar. Custa caro, então só o caminho de aquisição usa esta versão — uma vez por
    /// device tomado. Para as escritas do slider, ver `write_volume_now`.
    pub(super) fn write_volume_confirmed(&self, target: f32) -> bool {
        let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
        for _ in 0..20 {
            if device_gone(set_property(self.device_id, &address, &target)) {
                return false;
            }
            // A confirmação precisa vir depois de uma pausa: ler imediatamente devolve o
            // valor que acabamos de escrever, mesmo quando o device não o assumiu.
            std::thread::sleep(Duration::from_millis(30));
            match get_property::<f32>(self.device_id, &address) {
                Ok(current) if (current - target).abs() < 0.005 => return true,
                Err(status) if device_gone(status) => return false,
                _ => {}
            }
        }
        false
    }

    /// Escreve o volume com o device já estável e confere na hora, sem espera.
    ///
    /// O cache que obriga `write_volume_confirmed` a dormir aparece logo após reconfigurar o
    /// formato. Com o device estável o comportamento medido é outro: em 20 escritas isoladas,
    /// lidas só 250 ms depois — tarde demais para qualquer cache curto mascarar um descarte —,
    /// nenhuma foi perdida; e uma rajada de 30 escritas seguidas deixou o hardware no último
    /// valor pedido. A leitura de conferência custa 0,17 ms; a espera que ela substitui,
    /// 30 ms. Como o slider escreve a cada quadro do arrasto, essa diferença é a diferença
    /// entre o som acompanhar o controle e chegar segundos depois.
    fn write_volume_now(&self, target: f32) -> bool {
        let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
        set_property(self.device_id, &address, &target);
        match get_property::<f32>(self.device_id, &address) {
            Ok(current) => (current - target).abs() < 0.005,
            Err(_) => false,
        }
    }

    /// Checagens comuns aos dois caminhos de escrita, incluindo guardar o volume anterior.
    fn prepare_volume_write(&mut self, scalar: f32) -> Result<f32, String> {
        let scalar = scalar.clamp(0.0, 1.0);
        let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);

        if !has_property(self.device_id, &address) {
            return Err("este device não expõe controle de volume".to_string());
        }
        if !is_property_settable(self.device_id, &address) {
            return Err("o volume deste device não é ajustável por software".to_string());
        }

        if self.original_volume < 0.0 {
            // Só a primeira mudança define o que restaurar.
            let current = get_property::<f32>(self.device_id, &address).map_err(|_| {
                "não consegui ler o volume atual para poder restaurá-lo depois".to_string()
            })?;
            self.original_volume = current;
        }
        Ok(scalar)
    }

    /// Ajusta o volume e guarda o anterior para devolvê-lo junto com o resto do estado.
    /// Chamar antes de `start`: depois, som já teria saído no volume antigo.
    ///
    /// Esta é a escrita da aquisição, logo depois de reconfigurar o formato — a única
    /// condição em que o HAL descarta a escrita em silêncio, então é aqui que a conferência
    /// cara se paga.
    pub fn set_volume(&mut self, scalar: f32) -> Result<(), String> {
        let pending = self.begin_volume(scalar)?;
        if !self.confirm_volume(&pending) {
            return Err(
                "o device não assumiu o volume pedido; não vou tocar sem essa garantia".to_string(),
            );
        }
        Ok(())
    }

    /// A primeira metade de `set_volume`: escreve e marca quando. Escrever aqui, logo depois
    /// do formato, mantém a ordem hog → rate → formato → volume; a conferência fica para
    /// `confirm_volume`, depois de o resto da partida ter corrido.
    pub fn begin_volume(&mut self, scalar: f32) -> Result<PendingVolume, String> {
        let scalar = self.prepare_volume_write(scalar)?;
        let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
        if device_gone(set_property(self.device_id, &address, &scalar)) {
            return Err("o device de saída sumiu durante a partida".to_string());
        }
        Ok(PendingVolume {
            target: scalar,
            written_at: Instant::now(),
        })
    }

    /// Espera o que faltar dos 30 ms desde a escrita e confere. Se o device descartou a
    /// escrita, volta ao laço de `write_volume_confirmed`.
    pub fn confirm_volume(&self, pending: &PendingVolume) -> bool {
        std::thread::sleep(settle_remaining(pending.written_at, Instant::now()));
        let address = property_address(kAudioDevicePropertyVolumeScalar, SCOPE_OUTPUT);
        match get_property::<f32>(self.device_id, &address) {
            Ok(current) if (current - pending.target).abs() < 0.005 => true,
            Err(status) if device_gone(status) => false,
            _ => self.write_volume_confirmed(pending.target),
        }
    }

    /// Ajusta o volume durante a reprodução, com o device já configurado e estável — o
    /// caminho do slider. Confere na hora em vez de esperar; ver `write_volume_now`.
    pub fn set_volume_interactive(&mut self, scalar: f32) -> Result<(), String> {
        let scalar = self.prepare_volume_write(scalar)?;
        if !self.write_volume_now(scalar) {
            return Err("o device não assumiu o volume pedido".to_string());
        }
        Ok(())
    }

    /// A troca de modo nunca muda o volume que se ouve (ADR 0005): a soltura deixa o
    /// volume como está, em vez de devolver o de antes do hog. Rate, formato e hog voltam como
    /// sempre.
    pub fn keep_current_volume(&mut self) {
        self.original_volume = -1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_espera_do_volume_desconta_o_trabalho_feito_depois_da_escrita() {
        let escrita = Instant::now();
        assert_eq!(settle_remaining(escrita, escrita), VOLUME_SETTLE);
        assert_eq!(
            settle_remaining(escrita, escrita + Duration::from_millis(12)),
            Duration::from_millis(18)
        );
        assert_eq!(
            settle_remaining(escrita, escrita + Duration::from_millis(45)),
            Duration::ZERO
        );
    }
}
