import Foundation
import Network

/// La rete in questo momento: serve per capire perché una connessione non riesce.
struct NetworkState {
    let wifi: Bool
    let cellular: Bool
    let vpn: Bool

    var summary: String {
        func mark(_ value: Bool) -> String { value ? "sì" : "no" }
        return "Wi-Fi \(mark(wifi)), cellulare \(mark(cellular)), VPN \(mark(vpn))"
    }

    @MainActor
    static func current() async -> NetworkState {
        let monitor = NWPathMonitor()
        let path: NWPath = await withCheckedContinuation { continuation in
            let once = Once()
            monitor.pathUpdateHandler = { path in
                if once.first() { continuation.resume(returning: path) }
            }
            monitor.start(queue: .main)
        }
        monitor.cancel()
        return NetworkState(wifi: path.usesInterfaceType(.wifi), cellular: path.usesInterfaceType(.cellular),
                            vpn: hasTunnel())
    }

    /// Una VPN attiva ha un'interfaccia utun con un indirizzo IPv4; quelle di sistema hanno solo IPv6.
    private static func hasTunnel() -> Bool {
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0 else { return true }
        defer { freeifaddrs(list) }
        var next = list
        while let item = next?.pointee {
            next = item.ifa_next
            if String(cString: item.ifa_name).hasPrefix("utun"), item.ifa_flags & UInt32(IFF_UP) != 0,
               let address = item.ifa_addr, address.pointee.sa_family == UInt8(AF_INET) {
                return true
            }
        }
        return false
    }
}

/// Vero solo la prima volta. Si usa sempre dalla coda principale.
private final class Once: @unchecked Sendable {
    private var used = false
    func first() -> Bool {
        defer { used = true }
        return !used
    }
}

/// Trova la porta del pairing remoto con Bonjour: iOS la cambia. Il motore riconosce questo iPhone tra i risultati
/// con l'authTag, come fa idevice_pair. Cerca con entrambe le API di Apple, comprese le interfacce locali.
@MainActor
final class PairingDiscovery: NSObject, @preconcurrency NetServiceBrowserDelegate, @preconcurrency NetServiceDelegate {
    private static let type = "_remotepairing._tcp"

    private let legacy = NetServiceBrowser()
    private var pending: [NetService] = []
    private var browser: NWBrowser?
    private var connections: [NWEndpoint: NWConnection] = [:]
    private var lines: [String] = []

    /// Una riga per servizio: porta, identifier e authTag separati da tabulazioni. Aspetta al massimo `seconds`, e
    /// solo un altro istante dopo il primo risultato.
    static func services(seconds: Double = 5) async -> String {
        let discovery = PairingDiscovery()
        discovery.start()
        let deadline = Date().addingTimeInterval(seconds)
        while discovery.lines.isEmpty, Date() < deadline {
            try? await Task.sleep(for: .milliseconds(100))
        }
        if !discovery.lines.isEmpty { try? await Task.sleep(for: .milliseconds(700)) }
        discovery.stop()
        let ports = Set(discovery.lines.compactMap { $0.split(separator: "\t").first.map(String.init) }).sorted()
        Log.shared.add(ports.isEmpty ? "Bonjour: nessun servizio" : "Bonjour: porte \(ports.joined(separator: ", "))")
        return discovery.lines.joined(separator: "\n")
    }

    private func start() {
        legacy.delegate = self
        legacy.includesPeerToPeer = true
        legacy.searchForServices(ofType: Self.type + ".", inDomain: "local.")

        let parameters = NWParameters.tcp
        parameters.includePeerToPeer = true
        let browser = NWBrowser(for: .bonjourWithTXTRecord(type: Self.type, domain: "local."), using: parameters)
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            MainActor.assumeIsolated {
                for result in results { self?.resolve(result) }
            }
        }
        browser.stateUpdateHandler = { state in
            if case .failed(let error) = state {
                MainActor.assumeIsolated { Log.shared.add("Bonjour: \(error)") }
            }
        }
        browser.start(queue: .main)
        self.browser = browser
    }

    private func stop() {
        legacy.stop()
        pending.forEach { $0.stop() }
        browser?.cancel()
        connections.values.forEach { $0.cancel() }
    }

    /// Network non dice la porta di un servizio: la si legge dal percorso di una connessione verso di lui.
    private func resolve(_ result: NWBrowser.Result) {
        guard connections[result.endpoint] == nil else { return }
        var identifier = ""
        var tag = ""
        if case .bonjour(let record) = result.metadata {
            identifier = record["identifier"] ?? ""
            tag = record["authTag"] ?? ""
        }
        let parameters = NWParameters.tcp
        parameters.includePeerToPeer = true
        let connection = NWConnection(to: result.endpoint, using: parameters)
        connections[result.endpoint] = connection
        let read: @Sendable () -> Void = { [weak self, weak connection] in
            MainActor.assumeIsolated {
                guard case .hostPort(_, let port)? = connection?.currentPath?.remoteEndpoint else { return }
                self?.add(port: Int(port.rawValue), identifier: identifier, tag: tag)
                connection?.cancel()
            }
        }
        connection.pathUpdateHandler = { _ in read() }
        connection.stateUpdateHandler = { state in
            switch state {
            case .ready, .waiting: read()
            default: break
            }
        }
        connection.start(queue: .main)
    }

    private func add(port: Int, identifier: String, tag: String) {
        let line = "\(port)\t\(identifier)\t\(tag)"
        if port > 0, !lines.contains(line) { lines.append(line) }
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didFind service: NetService, moreComing: Bool) {
        pending.append(service)
        service.includesPeerToPeer = true
        service.delegate = self
        service.resolve(withTimeout: 4)
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didNotSearch errorDict: [String: NSNumber]) {
        Log.shared.add("Bonjour: ricerca non riuscita \(errorDict)")
    }

    func netServiceDidResolveAddress(_ sender: NetService) {
        let record = sender.txtRecordData().map(NetService.dictionary(fromTXTRecord:)) ?? [:]
        func value(_ key: String) -> String { record[key].flatMap { String(data: $0, encoding: .utf8) } ?? "" }
        add(port: sender.port, identifier: value("identifier"), tag: value("authTag"))
    }
}
