//! O volume pedido por texto e o teto.

use audio_domain::volume::{VolumeUnit, apply_ceiling, parse_volume};
use proptest::prelude::*;

/// Um número com até duas casas, como o ouvinte escreve, e o valor dele.
fn written(most: u32) -> impl Strategy<Value = (String, f64)> {
    (0..=most * 100).prop_map(|hundredths| {
        let value = f64::from(hundredths) / 100.0;
        (value.to_string(), value)
    })
}

proptest! {
    #[test]
    fn a_porcentagem_escrita_e_a_que_vale(
        (number, value) in written(100),
        before in " {0,2}", between in " {0,2}", after in " {0,2}",
        sign in "[+]?", percent in "%?",
    ) {
        let volume = parse_volume(&format!("{before}{sign}{number}{between}{percent}{after}"));
        prop_assert!(volume.valid, "{}", volume.reason);
        prop_assert_eq!((volume.unit, volume.value), (VolumeUnit::Percent, value / 100.0));
    }

    #[test]
    fn os_decibeis_escritos_sao_os_que_valem(
        (number, value) in written(120), between in " {0,2}", unit in "[dD][bB]",
    ) {
        let volume = parse_volume(&format!("-{number}{between}{unit}"));
        prop_assert!(volume.valid, "{}", volume.reason);
        prop_assert_eq!((volume.unit, volume.value), (VolumeUnit::Decibels, -value));
    }

    /// O volume lido errado chega ao ouvido: ou o texto diz um volume possível, ou é recusado com o motivo.
    #[test]
    fn nenhum_texto_vira_um_volume_impossivel(
        text in prop_oneof!["\\PC{0,12}", "[-+]?[0-9.]{0,6} ?(%|dB|db)?.?"],
    ) {
        let volume = parse_volume(&text);
        if volume.valid {
            let possible = match volume.unit {
                VolumeUnit::Percent => (0.0..=1.0).contains(&volume.value),
                VolumeUnit::Decibels => volume.value <= 0.0,
            };
            prop_assert!(possible, "{text:?} virou {}", volume.value);
            prop_assert!(volume.reason.is_empty());
        } else {
            prop_assert!(!volume.reason.is_empty(), "{text:?} foi recusado sem motivo");
        }
    }

    #[test]
    fn o_que_sobra_depois_do_numero_e_recusado(
        (number, _) in written(100), rest in "[a-ce-zA-CE-Z,;-][a-zA-Z0-9]{0,4}",
    ) {
        for unit in ["", "%"] {
            let text = format!("{number}{unit}{rest}");
            prop_assert!(!parse_volume(&text).valid, "{text:?} foi aceito");
        }
    }

    /// O teto nunca sobe o volume e nunca o deixa acima dele, nem quando a leitura do device não dá um número.
    #[test]
    fn o_teto_so_abaixa(
        current in prop_oneof![9 => 0.0..=1.0f64, 1 => Just(f64::NAN)], ceiling in 0.0..=1.0f64,
    ) {
        let decision = apply_ceiling(current, ceiling);
        let volume = if decision.apply { decision.scalar } else { current };
        prop_assert!(volume <= ceiling);
        prop_assert!(current.is_nan() || volume <= current);
        // Mexer sem precisar mudaria o volume de quem já ouvia mais baixo.
        prop_assert!(!decision.apply || current.is_nan() || current > ceiling);
    }
}
