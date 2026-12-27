import Foundation

/// I tre modi di tornare indietro. I valori sono quelli del motore Rust.
enum BackKind: UInt8 {
    case edgeSwipe = 0
    case topButton = 1
    case pullDown = 2
}

/// Le chiamate al motore Rust, una alla volta e fuori dal thread principale.
enum Engine {
    private static let queue = DispatchQueue(label: "Indietro.engine")

    struct Failure: LocalizedError, CustomLocalizedStringResourceConvertible {
        let message: String
        /// Nessun tocco inviato: ci si può riconnettere e riprovare senza rischiare un doppio "indietro".
        var canRetry = false
        var errorDescription: String? { message }
        var localizedStringResource: LocalizedStringResource { "\(message)" }
    }

    struct Status {
        let version: String
        let developerMode: Bool
        let hidAvailable: Bool
        var majorVersion: Int { Int(version.split(separator: ".").first ?? "") ?? 0 }
    }

    static func installLog() {
        in_set_log { line in
            guard let line else { return }
            let text = String(cString: line)
            Task { @MainActor in Log.shared.add(text) }
        }
    }

    private typealias ErrorOut = UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>

    private static func run<T>(_ body: @escaping (ErrorOut) -> (Int32, T)) async throws -> T {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<T, Error>) in
            queue.async {
                var error: UnsafeMutablePointer<CChar>?
                let (code, value) = body(&error)
                if code == IN_OK {
                    continuation.resume(returning: value)
                } else {
                    let message = error.map { String(cString: $0) } ?? "errore sconosciuto"
                    in_free(error)
                    continuation.resume(throwing: Failure(message: message, canRetry: code == IN_NOT_SENT))
                }
            }
        }
    }

    /// Restituisce la porta che ha funzionato.
    static func connect(pairingFile: URL, host: String, services: String) async throws -> UInt16 {
        try await run { error in
            var port: UInt16 = 0
            let code = in_connect(pairingFile.path, host, services, &port, error)
            return (code, port)
        }
    }

    static func disconnect() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            queue.async {
                in_disconnect()
                continuation.resume()
            }
        }
    }

    static func status() async throws -> Status {
        try await run { error in
            var version: UnsafeMutablePointer<CChar>?
            var developerMode: UInt8 = 0
            var hid: UInt8 = 0
            let code = in_status(&version, &developerMode, &hid, error)
            let text = version.map { String(cString: $0) } ?? ""
            in_free(version)
            return (code, Status(version: text, developerMode: developerMode != 0, hidAvailable: hid != 0))
        }
    }

    static func mount(_ files: DeveloperDiskImage.Files) async throws {
        try await run { error in
            (in_mount_ddi(files.image.path, files.manifest.path, files.trustCache.path, error), ())
        }
    }

    static func back(_ kind: BackKind, x: Double, y: Double, idleSeconds: Int) async throws {
        try await run { error in
            (in_back(kind.rawValue, Float(x), Float(y), UInt32(clamping: idleSeconds), error), ())
        }
    }
}

/// Le ultime righe del motore, la più recente in fondo.
@MainActor
final class Log: ObservableObject {
    static let shared = Log()
    @Published private(set) var lines: [String] = []

    func add(_ text: String) {
        lines.append("\(Date().formatted(date: .omitted, time: .standard))  \(text)")
        if lines.count > 200 { lines.removeFirst(lines.count - 200) }
    }
}
