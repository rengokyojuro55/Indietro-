import SwiftUI
import UIKit

/// Impostazioni salvate.
enum Keys {
    static let host = "host"
    static let port = "port"
    static let height = "height"
    static let idle = "idleSeconds"
    static let keepAlive = "keepAlive"
    static let variant = "variant"
    static let buttonX = "buttonX"
    static let buttonY = "buttonY"

    static func register() {
        UserDefaults.standard.register(defaults: [
            host: "10.7.0.1", port: 49152, height: 0.5, idle: 60, keepAlive: true, variant: 0, buttonX: 0.07, buttonY: 0.095,
        ])
    }
}

@MainActor
final class Controller: ObservableObject {
    static let shared = Controller()

    enum Phase: Equatable {
        case idle
        case working(String)
        case ready(String)
        case failed(String)
    }

    enum Pairing: Equatable {
        case idle
        case waiting
        case done
        case failed(String)
    }

    @Published private(set) var phase = Phase.idle
    @Published private(set) var pairing = Pairing.idle
    @Published private(set) var hasPairingFile = false
    @Published private(set) var testPassed = false

    private var defaults: UserDefaults { .standard }

    /// Lo stesso nome che idevice_pair usa per le altre app.
    let pairingFile = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("pairingFile.plist")

    private init() { refresh() }

    func refresh() {
        hasPairingFile = FileManager.default.fileExists(atPath: pairingFile.path)
    }

    func importPairingFile(from url: URL) throws {
        let access = url.startAccessingSecurityScopedResource()
        defer { if access { url.stopAccessingSecurityScopedResource() } }
        try Data(contentsOf: url).write(to: pairingFile, options: .atomic)
        pairing = .idle
        refresh()
    }

    // MARK: - File di pairing

    /// Il nome che si vede in Impostazioni.
    static let pairingName = "Indietro"

    /// Crea il file senza computer: l'utente sceglie Indietro in Impostazioni mentre l'app resta viva in background.
    func createPairingFile() async {
        guard pairing != .waiting else { return }
        pairing = .waiting
        KeepAlive.shared.start()
        var advertisement: PairingAdvertisement?
        var advertisingFailed = false
        do {
            let offer = try await Engine.preparePairing(name: Self.pairingName)
            advertisement = PairingAdvertisement(offer) {
                advertisingFailed = true
                Engine.cancelPairing()
            }
            try await Engine.acceptPairing(to: pairingFile)
            pairing = .done
        } catch {
            pairing = .failed(advertisingFailed
                ? "Consenti l'accesso alla rete locale in Impostazioni → App → Indietro, poi riprova."
                : error.localizedDescription)
        }
        advertisement?.stop()
        refresh()
        updateKeepAlive()
    }

    func cancelPairing() {
        Engine.cancelPairing()
    }

    // MARK: - Preparazione

    /// Connette, controlla la versione e monta l'immagine sviluppatore se manca (serve dopo ogni riavvio).
    func prepare() async {
        measureScreen()
        do {
            phase = .working("Mi connetto a questo iPhone…")
            try await connect()
            var status = try await Engine.status()
            guard status.majorVersion >= 27 else {
                throw Engine.Failure(message: "Serve iOS 27 o successivo: qui c'è iOS \(status.version).")
            }
            guard status.developerMode else {
                throw Engine.Failure(message: "Attiva la Modalità sviluppatore in Impostazioni → Privacy e sicurezza.")
            }
            if !status.hidAvailable {
                phase = .working("Scarico e monto l'immagine sviluppatore…")
                do {
                    try await Engine.mount(try await DeveloperDiskImage.files())
                } catch {
                    DeveloperDiskImage.clear()
                    throw error
                }
                try await connect()
                status = try await Engine.status()
                guard status.hidAvailable else {
                    throw Engine.Failure(message: "L'immagine è montata ma il servizio dei tocchi non è disponibile.")
                }
            }
            phase = .ready("Pronto su iOS \(status.version)")
            updateKeepAlive()
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }

    func updateKeepAlive() {
        guard case .ready = phase, defaults.bool(forKey: Keys.keepAlive) else { return KeepAlive.shared.stop() }
        KeepAlive.shared.start()
    }

    /// Prima l'ultima porta buona, poi quella che dice Bonjour, due volte: il servizio può metterci un attimo.
    private func connect() async throws {
        refresh()
        guard hasPairingFile else { throw Engine.Failure(message: "Manca il file di pairing.") }
        let host = defaults.string(forKey: Keys.host) ?? "10.7.0.1"
        let network = await NetworkState.current()
        Log.shared.add("rete: \(network.summary)")
        guard network.vpn else { throw Engine.Failure(message: "Attiva LocalDevVPN, poi riprova.") }

        var services = "\(defaults.integer(forKey: Keys.port))"
        var lastError: Error?
        for attempt in 0..<3 {
            if attempt > 0 { services = await PairingDiscovery.services() }
            do {
                let port = try await Engine.connect(pairingFile: pairingFile, host: host, services: services)
                defaults.set(Int(port), forKey: Keys.port)
                return
            } catch {
                lastError = error
            }
        }
        let message = lastError?.localizedDescription ?? "errore sconosciuto"
        throw Engine.Failure(message: Self.explain(message, network: network, found: !services.isEmpty))
    }

    /// Traduce gli errori più comuni in qualcosa da fare. Quello originale resta nel registro.
    private static func explain(_ message: String, network: NetworkState, found: Bool) -> String {
        let refused = message.contains("ConnectionRefused") || message.contains("nessuna risposta")
        if refused, network.cellular, !network.wifi {
            return "Sei sulla rete cellulare, dove iOS non rende raggiungibile il servizio. Collegati a un Wi-Fi e "
                + "riprova. Senza Wi-Fi: lascia attiva LocalDevVPN, attiva la modalità aereo, premi Prepara e poi "
                + "disattivala."
        }
        if refused, !found {
            return "iOS non annuncia il servizio di abbinamento. Controlla in Impostazioni che Indietro abbia "
                + "l'accesso alla rete locale. Se c'è già, riavvia l'iPhone, attiva LocalDevVPN e riprova."
        }
        if refused {
            return "Il servizio c'è ma rifiuta la connessione. Riavvia l'iPhone, attiva LocalDevVPN e riprova."
        }
        if message.contains("ConnectionReset") || message.contains("PairVerifyFailed") {
            return "L'iPhone non accetta questo file di pairing. Creane uno nuovo e riprova."
        }
        return message
    }

    /// Dove sta il pulsante "indietro" delle barre di navigazione su questo schermo.
    private func measureScreen() {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        guard let window = scene?.windows.first, window.bounds.height > 0 else { return }
        defaults.set(Double(30 / window.bounds.width), forKey: Keys.buttonX)
        defaults.set(Double((window.safeAreaInsets.top + 22) / window.bounds.height), forKey: Keys.buttonY)
    }

    // MARK: - Il gesto

    /// Senza `variant` usa il metodo trovato con la prova.
    func back(_ kind: BackKind, variant: Int? = nil) async throws {
        let variant = variant ?? defaults.integer(forKey: Keys.variant)
        Log.shared.add("gesto \(kind), metodo \(variant + 1)")
        do {
            try await send(kind, variant: variant)
        } catch let failure as Engine.Failure where failure.canRetry {
            // La sessione non c'era o è caduta, e nessun tocco è partito.
            try await connect()
            try await send(kind, variant: variant)
        }
    }

    /// Il metodo che ha funzionato nella prova: lo useranno anche Comandi Rapidi.
    func keep(variant: Int) {
        defaults.set(variant, forKey: Keys.variant)
        Log.shared.add("prova riuscita con il metodo \(variant + 1)")
        testPassed = true
    }

    private func send(_ kind: BackKind, variant: Int) async throws {
        let point: (x: Double, y: Double)
        switch kind {
        case .edgeSwipe: point = (0, defaults.double(forKey: Keys.height))
        case .topButton: point = (defaults.double(forKey: Keys.buttonX), defaults.double(forKey: Keys.buttonY))
        case .pullDown: point = (0.5, 0.12)
        }
        try await Engine.back(kind, variant: variant, x: point.x, y: point.y, idleSeconds: defaults.integer(forKey: Keys.idle))
    }
}
