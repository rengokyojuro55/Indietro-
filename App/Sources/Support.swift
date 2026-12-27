// KeepAlive e DeveloperDiskImage derivano da TapFlow (MIT, https://github.com/Hilbert0619/TapFlow).
import AVFoundation
import Foundation

/// Tiene viva l'app in background riproducendo silenzio, mescolato con l'altro audio.
@MainActor
final class KeepAlive {
    static let shared = KeepAlive()
    private var player: AVAudioPlayer?

    func start() {
        guard player == nil else { return }
        do {
            try AVAudioSession.sharedInstance().setCategory(.playback, options: [.mixWithOthers])
            try AVAudioSession.sharedInstance().setActive(true)
            let player = try AVAudioPlayer(data: Self.silentWAV(seconds: 2))
            player.numberOfLoops = -1
            player.volume = 0
            player.play()
            self.player = player
        } catch {
            Log.shared.add("sempre pronto: \(error.localizedDescription)")
        }
    }

    func stop() {
        player?.stop()
        player = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: [.notifyOthersOnDeactivation])
    }

    /// PCM mono a 16 bit, 8 kHz, tutto a zero.
    private static func silentWAV(seconds: Int) -> Data {
        let rate = 8000
        let size = rate * seconds * 2
        var data = Data()
        func append<T: FixedWidthInteger>(_ value: T) {
            withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) }
        }
        data.append(contentsOf: Array("RIFF".utf8)); append(UInt32(36 + size))
        data.append(contentsOf: Array("WAVEfmt ".utf8)); append(UInt32(16)); append(UInt16(1)); append(UInt16(1))
        append(UInt32(rate)); append(UInt32(rate * 2)); append(UInt16(2)); append(UInt16(16))
        data.append(contentsOf: Array("data".utf8)); append(UInt32(size))
        data.append(Data(count: size))
        return data
    }
}

/// L'immagine sviluppatore di Xcode, dallo stesso archivio usato da altri strumenti simili. L'iPhone la accetta solo
/// se Apple la firma per lui, quindi un file alterato viene rifiutato.
enum DeveloperDiskImage {
    struct Files {
        let image: URL
        let manifest: URL
        let trustCache: URL
    }

    private static let base = URL(string: "https://raw.githubusercontent.com/doronz88/DeveloperDiskImage/main/PersonalizedImages/Xcode_iOS_DDI_Personalized/")!

    private static var folder: URL {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("DDI", isDirectory: true)
    }

    static func files() async throws -> Files {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return Files(image: try await file("Image.dmg"),
                     manifest: try await file("BuildManifest.plist"),
                     trustCache: try await file("Image.dmg.trustcache"))
    }

    /// Da chiamare se il montaggio fallisce: la prossima volta si scarica la versione aggiornata.
    static func clear() {
        try? FileManager.default.removeItem(at: folder)
    }

    private static func file(_ name: String) async throws -> URL {
        let target = folder.appendingPathComponent(name)
        if FileManager.default.fileExists(atPath: target.path) { return target }
        await Log.shared.add("scarico \(name)…")
        let (temporary, response) = try await URLSession.shared.download(from: base.appendingPathComponent(name))
        guard (response as? HTTPURLResponse)?.statusCode == 200 else {
            throw Engine.Failure(message: "download di \(name) non riuscito")
        }
        try FileManager.default.moveItem(at: temporary, to: target)
        return target
    }
}

/// Trova la porta del pairing remoto con Bonjour: iOS la cambia. Il motore riconosce questo iPhone tra i risultati
/// con l'authTag, come fa idevice_pair.
@MainActor
final class PairingDiscovery: NSObject, @preconcurrency NetServiceBrowserDelegate, @preconcurrency NetServiceDelegate {
    private let browser = NetServiceBrowser()
    private var pending: [NetService] = []
    private var lines: [String] = []

    /// Una riga per servizio: porta, identifier e authTag separati da tabulazioni.
    static func services(seconds: Double = 3) async -> String {
        let discovery = PairingDiscovery()
        discovery.browser.delegate = discovery
        discovery.browser.searchForServices(ofType: "_remotepairing._tcp.", inDomain: "local.")
        try? await Task.sleep(for: .seconds(seconds))
        discovery.browser.stop()
        discovery.pending.forEach { $0.stop() }
        return discovery.lines.joined(separator: "\n")
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didFind service: NetService, moreComing: Bool) {
        pending.append(service)
        service.delegate = self
        service.resolve(withTimeout: 3)
    }

    func netServiceDidResolveAddress(_ sender: NetService) {
        let record = sender.txtRecordData().map(NetService.dictionary(fromTXTRecord:)) ?? [:]
        func value(_ key: String) -> String { record[key].flatMap { String(data: $0, encoding: .utf8) } ?? "" }
        lines.append("\(sender.port)\t\(value("identifier"))\t\(value("authTag"))")
    }
}

/// Annuncia l'app come computer abbinabile: compare in Impostazioni → Privacy e sicurezza → Modalità sviluppatore.
@MainActor
final class PairingAdvertisement: NSObject, @preconcurrency NetServiceDelegate {
    private let service: NetService
    private let onFailure: () -> Void

    init(_ offer: Engine.PairingOffer, onFailure: @escaping () -> Void) {
        service = NetService(domain: "", type: "_remotepairing-pairable-host._tcp.",
                             name: offer.serviceName, port: Int32(offer.port))
        self.onFailure = onFailure
        super.init()
        service.delegate = self
        service.setTXTRecord(NetService.data(fromTXTRecord: offer.records))
        service.publish()
    }

    func stop() {
        service.delegate = nil
        service.stop()
    }

    func netService(_ sender: NetService, didNotPublish errorDict: [String: NSNumber]) {
        Log.shared.add("annuncio non riuscito: \(errorDict)")
        onFailure()
    }
}
