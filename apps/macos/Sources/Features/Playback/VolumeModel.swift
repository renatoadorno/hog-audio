import Domain
import Foundation
import Observation

/// O volume na tela e o caminho dele até o device. Quem manda é o `PlayerViewModel`: ele diz quando há um
/// comando em curso e mostra o erro da escrita.
@Observable
final class VolumeModel {
    private(set) var volume: Double = 0.5
    /// `false` com um device em uso cujo volume o player não lê, como o DAC que não tem nenhum: não há o que o
    /// slider mova.
    private(set) var hasVolume = true
    private(set) var muted = false

    private let player: any AudioPlayer
    /// O volume que o usuário pediu por último e que ainda não foi ao hardware, e se já há um
    /// worker drenando. Ambos vivem na main actor, então o arrasto os atualiza sem trava.
    /// Ver `request(_:showError:)`.
    @ObservationIgnored private var pendingVolume: Double?
    @ObservationIgnored private var writingVolume = false
    /// O usuário está com o slider na mão.
    @ObservationIgnored private var volumeEditing = false

    init(player: any AudioPlayer) {
        self.player = player
    }

    /// Devolve a task da escrita que este pedido começou, ou `nil` quando ele só trocou o alvo da que já corre.
    /// `showError` recebe `nil` a cada escrita aceita.
    func request(
        _ scalar: Double, showError: @escaping (String?) -> Void
    ) -> Task<Void, Never>? {
        // Publica na hora: o slider não pode esperar o mutex do lado Rust — o mesmo que um
        // `play()` segura durante a aquisição inteira do hog — para responder ao arrasto.
        volume = scalar
        // O volume é a única coisa nesta interface que mexe em quanto sinal chega ao fone —
        // falhar calado aqui, como o shutdown, deixaria o usuário sem saber que o device não
        // mudou de verdade.
        //
        // O `Slider` chama isto continuamente durante o arrasto, não só ao soltar. Duas
        // exigências entram em conflito aqui: as escritas não podem chegar ao hardware fora
        // de ordem (o mutex do lado Rust dá exclusão mútua, não ordem de chegada — e ao
        // contrário de `play()`/`pause()`, `set_volume` não tem guarda de estado que reprove
        // um pedido atrasado), e o som tem de acompanhar o dedo.
        //
        // Encadear uma task por pedido resolvia a ordem e criava a fila: o custo virava
        // (pedidos × custo da escrita), drenando muito depois de o usuário soltar o controle.
        // Um worker só, com o pedido mais recente sobrescrevendo o anterior, resolve as duas:
        // a ordem é garantida por construção — só existe um escritor — e o arrasto todo
        // custa uma escrita, não uma por quadro. O hardware não precisa dos valores
        // intermediários, precisa do valor em que o dedo parou.
        pendingVolume = scalar
        guard !writingVolume else { return nil }
        writingVolume = true
        return Task {
            defer { writingVolume = false }
            while let target = pendingVolume {
                pendingVolume = nil
                do {
                    try await Task.detached { [player] in
                        try player.setVolume(scalar: Float(target))
                    }.value
                    showError(nil)
                } catch {
                    // O valor publicado tem de dizer a verdade: se o device recusou, o slider
                    // não pode continuar exibindo o pedido como se tivesse sido aceito. O
                    // snapshot é a fonte confiável do volume real, mantida pelo engine — nada
                    // de cache próprio. Pedidos ainda pendentes são descartados junto: insistir
                    // com o resto do arrasto por cima de uma recusa só repetiria o erro.
                    pendingVolume = nil
                    showDeviceVolume(player.snapshot())
                    showError("\(error)")
                }
            }
        }
    }

    func setEditing(_ editing: Bool) {
        volumeEditing = editing
    }

    /// O volume que o device tem agora, sem condição: é o que vale ao fim de um comando nosso.
    func showDeviceVolume(_ snapshot: Snapshot) {
        if let scalar = snapshot.volumeScalar {
            volume = Double(scalar)
        }
    }

    /// Um tique do poll.
    func follow(_ snapshot: Snapshot, commandInFlight: Bool) {
        muted = snapshot.muted
        followVolumeControl(snapshot, commandInFlight: commandInFlight)
        followDeviceVolume(snapshot, commandInFlight: commandInFlight)
    }

    /// Só com o device em uso, que é quando há veredito, se sabe se ele tem volume. No meio de um comando o
    /// core pode tê-lo soltado por um instante, e o slider piscaria.
    private func followVolumeControl(_ snapshot: Snapshot, commandInFlight: Bool) {
        if snapshot.verdict != nil {
            hasVolume = snapshot.volumeScalar != nil
        } else if !commandInFlight {
            hasVolume = true
        }
    }

    /// O slider acompanha o volume mudado por fora só quando nada nosso mexe nele: fora de
    /// Playing, Paused e Finished o device está sendo trocado ou já não é nosso, e durante um
    /// arrasto, uma escrita ou um comando o hardware ainda tem o valor de antes.
    private func followDeviceVolume(_ snapshot: Snapshot, commandInFlight: Bool) {
        guard let scalar = snapshot.volumeScalar,
            [.playing, .paused, .finished].contains(snapshot.state),
            !volumeEditing,
            !writingVolume,
            pendingVolume == nil,
            !commandInFlight
        else { return }
        // A mesma tolerância da confirmação de escrita do engine: abaixo dela é o volume que
        // nós mesmos pedimos, só que ida e volta por `Float`.
        let device = Double(scalar)
        // Os 100% não têm tolerância no veredito (ADR 0008): o slider em 100% com o device abaixo negaria
        // o motivo que a linha técnica dá.
        let onlyOneIsFull = (device >= 1) != (volume >= 1)
        if onlyOneIsFull || abs(device - volume) > 0.005 {
            volume = device
        }
    }
}
